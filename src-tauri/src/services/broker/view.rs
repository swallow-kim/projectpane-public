use super::{Broker, display::DISPLAY_PAGE_SIZE};
use crate::{domain::*, platform::activation};

impl Broker {
    pub async fn set_view(&self, identity: Identity, view: ListingView) -> Result<Reply, Fault> {
        view.validate()?;
        let mut reply = self
            .read_request(identity, Request::SetView { view }, self.deadline)
            .await?;
        reply.batch.entries.truncate(DISPLAY_PAGE_SIZE);
        Ok(reply)
    }

    async fn query(&self, identity: &Identity, request: Request) -> Result<WorkerResponse, Fault> {
        let _turn = self.after_ahead(identity).await?;
        self.query_now(identity, request).await
    }

    async fn query_now(
        &self,
        identity: &Identity,
        request: Request,
    ) -> Result<WorkerResponse, Fault> {
        let session = self.get(identity)?;
        let result = session
            .exchange_response(identity, request, self.deadline)
            .await;
        if *session.cancelled.borrow() {
            self.cancel(identity).await?;
        }
        let response = result?;
        self.get(identity)?;
        Ok(response)
    }

    /// Applies the folder changes the worker has gathered to the current
    /// listing and reports what it did.
    pub async fn sync(&self, identity: Identity) -> Result<SyncReply, Fault> {
        match self.query(&identity, Request::Sync).await? {
            WorkerResponse::Synced(outcome) => Ok(SyncReply {
                identity,
                revision: outcome.revision,
                total: outcome.total,
                applied: outcome.applied,
                full_reason: outcome.full_reason,
            }),
            WorkerResponse::Batch(_)
            | WorkerResponse::Located(_)
            | WorkerResponse::Target(_)
            | WorkerResponse::Targets(_)
            | WorkerResponse::Found(_)
            | WorkerResponse::Search(_)
            | WorkerResponse::Folders(_) => Err(Fault::new(FaultCode::ProtocolError)),
        }
    }

    pub async fn locate(&self, identity: Identity, entry_id: String) -> Result<LocateReply, Fault> {
        match self.query(&identity, Request::Locate { entry_id }).await? {
            WorkerResponse::Located(location) => Ok(LocateReply {
                identity,
                revision: location.revision,
                index: location.index,
            }),
            WorkerResponse::Batch(_)
            | WorkerResponse::Target(_)
            | WorkerResponse::Targets(_)
            | WorkerResponse::Found(_)
            | WorkerResponse::Synced(_)
            | WorkerResponse::Search(_)
            | WorkerResponse::Folders(_) => Err(Fault::new(FaultCode::ProtocolError)),
        }
    }

    /// The first entry of the current view after position `after`, wrapping
    /// around, whose name starts with `prefix` ignoring case.
    pub async fn find(
        &self,
        identity: Identity,
        prefix: String,
        after: Option<usize>,
    ) -> Result<FoundEntry, Fault> {
        validate_find_prefix(&prefix)?;
        match self
            .query(&identity, Request::FindPrefix { prefix, after })
            .await?
        {
            WorkerResponse::Found(found) => Ok(FoundEntry {
                identity,
                revision: found.revision,
                index: found.index,
                entry_id: found.entry_id,
            }),
            _ => Err(Fault::new(FaultCode::ProtocolError)),
        }
    }

    /// Resolves one entry for every caller but opening it: a link is refused
    /// with `invalid_path`.
    pub async fn resolve_activation(
        &self,
        identity: &Identity,
        entry_id: String,
    ) -> Result<ActivationTarget, Fault> {
        self.resolve_entry(identity, entry_id, false).await
    }

    /// Resolves one entry for opening or entering it; a link resolves to what
    /// it points to under its own path. Only `activate` uses this.
    async fn resolve_open(
        &self,
        identity: &Identity,
        entry_id: String,
    ) -> Result<ActivationTarget, Fault> {
        self.resolve_entry(identity, entry_id, true).await
    }

    async fn resolve_entry(
        &self,
        identity: &Identity,
        entry_id: String,
        follow_links: bool,
    ) -> Result<ActivationTarget, Fault> {
        let request = Request::Activate {
            entry_id,
            follow_links,
        };
        match self.query(identity, request).await? {
            WorkerResponse::Target(target) => Ok(target),
            WorkerResponse::Batch(_)
            | WorkerResponse::Located(_)
            | WorkerResponse::Targets(_)
            | WorkerResponse::Found(_)
            | WorkerResponse::Synced(_)
            | WorkerResponse::Search(_)
            | WorkerResponse::Folders(_) => Err(Fault::new(FaultCode::ProtocolError)),
        }
    }

