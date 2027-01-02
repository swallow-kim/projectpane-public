//! File name search under a project folder. The walk runs in a read worker
//! of its own, like a listing, so a folder read that never returns is ended
//! with the process. At most one search exists in the application.
use crate::{domain::*, platform::session::Session};
use std::{
    mem,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::Mutex as AsyncMutex;

struct Current {
    identity: SearchIdentity,
    /// `None` until the worker has started, and again once it is stopped.
    session: Option<Arc<Session>>,
    /// The counts of the last reply, shown again after a cancel.
    last: (usize, usize, usize),
    cancelled: bool,
}

#[derive(Default)]
struct State {
    generation: u64,
    current: Option<Current>,
}

pub struct NameSearch {
    executable: PathBuf,
    deadline: Duration,
    stopping: AtomicBool,
    /// One worker start at a time, so a replaced search is gone first.
    starting: AsyncMutex<()>,
    state: Mutex<State>,
}

/// The worker protocol binds a session to a listing identity; a search
/// worker serves no pane, so every one carries this fixed identity.
fn binding() -> Identity {
    Identity {
        pane: 0,
        tab_id: "name-search".into(),
        request_id: "name-search".into(),
        generation: 1,
    }
}

impl NameSearch {
    pub fn new(executable: PathBuf, deadline: Duration) -> Self {
        Self {
            executable,
            deadline,
            stopping: AtomicBool::new(false),
            starting: AsyncMutex::new(()),
            state: Mutex::new(State::default()),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a search, ending the one before it. A request whose generation
    /// is not above every earlier one is refused as stale.
    pub async fn start(&self, request: StartNameSearch) -> Result<SearchReply, Fault> {
        request.validate()?;
        let StartNameSearch {
            identity,
            root,
            query,
            exclude,
        } = request;
        if self.stopping.load(Ordering::Acquire) {
            return Err(Fault::new(FaultCode::Cancelled));
        }
        let current = Current {
            identity: identity.clone(),
            session: None,
            last: (0, 0, 0),
            cancelled: false,
        };
        self.advance_to(&identity, Some(current)).await?;
        let session = {
            let _starting = self.starting.lock().await;
            self.admitted(&identity)?;
            let session =
                Arc::new(Session::spawn(&self.executable, binding(), root.clone()).await?);
            // Visible before the folder is opened, so a newer start or a
            // cancel can end a start that waits on a slow root.
            let placed = {
                let mut state = self.state();
                match state.current.as_mut() {
                    Some(current) if current.identity == identity && !current.cancelled => {
                        current.session = Some(session.clone());
                        true
                    }
                    _ => false,
                }
            };
            if !placed || self.stopping.load(Ordering::Acquire) {
                session.stop().await;
                self.admitted(&identity)?;
                return Err(Fault::new(FaultCode::Cancelled));
            }
            session
        };
        let request = Request::SearchOpen {
            path: root,
            query,
            exclude,
        };
        let result = self.exchange(&session, request).await;
        self.settle(&identity, &session, result).await
    }

    /// A search on a server takes the place of the one here.
    pub async fn leave(&self, identity: &SearchIdentity) -> Result<(), Fault> {
        identity.validate()?;
        self.advance_to(identity, None).await
    }

    async fn advance_to(
        &self,
        identity: &SearchIdentity,
        next: Option<Current>,
    ) -> Result<(), Fault> {
        let previous = {
            let mut state = self.state();
            if identity.generation <= state.generation {
                return Err(Fault::new(FaultCode::StaleRequest));
            }
            state.generation = identity.generation;
            mem::replace(&mut state.current, next)
        };
        // Ends an exchange in flight as cancelled, then reaps the process.
        if let Some(session) = previous.and_then(|previous| previous.session) {
            session.stop().await;
        }
        Ok(())
    }

    /// The matches from `offset` on and the walk's progress.
    pub async fn read(&self, request: ReadNameSearch) -> Result<SearchReply, Fault> {
        request.identity.validate()?;
        let ReadNameSearch { identity, offset } = request;
        if offset > MAX_SEARCH_RESULTS {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        let session = {
            let state = self.state();
            let current = state
                .current
                .as_ref()
                .filter(|current| current.identity == identity)
                .ok_or_else(|| Fault::new(FaultCode::StaleRequest))?;
            if current.cancelled {
                let (total, visited, skipped_directories) = current.last;
                // The matches went with the worker; the counts remain.
                return Ok(SearchReply {
                    identity,
                    batch: SearchBatch {
                        offset: offset.min(total),
                        items: Vec::new(),
                        total,
                        visited,
                        skipped_directories,
                        status: SearchStatus::Cancelled,
                        cap_reason: None,
                        fault: None,
                    },
                });
            }
            // Still starting: the start's own reply comes first.
            current
                .session
                .clone()
                .ok_or_else(|| Fault::new(FaultCode::Busy))?
        };
        let result = self
            .exchange(&session, Request::SearchRead { offset })
            .await;
        // Neither a second read at once nor an offset past the matches
        // says anything against the search itself.
        if let Err(fault) = &result
            && matches!(fault.code, FaultCode::Busy | FaultCode::InvalidRequest)
        {
            return Err(fault.clone());
        }
        self.settle(&identity, &session, result).await
    }

    /// Ends the search of `identity` if it is the current one. Reading it
    /// afterwards answers `cancelled` with the last known counts.
    pub async fn cancel(&self, request: CancelNameSearch) -> Result<(), Fault> {
        request.identity.validate()?;
        let session = {
            let mut state = self.state();
            match state.current.as_mut() {
                Some(current) if current.identity == request.identity => {
                    current.cancelled = true;
                    current.session.take()
                }
                _ => None,
            }
        };
        if let Some(session) = session {
            session.stop().await;
        }
        Ok(())
    }

    /// Closes admission for good and reaps the worker before updater handoff.
    pub async fn shutdown(&self) -> Result<(), Fault> {
        self.stopping.store(true, Ordering::Release);
        let _starting = self.starting.lock().await;
        let session = self
            .state()
            .current
            .take()
            .and_then(|current| current.session);
        if let Some(session) = session {
            session.stop_confirmed().await?;
        }
        Ok(())
    }

    #[doc(hidden)]
    pub fn worker_pid(&self) -> Option<u32> {
        self.state().current.as_ref()?.session.as_ref()?.pid()
    }

    /// Whether `identity` is still the search to serve.
    fn admitted(&self, identity: &SearchIdentity) -> Result<(), Fault> {
        match self.state().current.as_ref() {
            Some(current) if current.identity != *identity => {
                Err(Fault::new(FaultCode::StaleRequest))
            }
            Some(current) if current.cancelled => Err(Fault::new(FaultCode::Cancelled)),
            Some(_) => Ok(()),
            None => Err(Fault::new(FaultCode::Cancelled)),
        }
    }

    async fn exchange(&self, session: &Session, request: Request) -> Result<SearchBatch, Fault> {
        match session
            .exchange_response(&binding(), request, self.deadline)
            .await?
        {
            WorkerResponse::Search(batch) => Ok(batch),
            WorkerResponse::Batch(_)
            | WorkerResponse::Located(_)
            | WorkerResponse::Target(_)
            | WorkerResponse::Targets(_)
            | WorkerResponse::Found(_)
            | WorkerResponse::Synced(_)
            | WorkerResponse::Folders(_) => Err(Fault::new(FaultCode::ProtocolError)),
        }
    }

    /// After an exchange: a reply counts only while its search is current,
    /// and a failed search gives its worker up.
    async fn settle(
        &self,
        identity: &SearchIdentity,
        session: &Arc<Session>,
        result: Result<SearchBatch, Fault>,
    ) -> Result<SearchReply, Fault> {
        let failed = {
            let mut state = self.state();
            let current = state
                .current
                .as_mut()
                .filter(|current| current.identity == *identity);
            match (current, &result) {
                // Replaced meanwhile: whatever arrived belongs to no one.
                (None, _) => return Err(Fault::new(FaultCode::StaleRequest)),
                (Some(current), _) if current.cancelled => {
                    return Err(Fault::new(FaultCode::Cancelled));
                }
                (Some(current), Ok(batch)) => {
                    current.last = (batch.total, batch.visited, batch.skipped_directories);
                    false
                }
                (Some(_), Err(_)) => {
                    state.current = None;
                    true
                }
            }
        };
        if failed {
            session.stop().await;
        }
        result.map(|batch| SearchReply {
            identity: identity.clone(),
            batch,
        })
    }
}
