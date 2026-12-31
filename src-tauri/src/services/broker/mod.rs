use crate::{domain::*, platform::session::Session};
mod display;
mod native_launch;
mod progress;
mod view;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Mutex as AsyncMutex, RwLock, RwLockReadGuard, oneshot};

/// How long a worker that finished its listing waits for the pane's next one.
pub const PARK_GRACE: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Slot {
    generation: u64,
    session: Option<Arc<Session>>,
    /// The listing being started, until a worker in `session` serves it.
    starting: Option<Starting>,
}

struct Starting {
    identity: Identity,
    cancelled: bool,
}

type Slots = Mutex<[Slot; 4]>;

pub struct Broker {
    stopping: AtomicBool,
    executable: PathBuf,
    deadline: Duration,
    park_grace: Duration,
    slots: Arc<Slots>,
    starts: [AsyncMutex<()>; 4],
    /// Held for writing while `resolve_ahead` uses the pane's worker. A request
    /// the user made waits for it, as the worker refuses a second one as `Busy`.
    ahead: [RwLock<()>; 4],
    native_launch: native_launch::NativeLauncher,
    reused: AtomicU64,
    spawned: AtomicU64,
}

/// Holds a worker's pipe lock like an in-flight request (test hook).
#[doc(hidden)]
pub struct WorkerHold {
    _release: oneshot::Sender<()>,
}

/// Empties the pane's slot only if it still holds `session`.
fn take_if(slots: &Slots, pane: usize, session: &Arc<Session>) -> Result<bool, Fault> {
    let mut slots = slots
        .lock()
        .map_err(|_| Fault::new(FaultCode::InvalidState))?;
    let slot = &mut slots[pane];
    let same = slot
        .session
        .as_ref()
        .is_some_and(|current| Arc::ptr_eq(current, session));
    if same {
        slot.session = None;
    }
    Ok(same)
}

impl Broker {
    pub fn new(executable: PathBuf, deadline: Duration) -> Self {
        Self::with_park_grace(executable, deadline, PARK_GRACE)
    }

    pub fn with_park_grace(executable: PathBuf, deadline: Duration, park_grace: Duration) -> Self {
        Self {
            stopping: AtomicBool::new(false),
            executable,
            deadline,
            park_grace,
            slots: Arc::new(Mutex::new(std::array::from_fn(|_| Slot::default()))),
            starts: std::array::from_fn(|_| AsyncMutex::new(())),
            ahead: std::array::from_fn(|_| RwLock::new(())),
            native_launch: native_launch::NativeLauncher::default(),
            reused: AtomicU64::new(0),
            spawned: AtomicU64::new(0),
        }
    }

    pub async fn start(&self, identity: Identity, path: String) -> Result<Reply, Fault> {
        self.start_view(identity, path, ListingView::default(), false)
            .await
    }

    pub async fn start_view(
        &self,
        identity: Identity,
        path: String,
        view: ListingView,
        track_changes: bool,
    ) -> Result<Reply, Fault> {
        identity.validate()?;
        view.validate()?;
        let path = AbsolutePath::new(path)?.into_string();
        // At most four starts; replacements must reap the previous process first.
        let _start = self.starts[identity.pane]
            .try_lock()
            .map_err(|_| Fault::new(FaultCode::Busy))?;
        if self.stopping.load(Ordering::Acquire) {
            return Err(Fault::new(FaultCode::Cancelled));
        }
        let old = {
            let mut slots = self
                .slots
                .lock()
                .map_err(|_| Fault::new(FaultCode::InvalidState))?;
            let slot = &mut slots[identity.pane];
            if identity.generation <= slot.generation {
                return Err(Fault::new(FaultCode::StaleRequest));
            }
            slot.generation = identity.generation;
            slot.starting = Some(Starting {
                identity: identity.clone(),
                cancelled: false,
            });
            slot.session.take()
        };
        if let Some(old) = old {
            match old.try_claim(identity.clone(), path.clone()) {
                Some(claim) => {
                    if !self.put(&identity, &old)? {
                        drop(claim);
                        old.stop().await;
                        return Err(Fault::new(FaultCode::Cancelled));
                    }
                    match claim.open(view.clone(), track_changes, self.deadline).await {
                        // The idle worker died between listings: replace it once.
                        Err(failed) if failed.transport => {
                            old.stop().await;
                            // A cancel took the slot meanwhile; do not revive the listing.
                            if !take_if(&self.slots, identity.pane, &old)? {
                                return Err(failed.fault);
                            }
                            self.restarting(&identity)?;
                        }
                        result => {
                            self.reused.fetch_add(1, Ordering::Relaxed);
                            return self
                                .settle(&identity, result.map_err(|failed| failed.fault))
                                .await;
                        }
                    }
                }
                None => old.stop().await,
            }
        }
        // Cancelled while the worker before it ended: start none for it.
        if self.start_cancelled(&identity)? {
            return Err(Fault::new(FaultCode::Cancelled));
        }
        let session =
            Arc::new(Session::spawn(&self.executable, identity.clone(), path.clone()).await?);
        self.spawned.fetch_add(1, Ordering::Relaxed);
        if !self.put(&identity, &session)? {
            session.stop().await;
            return Err(Fault::new(FaultCode::Cancelled));
        }
        let result = session
            .exchange(
                &identity,
                Request::Open {
                    path,
                    view,
                    track_changes,
                },
                self.deadline,
            )
            .await;
        self.settle(&identity, result).await
    }