    pub async fn resolve_activations(
        &self,
        identity: &Identity,
        entry_ids: Vec<String>,
    ) -> Result<Vec<ActivationTarget>, Fault> {
        if entry_ids.is_empty() || entry_ids.len() > MAX_ACTIVATION_BATCH {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        match self
            .query(identity, Request::ActivateMany { entry_ids })
            .await?
        {
            WorkerResponse::Targets(targets) => Ok(targets),
            _ => Err(Fault::new(FaultCode::ProtocolError)),
        }
    }

    /// Resolves a selection of any size in input order, in batches that
    /// `resolve_activations` accepts. One failed batch fails the whole call.
    pub async fn resolve_selection(
        &self,
        identity: &Identity,
        entry_ids: Vec<String>,
    ) -> Result<Vec<ActivationTarget>, Fault> {
        if entry_ids.is_empty() {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        resolve_bounded(entry_ids, |ids| self.resolve_activations(identity, ids)).await
    }

    /// Resolves a selection nobody asked for yet (the Windows menu built when
    /// the app menu opens). `Busy` while the pane's worker serves a request; a
    /// request made meanwhile waits for this one instead of being refused.
    pub async fn resolve_ahead(
        &self,
        identity: &Identity,
        entry_ids: Vec<String>,
    ) -> Result<Vec<ActivationTarget>, Fault> {
        identity.validate()?;
        if entry_ids.is_empty() || entry_ids.len() > MAX_ACTIVATION_BATCH {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        let _turn = self.ahead[identity.pane]
            .try_write()
            .map_err(|_| Fault::new(FaultCode::Busy))?;
        match self
            .query_now(identity, Request::ActivateMany { entry_ids })
            .await?
        {
            WorkerResponse::Targets(targets) => Ok(targets),
            _ => Err(Fault::new(FaultCode::ProtocolError)),
        }
    }

    pub async fn activate(
        &self,
        identity: Identity,
        entry_id: String,
        verb: LaunchVerb,
        owner: Option<isize>,
    ) -> Result<ActivationReply, Fault> {
        // Opening or entering an entry follows a link. "Open with" and "Run as
        // administrator" resolve it as every other caller does and refuse it.
        let target = if verb == LaunchVerb::Default {
            self.resolve_open(&identity, entry_id).await?
        } else {
            self.resolve_activation(&identity, entry_id).await?
        };
        match target.kind {
            // "Open with" and "Run as administrator" are for files only.
            ActivationKind::Folder if verb != LaunchVerb::Default => {
                return Err(Fault::new(FaultCode::InvalidRequest));
            }
            ActivationKind::Folder => {
                return Ok(ActivationReply {
                    identity,
                    kind: target.kind,
                    path: Some(target.path),
                });
            }
            ActivationKind::File => {}
        }
        let reply = ActivationReply {
            identity: identity.clone(),
            kind: target.kind,
            path: None,
        };
        self.launch(identity, move || {
            activation::open_file(&target.path, verb, owner)
        })
        .await?;
        Ok(reply)
    }

    /// Runs a native launch for the listing of `identity` once it leaves the
    /// launch queue, if that listing is still current then.
    pub async fn launch<T, F>(&self, identity: Identity, job: F) -> Result<T, Fault>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, Fault> + Send + 'static,
    {
        identity.validate()?;
        let slots = self.slots.clone();
        let deadline = self.deadline;
        // A launch that waited behind another gets the full activation time
        // from the moment it leaves the queue.
        self.native_launch
            .run(deadline, move |admitted| {
                let slots = slots
                    .lock()
                    .map_err(|_| Fault::new(FaultCode::InvalidState))?;
                let current = slots[identity.pane]
                    .session
                    .as_ref()
                    .filter(|session| session.identity().as_ref() == Some(&identity))
                    .ok_or_else(|| Fault::new(FaultCode::StaleRequest))?;
                if *current.cancelled.borrow() {
                    return Err(Fault::new(FaultCode::StaleRequest));
                }
                if admitted.elapsed() >= deadline {
                    return Err(Fault::new(FaultCode::Timeout));
                }
                // The launch is accepted against the current snapshot here. Release
                // the slot lock before native dispatch so a slow shell cannot block listings.
                drop(slots);
                job()
            })
            .await
    }
}

impl Broker {
    /// Runs a native launch that belongs to no listing of this PC.
    pub async fn launch_unlisted<T, F>(&self, job: F) -> Result<T, Fault>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, Fault> + Send + 'static,
    {
        self.native_launch.run(self.deadline, move |_| job()).await
    }
}

// Only read-only broker resolution is retried, never a filesystem mutation.
async fn resolve_bounded<T, F, Fut>(ids: Vec<String>, mut resolve: F) -> Result<Vec<T>, Fault>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<T>, Fault>>,
{
    let mut targets = Vec::new();
    let mut offset = 0;
    let mut size = MAX_ACTIVATION_BATCH;
    while offset < ids.len() {
        let end = (offset + size).min(ids.len());
        match resolve(ids[offset..end].to_vec()).await {
            Ok(chunk) => {
                if chunk.len() != end - offset {
                    return Err(Fault::new(FaultCode::ProtocolError));
                }
                targets.extend(chunk);
                offset = end;
            }
            Err(error) if error.code == FaultCode::PayloadLimit && end - offset > 1 => {
                size = (end - offset) / 2
            }
            Err(error) => return Err(error),
        }
    }
    Ok(targets)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn oversized_read_only_activation_packets_split_without_reordering() {
        let ids = (0..128).map(|n| n.to_string()).collect::<Vec<_>>();
        let actual = resolve_bounded(ids.clone(), |chunk| async move {
            if chunk.len() > 3 {
                Err(Fault::new(FaultCode::PayloadLimit))
            } else {
                Ok(chunk)
            }
        })
        .await
        .unwrap();
        assert_eq!(actual, ids);
    }
    #[tokio::test]
    async fn activation_does_not_retry_other_failures() {
        let mut calls = 0;
        let result = resolve_bounded(vec!["one".into(), "two".into()], |_: Vec<String>| {
            calls += 1;
            std::future::ready(Err::<Vec<String>, _>(Fault::new(FaultCode::StaleRequest)))
        })
        .await;
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }
}
