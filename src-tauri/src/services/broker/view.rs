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

    pub async fn locate(&self, identity: Identity, entry_id: String) -> Result<LocateReply, Fault> {
        match self.query(&identity, Request::Locate { entry_id }).await? {
            WorkerResponse::Located(location) => Ok(LocateReply {
                identity,
                revision: location.revision,
                index: location.index,
            }),
            WorkerResponse::Batch(_) | WorkerResponse::Target(_) | WorkerResponse::Targets(_) => {
                Err(Fault::new(FaultCode::ProtocolError))
            }
        }
    }

    pub async fn resolve_activation(
        &self,
        identity: &Identity,
        entry_id: String,
    ) -> Result<ActivationTarget, Fault> {
        match self.query(identity, Request::Activate { entry_id }).await? {
            WorkerResponse::Target(target) => Ok(target),
            WorkerResponse::Batch(_) | WorkerResponse::Located(_) | WorkerResponse::Targets(_) => {
                Err(Fault::new(FaultCode::ProtocolError))
            }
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

    pub async fn activate(
        &self,
        identity: Identity,
        entry_id: String,
        verb: LaunchVerb,
        owner: Option<isize>,
    ) -> Result<ActivationReply, Fault> {
        let target = self.resolve_activation(&identity, entry_id).await?;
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
