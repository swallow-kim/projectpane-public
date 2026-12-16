//! Folder trees. Each tree that is shown has at most one read worker of its
//! own, kept apart from the panes' listings, so a folder read that never
//! returns is ended with that process and holds up no pane and no other tree.
//! A tree that is not shown has no worker, and a worker left idle is ended.
use crate::{
    domain::*,
    platform::{session::Session, worker::compare_names},
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::Mutex as AsyncMutex;

/// How long a tree's worker waits for the next folder before it is ended.
pub const TREE_WORKER_IDLE: Duration = Duration::from_secs(10);
/// How long one folder is read before what was found is shown as capped.
const READ_BUDGET: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Slot {
    /// The newest read or close of this tree.
    generation: u64,
    /// Reads up to this generation were cancelled or closed.
    cancelled: u64,
    /// The read that has not ended yet.
    reading: Option<u64>,
    session: Option<Arc<Session>>,
    /// Counts finished reads, so an idle check never ends a worker used since.
    finished: u64,
    /// Held for a whole read: a tree reads one folder at a time.
    turn: Arc<AsyncMutex<()>>,
}

type Slots = Mutex<HashMap<String, Slot>>;

pub struct FolderTrees {
    executable: PathBuf,
    deadline: Duration,
    idle: Duration,
    stopping: AtomicBool,
    slots: Arc<Slots>,
}

/// The worker protocol binds a session to a listing identity; a tree's worker
/// serves no pane, so every one carries this fixed identity.
fn binding() -> Identity {
    Identity {
        pane: 0,
        tab_id: "folder-tree".into(),
        request_id: "folder-tree".into(),
        generation: 1,
    }
}

fn lock(slots: &Slots) -> MutexGuard<'_, HashMap<String, Slot>> {
    slots.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The tree's slot, made on first use; `None` while too many trees are in use.
fn slot_of<'a>(slots: &'a mut HashMap<String, Slot>, tree_id: &str) -> Option<&'a mut Slot> {
    if !slots.contains_key(tree_id) && slots.len() >= MAX_TREES {
        // Trees that were closed only keep their generation.
        slots.retain(|_, slot| slot.session.is_some() || slot.reading.is_some());
        if slots.len() >= MAX_TREES {
            return None;
        }
    }
    Some(slots.entry(tree_id.to_owned()).or_default())
}

impl FolderTrees {
    pub fn new(executable: PathBuf, deadline: Duration) -> Self {
        Self::with_idle(executable, deadline, TREE_WORKER_IDLE)
    }

    #[doc(hidden)]
    pub fn with_idle(executable: PathBuf, deadline: Duration, idle: Duration) -> Self {
        Self {
            executable,
            deadline,
            idle,
            stopping: AtomicBool::new(false),
            slots: Arc::default(),
        }
    }

    /// The folders directly inside `request.path`. A newer read of the same
    /// tree replaces one still running; a read whose generation is not above
    /// every earlier one of its tree is refused as stale.
    pub async fn read(&self, request: ReadTreeFolder) -> Result<TreeFolderReply, Fault> {
        request.validate()?;
        let ReadTreeFolder { identity, path } = request;
        if self.stopping.load(Ordering::Acquire) {
            return Err(Fault::new(FaultCode::Cancelled));
        }
        let (turn, replaced) = {
            let mut slots = lock(&self.slots);
            let slot = slot_of(&mut slots, &identity.tree_id)
                .ok_or_else(|| Fault::new(FaultCode::ResourceLimit))?;
            if identity.generation <= slot.generation {
                return Err(Fault::new(FaultCode::StaleRequest));
            }
            slot.generation = identity.generation;
            let running = slot.reading.replace(identity.generation).is_some();
            let replaced = if running { slot.session.take() } else { None };
            (slot.turn.clone(), replaced)
        };
        // Ends the replaced read's exchange, which then gives up its turn.
        if let Some(session) = replaced {
            session.stop().await;
        }
        let result = {
            let _turn = turn.lock().await;
            self.read_in_turn(&identity, path).await
        };
        self.finish(&identity);
        result
    }