    /// Gives the pane's slot to the worker of `identity`, from where a cancel
    /// finds it; `false` when the listing was cancelled before.
    fn put(&self, identity: &Identity, session: &Arc<Session>) -> Result<bool, Fault> {
        let mut slots = self
            .slots
            .lock()
            .map_err(|_| Fault::new(FaultCode::InvalidState))?;
        let slot = &mut slots[identity.pane];
        if slot.starting.take().is_some_and(|start| start.cancelled) {
            return Ok(false);
        }
        slot.session = Some(session.clone());
        Ok(true)
    }

    /// The listing waits for a new worker again, and a cancel must find it.
    fn restarting(&self, identity: &Identity) -> Result<(), Fault> {
        self.slots
            .lock()
            .map_err(|_| Fault::new(FaultCode::InvalidState))?[identity.pane]
            .starting = Some(Starting {
            identity: identity.clone(),
            cancelled: false,
        });
        Ok(())
    }

    fn start_cancelled(&self, identity: &Identity) -> Result<bool, Fault> {
        Ok(self
            .slots
            .lock()
            .map_err(|_| Fault::new(FaultCode::InvalidState))?[identity.pane]
            .starting
            .as_ref()
            .is_some_and(|start| start.cancelled))
    }

    /// The worker that serves `identity`, for a cancel. While the listing is
    /// still being started there is none: the start is told to end instead.
    fn cancelling(&self, identity: &Identity) -> Result<Option<Arc<Session>>, Fault> {
        let mut slots = self
            .slots
            .lock()
            .map_err(|_| Fault::new(FaultCode::InvalidState))?;
        let slot = &mut slots[identity.pane];
        if let Some(start) = &mut slot.starting
            && start.identity == *identity
        {
            start.cancelled = true;
        }
        Ok(slot
            .session
            .as_ref()
            .filter(|session| session.identity().as_ref() == Some(identity))
            .cloned())
    }

    async fn settle(
        &self,
        identity: &Identity,
        result: Result<Reply, Fault>,
    ) -> Result<Reply, Fault> {
        if result.is_err() {
            self.cancel(identity).await?;
        }
        // Cancellation or replacement must not resurrect a completed old reply.
        if result.is_ok() {
            self.get(identity)?;
        }
        result
    }

    fn get(&self, identity: &Identity) -> Result<Arc<Session>, Fault> {
        identity.validate()?;
        self.slots
            .lock()
            .map_err(|_| Fault::new(FaultCode::InvalidState))?[identity.pane]
            .session
            .as_ref()
            .filter(|session| session.identity().as_ref() == Some(identity))
            .cloned()
            .ok_or_else(|| Fault::new(FaultCode::StaleRequest))
    }

    /// The folder the current listing of `identity` opened.
    pub fn listing_path(&self, identity: &Identity) -> Result<String, Fault> {
        self.get(identity)?
            .listing_path(identity)
            .ok_or_else(|| Fault::new(FaultCode::StaleRequest))
    }