    async fn read_in_turn(
        &self,
        identity: &TreeIdentity,
        path: String,
    ) -> Result<TreeFolderReply, Fault> {
        self.admitted(identity)?;
        let kept = lock(&self.slots)
            .get(&identity.tree_id)
            .and_then(|slot| slot.session.clone());
        let session = match kept {
            Some(session) => session,
            None => self.start_worker(identity, &path).await?,
        };
        let result = self.gather(&session, path).await;
        // Only a reply, or a fault the worker itself answered with, leaves the
        // worker usable; a read ended by a limit still has its folder open.
        if !matches!(&result, Ok((_, false))) && self.release(identity, &session, &result) {
            session.stop().await;
        }
        self.admitted(identity)?;
        let (mut folders, capped) = result?;
        folders.sort_by(|a, b| compare_names(a, b));
        Ok(TreeFolderReply {
            identity: identity.clone(),
            folders,
            capped,
        })
    }

    async fn start_worker(
        &self,
        identity: &TreeIdentity,
        path: &str,
    ) -> Result<Arc<Session>, Fault> {
        let session = Arc::new(Session::spawn(&self.executable, binding(), path.to_owned()).await?);
        let placed = {
            let mut slots = lock(&self.slots);
            match slots.get_mut(&identity.tree_id) {
                Some(slot)
                    if slot.generation == identity.generation
                        && slot.cancelled < identity.generation =>
                {
                    slot.session = Some(session.clone());
                    true
                }
                _ => false,
            }
        };
        if !placed || self.stopping.load(Ordering::Acquire) {
            session.stop().await;
            self.admitted(identity)?;
            return Err(Fault::new(FaultCode::Cancelled));
        }
        Ok(session)
    }

    /// Reads the folder step by step: its folders, and whether a limit ended it.
    async fn gather(&self, session: &Session, path: String) -> Result<(Vec<String>, bool), Fault> {
        let started = Instant::now();
        let mut folders = Vec::new();
        let mut visited = 0;
        let mut request = Request::FoldersOpen { path };
        loop {
            let reply = session
                .exchange_response(&binding(), request, self.deadline)
                .await?;
            let WorkerResponse::Folders(batch) = reply else {
                return Err(Fault::new(FaultCode::ProtocolError));
            };
            visited += batch.visited;
            folders.extend(batch.folders);
            if folders.len() > MAX_TREE_FOLDERS {
                folders.truncate(MAX_TREE_FOLDERS);
                return Ok((folders, true));
            }
            if batch.complete {
                return Ok((folders, false));
            }
            // The same number of entries a file list reads at most.
            if visited >= MAX_ENTRIES || started.elapsed() >= READ_BUDGET {
                return Ok((folders, true));
            }
            request = Request::FoldersNext;
        }
    }

    /// After a read that did not end plainly: whether the caller must stop the
    /// worker, which then no longer belongs to the tree.
    fn release(
        &self,
        identity: &TreeIdentity,
        session: &Arc<Session>,
        result: &Result<(Vec<String>, bool), Fault>,
    ) -> bool {
        let usable = matches!(
            result,
            Err(fault) if matches!(fault.code, FaultCode::NotFound | FaultCode::AccessDenied | FaultCode::InvalidPath)
        ) && !*session.cancelled.borrow();
        if usable {
            return false;
        }
        if let Some(slot) = lock(&self.slots).get_mut(&identity.tree_id)
            && slot
                .session
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, session))
        {
            slot.session = None;
        }
        true
    }

    /// Ends the read's hold on its tree and lets an idle worker go later.
    fn finish(&self, identity: &TreeIdentity) {
        let finished = {
            let mut slots = lock(&self.slots);
            let Some(slot) = slots.get_mut(&identity.tree_id) else {
                return;
            };
            if slot.reading == Some(identity.generation) {
                slot.reading = None;
            }
            slot.finished += 1;
            if slot.session.is_none() {
                return;
            }
            slot.finished
        };
        let (slots, idle, tree_id) = (self.slots.clone(), self.idle, identity.tree_id.clone());
        tokio::spawn(async move {
            tokio::time::sleep(idle).await;
            let session = lock(&slots)
                .get_mut(&tree_id)
                .filter(|slot| slot.reading.is_none() && slot.finished == finished)
                .and_then(|slot| slot.session.take());
            if let Some(session) = session {
                session.stop().await;
            }
        });
    }

    /// Ends the read of `identity` if it is the tree's running one.
    pub async fn cancel(&self, identity: TreeIdentity) -> Result<(), Fault> {
        identity.validate()?;
        let session = {
            let mut slots = lock(&self.slots);
            match slots.get_mut(&identity.tree_id) {
                Some(slot) if slot.reading == Some(identity.generation) => {
                    slot.cancelled = identity.generation;
                    slot.session.take()
                }
                _ => None,
            }
        };
        if let Some(session) = session {
            session.stop().await;
        }
        Ok(())
    }

    /// The tree is no longer shown: ends its read and its worker. The close
    /// carries a generation of its own, so a read sent before it is refused
    /// even when it arrives later.
    pub async fn close(&self, identity: TreeIdentity) -> Result<(), Fault> {
        identity.validate()?;
        let session = {
            let mut slots = lock(&self.slots);
            // Also for a tree without a read so far: the one sent before may still arrive.
            let Some(slot) = slot_of(&mut slots, &identity.tree_id) else {
                return Ok(());
            };
            if identity.generation <= slot.generation {
                return Err(Fault::new(FaultCode::StaleRequest));
            }
            slot.generation = identity.generation;
            slot.cancelled = identity.generation;
            slot.session.take()
        };
        if let Some(session) = session {
            session.stop().await;
        }
        Ok(())
    }

    /// Closes admission for good and reaps every worker before updater handoff.
    /// One that cannot be confirmed as ended does not keep the others alive.
    pub async fn shutdown(&self) -> Result<(), Fault> {
        self.stopping.store(true, Ordering::Release);
        let trees: Vec<_> = lock(&self.slots)
            .iter_mut()
            .map(|(id, slot)| {
                slot.cancelled = slot.generation;
                (id.clone(), slot.turn.clone(), slot.session.take())
            })
            .collect();
        let mut result = Ok(());
        for (id, turn, session) in trees {
            if let Some(session) = session {
                result = result.and(session.stop_confirmed().await);
            }
            // A worker that was starting meanwhile is stopped within its turn.
            let _turn = turn.lock().await;
            let late = lock(&self.slots)
                .get_mut(&id)
                .and_then(|slot| slot.session.take());
            if let Some(session) = late {
                result = result.and(session.stop_confirmed().await);
            }
        }
        result
    }

    #[doc(hidden)]
    pub fn worker_pid(&self, tree_id: &str) -> Option<u32> {
        lock(&self.slots).get(tree_id)?.session.as_ref()?.pid()
    }

    /// Whether `identity` is still the read its tree waits for.
    fn admitted(&self, identity: &TreeIdentity) -> Result<(), Fault> {
        if self.stopping.load(Ordering::Acquire) {
            return Err(Fault::new(FaultCode::Cancelled));
        }
        match lock(&self.slots).get(&identity.tree_id) {
            Some(slot) if slot.generation != identity.generation => {
                Err(Fault::new(FaultCode::StaleRequest))
            }
            Some(slot) if slot.cancelled >= identity.generation => {
                Err(Fault::new(FaultCode::Cancelled))
            }
            Some(_) => Ok(()),
            None => Err(Fault::new(FaultCode::Cancelled)),
        }
    }
}