    /// Waits for a `resolve_ahead` in the pane and keeps a new one out.
    async fn after_ahead(&self, identity: &Identity) -> Result<RwLockReadGuard<'_, ()>, Fault> {
        identity.validate()?;
        Ok(self.ahead[identity.pane].read().await)
    }

    pub async fn read(&self, identity: Identity, offset: Option<usize>) -> Result<Reply, Fault> {
        let request = offset.map_or(Request::Advance, |offset| Request::Window {
            offset,
            limit: BATCH_SIZE,
        });
        self.read_request(identity, request, self.deadline).await
    }

    async fn read_request(
        &self,
        identity: Identity,
        request: Request,
        deadline: Duration,
    ) -> Result<Reply, Fault> {
        let _turn = self.after_ahead(&identity).await?;
        let session = self.get(&identity)?;
        let result = session.exchange(&identity, request, deadline).await;
        if result.as_ref().is_err_and(|e| e.code != FaultCode::Busy) {
            self.cancel(&identity).await?;
        }
        if result.is_ok() {
            self.get(&identity)?;
        }
        result
    }

    pub async fn cancel(&self, identity: &Identity) -> Result<(), Fault> {
        identity.validate()?;
        let Some(session) = self.cancelling(identity)? else {
            return Ok(());
        };
        // An idle worker whose listing is complete waits for the pane's next listing.
        if let Some(parked) = session.park(identity) {
            self.retire_later(identity.pane, &session, parked);
            return Ok(());
        }
        // Keep the slot occupied until the child is reaped. Otherwise a
        // concurrent start could spawn a fifth child while cancellation waits.
        // `false` means another identity took this worker over meanwhile.
        if session.stop_if(identity).await {
            take_if(&self.slots, identity.pane, &session)?;
        }
        Ok(())
    }

    /// Ends what the pane shows, as something newer that is not a folder on this
    /// PC takes its place.
    pub async fn leave(&self, identity: &Identity) -> Result<(), Fault> {
        identity.validate()?;
        let shown = {
            let mut slots = self
                .slots
                .lock()
                .map_err(|_| Fault::new(FaultCode::InvalidState))?;
            let slot = &mut slots[identity.pane];
            if identity.generation <= slot.generation {
                return Err(Fault::new(FaultCode::StaleRequest));
            }
            slot.generation = identity.generation;
            if let Some(start) = &mut slot.starting {
                start.cancelled = true;
            }
            slot.session.as_ref().and_then(|session| session.identity())
        };
        match shown {
            Some(shown) => self.cancel(&shown).await,
            None => Ok(()),
        }
    }

    fn retire_later(&self, pane: usize, session: &Arc<Session>, parked: u64) {
        // Weak references: a dropped broker must not keep a parked worker alive.
        let slots = Arc::downgrade(&self.slots);
        let session = Arc::downgrade(session);
        let grace = self.park_grace;
        // This does not take `starts[pane]`, so a start meanwhile never sees `Busy`.
        tokio::spawn(async move {
            tokio::time::sleep(grace).await;
            let Some(session) = session.upgrade() else {
                return;
            };
            if session.retire(parked).await
                && let Some(slots) = slots.upgrade()
            {
                let _ = take_if(&slots, pane, &session);
            }
        });
    }

    #[doc(hidden)]
    pub fn worker_pid(&self, pane: usize) -> Option<u32> {
        self.slots.lock().ok()?.get(pane)?.session.as_ref()?.pid()
    }

    /// Takes the pane worker's pipe lock as a request would, and gives it up
    /// on the session's cancel signal or when the hold is dropped.
    #[doc(hidden)]
    pub async fn hold_worker(&self, pane: usize) -> Option<WorkerHold> {
        let session = self.slots.lock().ok()?.get(pane)?.session.clone()?;
        let (held, acquired) = oneshot::channel();
        let (release, released) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let Ok(_pipes) = session.pipes.try_lock() else {
                return;
            };
            let mut cancelled = session.cancelled.subscribe();
            if held.send(()).is_err() {
                return;
            }
            tokio::select! {
                _ = cancelled.wait_for(|cancelled| *cancelled) => {}
                _ = released => {}
            }
        });
        acquired.await.ok()?;
        Some(WorkerHold { _release: release })
    }

    /// (listings served by a reused worker, workers spawned)
    #[doc(hidden)]
    pub fn worker_counters(&self) -> (u64, u64) {
        (
            self.reused.load(Ordering::Relaxed),
            self.spawned.load(Ordering::Relaxed),
        )
    }

    /// Permanently close admission and reap each read-only child before updater handoff.
    pub async fn shutdown(&self) -> Result<(), Fault> {
        self.stopping.store(true, Ordering::Release);
        let mut starts = Vec::new();
        for start in &self.starts {
            starts.push(start.lock().await);
        }
        let sessions = self
            .slots
            .lock()
            .map_err(|_| Fault::new(FaultCode::InvalidState))?
            .iter()
            .filter_map(|slot| slot.session.clone())
            .collect::<Vec<_>>();
        for session in sessions {
            session.stop_confirmed().await?;
        }
        let mut slots = self
            .slots
            .lock()
            .map_err(|_| Fault::new(FaultCode::InvalidState))?;
        for slot in slots.iter_mut() {
            slot.session.take();
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests;
