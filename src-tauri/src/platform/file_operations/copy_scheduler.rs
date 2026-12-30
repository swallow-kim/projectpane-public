//! D3: copies capture roots with up to `MAX_WORKERS` workers per volume pair.
//!
//! - Every worker prepares its own batch, makes the batch's intents durable
//!   through `CopySink::intents`, and only then changes the target.
//! - A folder's basic info is applied (its finalize) only after every child
//!   is done and the children's handles are closed.
//! - The first failure, callback error or cancel stops the copy: no intent is
//!   written after it, and no folder is finalized.
//! - `root_done` follows capture order. Roots on different volume keys run as
//!   separate plans, one after the other.
//!
//! Locks: the shared state may be held while the gate is taken, never the
//! other way round. A worker holds the gate's read guard only around sink
//! calls, and a sink never waits on the engine, so `stop` waits at most for
//! the sink calls already in flight.
use super::{
    child_listing::{ListedChild, ListedIds, open_child},
    copy_batch::{
        BATCH_HANDLE_LIMIT, CreatedFolder, Entry, INTENT_BATCH_LIMIT, INTENT_BATCH_WINDOW,
        Prepared, TargetFolder, aborted, apply_entry, finalize_folder, prepare_entry,
    },
    guarded_io, identity,
    phase_probe::timed,
    stream_copy::{BUFFER_SIZE, E_FAIL, MAX_DEPTH, outcome, path_text},
    volume_profile::{MAX_WORKERS, VolumeKey, VolumeProfile, profile, volume_key, workers},
};
use crate::domain::{EntryKind, Fault, FaultCode, operations::*};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{File, OpenOptions},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Instant,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
};

/// Receives a copy's records. Every worker thread calls it.
pub trait CopySink: Sync {
    /// Records the batch's intents. Returns only after one barrier covers
    /// every pair; the target changes only after it returns `Ok`.
    fn intents(&self, batch: &[(&str, &str)]) -> Result<(), Fault>;
    /// Records one item's outcome.
    fn outcome(&self, item: ItemOutcome) -> Result<(), Fault>;
    /// Root `index` (capture order, counting from 0) has every outcome. Called
    /// in capture order.
    fn root_done(&self, index: u64) -> Result<(), Fault>;
    /// `bytes` more of a file's unnamed stream were copied. Named streams are
    /// not counted. Called often and from every worker, so it must be cheap
    /// and must never wait on the engine.
    fn copied(&self, _bytes: u64) {}
    /// A permanent delete removed `entries` more entries (files, links and
    /// folders, roots included). The delete engine calls it every 256
    /// removals and when a root ends, so it must be cheap and must never wait
    /// on the engine.
    fn removed(&self, _entries: u64) {}
}

/// How a run of roots on one volume pair is copied.
#[derive(Clone, Copy, Debug)]
pub(super) struct EnginePlan {
    /// Workers for the run, clamped to `1..=MAX_WORKERS`.
    pub workers: usize,
    /// With `destination`, decides whether CopyFile2 copies a file's bytes.
    pub source: Option<VolumeProfile>,
    pub destination: Option<VolumeProfile>,
}

/// Peaks over one copy, across its runs.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RunStats {
    /// The most created folders not yet finalized at once.
    #[cfg_attr(not(test), allow(dead_code))] // read only by copy_scheduler_tests
    pub max_live_folders: usize,
    /// The most intents written whose outcome had not been emitted at once.
    #[cfg_attr(not(test), allow(dead_code))] // read only by copy_scheduler_tests
    pub max_unconfirmed: usize,
}

/// The most roots in flight, or done but waiting for an earlier root. Wide
/// enough that every worker can fill a whole intent batch past the roots still
/// in flight. A done RootSlot holds only its index and target string (its pins
/// drop when the slot is done), so memory stays bounded.
pub(super) const ROOT_WINDOW: usize = 2 * INTENT_BATCH_LIMIT * MAX_WORKERS;

/// Keys a root by its volume and plans the run that root starts.
pub(super) type Planner<'a> =
    dyn Fn(&OperationSource) -> (Option<VolumeKey>, EnginePlan) + Sync + 'a;

/// The roots, in capture order.
type Roots<'a> = dyn Iterator<Item = Result<OperationSource, Fault>> + Send + 'a;

/// What the copies of the roots are called.
#[derive(Clone, Copy)]
pub enum RootNames<'a> {
    /// The one root's copy.
    One(&'a str),
    /// By root index, from 0 in capture order; a root that is not in it keeps
    /// the name of its source.
    New(&'a HashMap<u64, String>),
}
impl RootNames<'_> {
    fn of(&self, index: u64) -> Option<&str> {
        match self {
            Self::One(name) => Some(name),
            Self::New(names) => names.get(&index).map(String::as_str),
        }
    }
}

/// What every root of one copy shares.
#[derive(Clone, Copy)]
pub(super) struct Request<'a> {
    pub destination: &'a OperationSource,
    /// `None` when every copy keeps its source's name.
    pub names: Option<RootNames<'a>>,
    pub skip_existing: bool,
    pub cancel: &'a AtomicBool,
    pub sink: &'a dyn CopySink,
}

/// Copies `roots` into `destination` in capture order, never overwriting.
/// It plans each run itself: the destination's profile is read once through
/// the destination pin, and each source volume's profile once per
/// `VolumeKey`. An error means the copy is incomplete; the durable intents
/// without an outcome are for recovery.
pub fn copy_roots(
    roots: &mut (dyn Iterator<Item = Result<OperationSource, Fault>> + Send),
    destination: &OperationSource,
    names: Option<RootNames>,
    skip_existing: bool,
    cancel: &AtomicBool,
    sink: &dyn CopySink,
) -> Result<(), Fault> {
    let request = Request {
        destination,
        names,
        skip_existing,
        cancel,
        sink,
    };
    let target = match open_destination(destination) {
        Ok(target) => target,
        Err(error) => return unopened(roots, sink, error),
    };
    let destination_profile = profile(&destination.path, &target.handle).ok();
    let sources: Mutex<HashMap<VolumeKey, Option<VolumeProfile>>> = Mutex::default();
    let planner = |root: &OperationSource| {
        // The same plain path names the volume for both.
        let key = volume_key(&root.path, root.volume).ok();
        let source = match &key {
            Some(key) => *lock(&sources)
                .entry(key.clone())
                .or_insert_with(|| source_profile(root)),
            None => source_profile(root),
        };
        (key, engine_plan(source, destination_profile))
    };
    copy_planned(roots, request, target, &planner).0
}

/// The plan for a source and destination profile; `copy_roots` and
/// `detect_plan` both build theirs here.
fn engine_plan(source: Option<VolumeProfile>, destination: Option<VolumeProfile>) -> EnginePlan {
    EnginePlan {
        workers: workers(source.as_ref(), destination.as_ref()),
        source,
        destination,
    }
}

/// The plan `copy_roots` makes for a copy of `source` into `destination`.
#[cfg(test)]
pub(super) fn detect_plan(source: &OperationSource, destination: &OperationSource) -> EnginePlan {
    let destination = open_destination(destination)
        .ok()
        .and_then(|target| profile(&target.path, &target.handle).ok());
    engine_plan(source_profile(source), destination)
}

/// `detect_plan` as the benchmarks print it. `copyfile2` is the volume pair's
/// answer only, for a file without named streams: a file under
/// `COPYFILE2_MIN_BYTES` still takes the byte loop.
#[cfg(test)]
pub(crate) fn plan_summary(
    source: &OperationSource,
    destination: &OperationSource,
) -> serde_json::Value {
    let plan = detect_plan(source, destination);
    let copyfile2 = match (&plan.source, &plan.destination) {
        (Some(source), Some(destination)) => {
            super::volume_profile::use_copyfile2(source, destination, false)
        }
        _ => false,
    };
    serde_json::json!({
        "workers": plan.workers,
        "source_kind": plan.source.map(|profile| format!("{:?}", profile.kind)),
        "destination_kind": plan.destination.map(|profile| format!("{:?}", profile.kind)),
        "copyfile2": copyfile2,
    })
}

/// `copy_roots` with the caller's planner, returning the copy's peaks too.
#[cfg(test)]
pub(super) fn copy_roots_with(
    roots: &mut (dyn Iterator<Item = Result<OperationSource, Fault>> + Send),
    destination: &OperationSource,
    name: Option<&str>,
    skip_existing: bool,
    cancel: &AtomicBool,
    sink: &dyn CopySink,
    planner: &(dyn Fn(&OperationSource) -> (Option<VolumeKey>, EnginePlan) + Sync),
) -> (Result<(), Fault>, RunStats) {
    let request = Request {
        destination,
        names: name.map(RootNames::One),
        skip_existing,
        cancel,
        sink,
    };
    copy_with_planner(roots, request, planner)
}

/// Copies `roots` with `planner`'s plans.
pub(super) fn copy_with_planner(
    roots: &mut Roots,
    request: Request,
    planner: &Planner,
) -> (Result<(), Fault>, RunStats) {
    match open_destination(request.destination) {
        Ok(target) => copy_planned(roots, request, target, planner),
        Err(error) => (unopened(roots, request.sink, error), RunStats::default()),
    }
}

/// `copy_root`'s plan: one worker and no profiles.
pub(super) fn one_worker(_: &OperationSource) -> (Option<VolumeKey>, EnginePlan) {
    let plan = EnginePlan {
        workers: 1,
        source: None,
        destination: None,
    };
    (None, plan)
}

fn open_destination(destination: &OperationSource) -> Result<Arc<TargetFolder>, Fault> {
    Ok(Arc::new(TargetFolder {
        handle: guarded_io::open(destination, false)?,
        path: destination.path.clone(),
    }))
}

/// The destination could not be opened. The first root fails intent-less, as
/// a root whose checks fail does, and the copy stops. With no root there is
/// nothing to copy.
fn unopened(roots: &mut Roots, sink: &dyn CopySink, error: Fault) -> Result<(), Fault> {
    match roots.next() {
        None => Ok(()),
        Some(Err(failure)) => Err(failure),
        Some(Ok(root)) => {
            sink.outcome(intentless(&root))?;
            Err(error)
        }
    }
}

/// The source volume's profile, read through a handle on the root itself;
/// `None` when it cannot be read.
fn source_profile(root: &OperationSource) -> Option<VolumeProfile> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&root.path)
        .ok()?;
    profile(&root.path, &file).ok()
}

/// A root's failure before it has an intent.
fn intentless(root: &OperationSource) -> ItemOutcome {
    ItemOutcome {
        source: root.path.clone(),
        destination: None,
        status: ItemStatus::Failed,
        hresult: E_FAIL,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs the roots as consecutive plans. A run takes roots while their volume
/// key matches its first root's, drains, and the next root starts the next
/// run. `root_done` indices continue across runs.
fn copy_planned<'r>(
    roots: &'r mut Roots<'r>,
    request: Request<'r>,
    target: Arc<TargetFolder>,
    planner: &'r Planner<'r>,
) -> (Result<(), Fault>, RunStats) {
    let mut stats = RunStats::default();
    let mut cursor = Box::new(Cursor {
        roots,
        peeked: None,
        next_index: 0,
        key: None,
        fresh: false,
        finished: false,
        ancestors: None,
    });
    loop {
        let first = match cursor.next_root(planner) {
            None => return (Ok(()), stats),
            Some(Err(error)) => return (Err(error), stats),
            Some(Ok(first)) => first,
        };
        let plan = first.plan;
        let workers = plan.workers.clamp(1, MAX_WORKERS);
        cursor.key = first.key.clone();
        cursor.fresh = true;
        cursor.peeked = Some(first);
        let engine = Engine {
            request,
            planner,
            plan,
            target: Arc::clone(&target),
            state: Mutex::new(State::new(cursor)),
            wake: Condvar::new(),
            gate: RwLock::new(None),
        };
        thread::scope(|scope| {
            for _ in 1..workers {
                // A worker that cannot be spawned leaves fewer workers; the
                // run still completes on the others.
                let _ = thread::Builder::new()
                    .name("projectpane-copy-worker".to_owned())
                    .spawn_scoped(scope, || engine.work());
            }
            // This thread is a worker too, so one worker never leaves it.
            engine.work();
        });
        let state = engine
            .state
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        stats.max_live_folders = stats.max_live_folders.max(state.stats.max_live_folders);
        stats.max_unconfirmed = stats.max_unconfirmed.max(state.stats.max_unconfirmed);
        let gate = engine
            .gate
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(error) = gate {
            return (Err(error), stats);
        }
        cursor = match state.cursor {
            Some(cursor) => cursor,
            None => return (Err(Fault::new(FaultCode::InvalidState)), stats),
        };
    }
}

/// The capture-order cursor over the roots, shared by every run. One worker
/// at a time holds it.
struct Cursor<'r> {
    roots: &'r mut Roots<'r>,
    /// A root read but not yet taken: it starts the next run, or waits for a
    /// root slot.
    peeked: Option<Planned>,
    next_index: u64,
    /// The current run's volume key.
    key: Option<VolumeKey>,
    /// The current run has taken no root yet.
    fresh: bool,
    /// The roots ended or failed; never read them again.
    finished: bool,
    /// The last root's pinned ancestors. Held here between roots, so a chain
    /// that the next root reuses was never unpinned.
    ancestors: Option<Arc<Ancestors>>,
}
impl Cursor<'_> {
    fn next_root(&mut self, planner: &Planner) -> Option<Result<Planned, Fault>> {
        if let Some(planned) = self.peeked.take() {
            return Some(Ok(planned));
        }
        if self.finished {
            return None;
        }
        match self.roots.next() {
            None => {
                self.finished = true;
                None
            }
            Some(Err(error)) => {
                self.finished = true;
                Some(Err(error))
            }
            Some(Ok(source)) => {
                let (key, plan) = planner(&source);
                Some(Ok(Planned {
                    source,
                    key,
                    plan,
                    checked: None,
                }))
            }
        }
    }
}

/// A root with its plan, planned exactly once.
struct Planned {
    source: OperationSource,
    key: Option<VolumeKey>,
    plan: EnginePlan,
    /// Its checks passed while it waited for a root slot.
    checked: Option<CheckedRoot>,
}

/// A root whose root-level checks passed.
struct CheckedRoot {
    leaf: String,
    target: String,
    /// Pinned until the root is done.
    ancestors: Arc<Ancestors>,
}

/// The source parent's and the destination's ancestors, pinned, with each
/// pin's (volume, file index) for the alias check.
struct Ancestors {
    /// The source parent they were pinned for, exactly as the root spells it.
    parent: String,
    ids: Vec<(u32, u64)>,
    _pins: Vec<File>,
}

/// Whose child an item is.
#[derive(Clone, Copy)]
enum Parent {
    Root(u64),
    Folder(u64),
}

/// A created folder that is not finalized yet.
struct Folder {
    /// `None` while a worker lists it or finalizes it.
    created: Option<Box<CreatedFolder>>,
    parent: Parent,
    /// Folders from the root down to this one, the root being 1.
    depth: usize,
    /// 1 for the listing until it is exhausted, plus each claimed child that
    /// is not done. A child folder is done once its finalize is emitted.
    outstanding: usize,
    exhausted: bool,
}

/// A root in flight, or done and waiting for an earlier root.
struct RootSlot {
    index: u64,
    target: String,
    outstanding: usize,
    done: bool,
    /// `None` once the root is done.
    ancestors: Option<Arc<Ancestors>>,
}

/// The shared state of one run.
struct State<'r> {
    stopped: bool,
    done: bool,
    /// Workers holding claimed work.
    busy: usize,
    /// Folders whose listing is not exhausted, in push order. Workers list the
    /// topmost one that is free. The roots cursor sits below them all.
    stack: Vec<u64>,
    folders: HashMap<u64, Folder>,
    next_folder: u64,
    /// Folders whose children are all done.
    finalize: VecDeque<u64>,
    /// In capture order; at most `ROOT_WINDOW`.
    roots: VecDeque<RootSlot>,
    /// `None` while a worker reads roots.
    cursor: Option<Box<Cursor<'r>>>,
    /// The run takes no more roots.
    roots_exhausted: bool,
    /// The next root waits until a root slot is done.
    roots_blocked: bool,
    live_folders: usize,
    unconfirmed: usize,
    stats: RunStats,
}
impl<'r> State<'r> {
    fn new(cursor: Box<Cursor<'r>>) -> Self {
        Self {
            stopped: false,
            done: false,
            busy: 0,
            stack: Vec::new(),
            folders: HashMap::new(),
            next_folder: 0,
            finalize: VecDeque::new(),
            roots: VecDeque::new(),
            cursor: Some(cursor),
            roots_exhausted: false,
            roots_blocked: false,
            live_folders: 0,
            unconfirmed: 0,
            stats: RunStats::default(),
        }
    }
}

/// Work one worker claimed.
enum Work<'r> {
    Finalize(Vec<(u64, Box<CreatedFolder>)>),
    List {
        id: u64,
        folder: Box<CreatedFolder>,
        depth: usize,
    },
    Roots(Box<Cursor<'r>>),
}

enum Claim<'r> {
    Work(Work<'r>),
    Wait,
    Exit,
}

/// One slot of a batch, applied in order once the batch's intents are durable.
enum Item {
    Copy {
        entry: Prepared,
        parent: Parent,
        /// The depth of the folder it creates, if it is one.
        depth: usize,
    },
    Skip {
        outcome: ItemOutcome,
        parent: Parent,
    },
}
impl Item {
    fn new(entry: Entry, parent: Parent, depth: usize) -> Self {
        match entry {
            Entry::Copy(entry) => Self::Copy {
                entry,
                parent,
                depth,
            },
            Entry::Skip(outcome) => Self::Skip { outcome, parent },
        }
    }
    fn intent(&self) -> Option<(&str, &str)> {
        match self {
            Self::Copy { entry, .. } => Some(entry.intent()),
            Self::Skip { .. } => None,
        }
    }
}

/// A worker's open batch. None of its items has an intent record yet, so
/// dropping it releases their pins and leaves nothing to recover.
#[derive(Default)]
struct Batch {
    items: Vec<Item>,
    intents: usize,
    handles: usize,
    started: Option<Instant>,
}
impl Batch {
    fn push(&mut self, item: Item) {
        self.started.get_or_insert_with(Instant::now);
        if let Item::Copy { entry, .. } = &item {
            self.intents += 1;
            self.handles += entry.handles();
        }
        self.items.push(item);
    }
    /// Task 3's batch-close rule, checked before preparing the next entry. An
    /// exhausted listing closes the batch too.
    fn should_close(&self) -> bool {
        !self.items.is_empty()
            && (self.intents >= INTENT_BATCH_LIMIT
                || self.handles >= BATCH_HANDLE_LIMIT
                // A folder's children need the created folder.
                || matches!(self.items.last(), Some(Item::Copy { entry, .. }) if entry.folder)
                || self
                    .started
                    .is_some_and(|started| started.elapsed() >= INTENT_BATCH_WINDOW))
    }
}

/// Takes `by` from a count that was added to first: a folder's or root's
/// outstanding children, or the unconfirmed intents. Taking more than was
/// added is an accounting bug: a test build panics on it, and a release
/// build stops the count at 0.
fn settle(count: &mut usize, by: usize) {
    debug_assert!(*count >= by, "accounting underflow: {count} - {by}");
    *count = count.saturating_sub(by);
}

/// A preparation failure, with the failed entry's intent-less outcome when
/// Task 3 reports one. It is reported only after the open batch is dropped.
type PrepareFailure = (Fault, Option<ItemOutcome>);

/// Stops the copy if its worker unwinds, so the other workers exit.
struct StopOnPanic<'e, 'r>(&'e Engine<'r>);
impl Drop for StopOnPanic<'_, '_> {
    fn drop(&mut self) {
        if thread::panicking() {
            self.0.stop(Fault::new(FaultCode::InvalidState));
        }
    }
}

/// One run: its workers share this.
struct Engine<'r> {
    request: Request<'r>,
    planner: &'r Planner<'r>,
    /// The run's plan: its first root's. Every root of a run shares its
    /// volume key, and children sit on their root's volume.
    plan: EnginePlan,
    target: Arc<TargetFolder>,
    state: Mutex<State<'r>>,
    wake: Condvar,
    /// The first failure; `None` while the run goes on.
    gate: RwLock<Option<Fault>>,
}

impl<'r> Engine<'r> {
    fn lock(&self) -> MutexGuard<'_, State<'r>> {
        lock(&self.state)
    }

    fn read_gate(&self) -> RwLockReadGuard<'_, Option<Fault>> {
        self.gate.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records the first failure and stops every worker. Never call it while
    /// holding the shared state or the gate.
    fn stop(&self, error: Fault) {
        let mut state = self.lock();
        self.stop_locked(&mut state, error);
    }

    /// `stop` for a caller that holds the shared state.
    fn stop_locked(&self, state: &mut State<'r>, error: Fault) {
        let mut gate = self.gate.write().unwrap_or_else(PoisonError::into_inner);
        if gate.is_none() {
            *gate = Some(error);
        }
        drop(gate);
        state.stopped = true;
        self.wake.notify_all();
    }

    /// Whether the copy is stopping; a cancel stops it here. Never call it
    /// while holding the shared state.
    fn halted(&self) -> bool {
        if self.request.cancel.load(Ordering::Acquire) {
            self.stop(Fault::new(FaultCode::Cancelled));
            return true;
        }
        self.read_gate().is_some()
    }

    fn work(&self) {
        let _stop = StopOnPanic(self);
        let mut buffer = vec![0; BUFFER_SIZE];
        while let Some(work) = self.claim() {
            match work {
                Work::Finalize(folders) => self.finalize(folders),
                Work::List { id, folder, depth } => {
                    self.list_folder(id, folder, depth, &mut buffer)
                }
                Work::Roots(cursor) => self.list_roots(cursor, &mut buffer),
            }
            let mut state = self.lock();
            state.busy -= 1;
            self.wake.notify_all();
        }
    }

    fn claim(&self) -> Option<Work<'r>> {
        let mut state = self.lock();
        loop {
            match self.next_work(&mut state) {
                Claim::Work(work) => return Some(work),
                Claim::Exit => return None,
                Claim::Wait => {
                    state = self
                        .wake
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }

    /// In priority order: complete folders to finalize, the topmost free
    /// folder to list, then the roots.
    fn next_work(&self, state: &mut State<'r>) -> Claim<'r> {
        if state.stopped || state.done {
            return Claim::Exit;
        }
        if self.request.cancel.load(Ordering::Acquire) {
            self.stop_locked(state, Fault::new(FaultCode::Cancelled));
            return Claim::Exit;
        }
        if !state.finalize.is_empty() {
            let count = state.finalize.len().min(INTENT_BATCH_LIMIT);
            let mut folders = Vec::with_capacity(count);
            for id in state.finalize.drain(..count) {
                if let Some(created) = state
                    .folders
                    .get_mut(&id)
                    .and_then(|folder| folder.created.take())
                {
                    folders.push((id, created));
                }
            }
            state.busy += 1;
            return Claim::Work(Work::Finalize(folders));
        }
        let top = state.stack.iter().rev().copied().find(|id| {
            state
                .folders
                .get(id)
                .is_some_and(|folder| folder.created.is_some())
        });
        if let Some(id) = top
            && let Some(node) = state.folders.get_mut(&id)
            && let Some(folder) = node.created.take()
        {
            let depth = node.depth;
            state.busy += 1;
            return Claim::Work(Work::List { id, folder, depth });
        }
        if !state.roots_exhausted
            && !state.roots_blocked
            && let Some(cursor) = state.cursor.take()
        {
            state.busy += 1;
            return Claim::Work(Work::Roots(cursor));
        }
        if state.busy > 0 {
            return Claim::Wait;
        }
        if state.roots_exhausted
            && state.cursor.is_some()
            && state.stack.is_empty()
            && state.roots.is_empty()
        {
            state.done = true;
        } else {
            // Nothing is in flight and nothing can be claimed, yet the run is
            // not drained: stop rather than wait forever.
            self.stop_locked(state, Fault::new(FaultCode::InvalidState));
        }
        self.wake.notify_all();
        Claim::Exit
    }

    /// One done child (or a root's only item) of `parent`. Under the lock.
    fn release(&self, state: &mut State<'r>, parent: Parent) {
        match parent {
            Parent::Folder(id) => {
                let Some(folder) = state.folders.get_mut(&id) else {
                    return;
                };
                settle(&mut folder.outstanding, 1);
                // Once stopped, nothing is finalized.
                if folder.outstanding == 0 && folder.exhausted && !state.stopped {
                    state.finalize.push_back(id);
                    self.wake.notify_all();
                }
            }
            Parent::Root(index) => {
                let Some(slot) = state.roots.iter_mut().find(|slot| slot.index == index) else {
                    return;
                };
                settle(&mut slot.outstanding, 1);
                if slot.outstanding > 0 {
                    return;
                }
                slot.done = true;
                slot.ancestors = None;
                state.roots_blocked = false;
                self.wake.notify_all();
                // Once stopped, no root_done is emitted.
                while !state.stopped && state.roots.front().is_some_and(|slot| slot.done) {
                    let Some(slot) = state.roots.pop_front() else {
                        break;
                    };
                    if let Err(error) = self.request.sink.root_done(slot.index) {
                        self.stop_locked(state, error);
                    }
                }
            }
        }
    }

    fn complete(&self, parent: Parent) {
        let mut state = self.lock();
        self.release(&mut state, parent);
    }

    /// A folder whose create outcome was emitted. It is listed next by
    /// whichever worker is free.
    fn push_folder(&self, folder: CreatedFolder, parent: Parent, depth: usize) {
        let folder = Box::new(folder);
        let mut state = self.lock();
        if state.stopped {
            drop(state);
            drop(folder);
            return;
        }
        let id = state.next_folder;
        state.next_folder += 1;
        state.folders.insert(
            id,
            Folder {
                created: Some(folder),
                parent,
                depth,
                outstanding: 1,
                exhausted: false,
            },
        );
        state.stack.push(id);
        state.live_folders += 1;
        state.stats.max_live_folders = state.stats.max_live_folders.max(state.live_folders);
        self.wake.notify_all();
    }

    /// The folder's finalize outcome was emitted and its handles are closed.
    fn finalized(&self, id: u64) {
        let mut state = self.lock();
        if let Some(folder) = state.folders.remove(&id) {
            state.live_folders -= 1;
            self.release(&mut state, folder.parent);
        }
    }

    /// The outcomes of `count` written intents were emitted.
    fn confirm(&self, count: usize) {
        if count > 0 {
            let mut state = self.lock();
            settle(&mut state.unconfirmed, count);
        }
    }

    /// Writes the batch's intents under the gate's read guard, so a stop
    /// either waits for them or keeps them from being written. `false` means
    /// the batch is dropped: it has no record and gets no outcome.
    fn record(&self, pairs: &[(&str, &str)]) -> bool {
        if self.halted() {
            return false;
        }
        if !pairs.is_empty() {
            let mut state = self.lock();
            state.unconfirmed += pairs.len();
            state.stats.max_unconfirmed = state.stats.max_unconfirmed.max(state.unconfirmed);
        }
        let gate = self.read_gate();
        let written = match &*gate {
            Some(_) => Err(None),
            None if pairs.is_empty() => Ok(()),
            None => self.request.sink.intents(pairs).map_err(Some),
        };
        drop(gate);
        match written {
            Ok(()) => true,
            Err(error) => {
                if let Some(error) = error {
                    self.stop(error);
                }
                self.confirm(pairs.len());
                false
            }
        }
    }

    /// Emits one outcome; a sink error stops the copy.
    fn report(&self, item: ItemOutcome) -> bool {
        match self.request.sink.outcome(item) {
            Ok(()) => true,
            Err(error) => {
                self.stop(error);
                false
            }
        }
    }

    /// A preparation failure: the caller dropped its open batch. Stops before
    /// the failed entry's outcome is emitted.
    fn fail(&self, error: Fault, failed: Option<ItemOutcome>) {
        self.stop(error);
        if let Some(failed) = failed {
            self.report(failed);
        }
    }

    /// Makes the batch's intents durable, then applies its items in order.
    /// Once the copy is stopping, the items left get `Failed`/E_ABORT outcomes
    /// (skips keep theirs) and change nothing.
    fn flush(&self, batch: Batch, buffer: &mut [u8]) {
        if batch.items.is_empty() {
            return;
        }
        let items = batch.items;
        let pairs: Vec<_> = items.iter().filter_map(Item::intent).collect();
        let written = pairs.len();
        let recorded = self.record(&pairs);
        drop(pairs);
        if !recorded {
            return;
        }
        for item in items {
            // Each arm drops the item's handles before its outcome is emitted.
            let (reported, parent, created) = match item {
                Item::Skip { outcome, parent } => (outcome, parent, None),
                Item::Copy { entry, parent, .. } if self.halted() => {
                    (aborted(&entry.source, &entry.target_path), parent, None)
                }
                Item::Copy {
                    entry,
                    parent,
                    depth,
                } => {
                    let applied = apply_entry(entry, self.request.cancel, buffer, &|bytes| {
                        self.request.sink.copied(bytes)
                    });
                    if let Some(error) = applied.error {
                        self.stop(error);
                    }
                    let created = applied.folder.map(|folder| (folder, depth));
                    (applied.outcome, parent, created)
                }
            };
            if !self.report(reported) {
                break;
            }
            match created {
                Some((folder, depth)) => self.push_folder(folder, parent, depth),
                None => self.complete(parent),
            }
        }
        self.confirm(written);
    }

    /// Lists children of one folder into a batch, gives the folder back so
    /// another worker can go on listing it, then flushes the batch.
    fn list_folder(
        &self,
        id: u64,
        mut folder: Box<CreatedFolder>,
        depth: usize,
        buffer: &mut [u8],
    ) {
        let mut batch = Batch::default();
        let mut claimed = 0;
        let exhausted = loop {
            if batch.should_close() {
                break false;
            }
            if self.halted() {
                // Dropping the batch leaves no records and no outcomes.
                return;
            }
            let Some(listed) = timed!(Enumerate, folder.listing.next(&folder.pin)) else {
                break true;
            };
            claimed += 1;
            match prepare_child(
                listed,
                &folder,
                depth,
                self.request.skip_existing,
                &self.plan,
            ) {
                Ok(entry) => batch.push(Item::new(entry, Parent::Folder(id), depth + 1)),
                Err((error, failed)) => {
                    // Release every pin of the discarded batch before reporting.
                    drop(batch);
                    self.fail(error, failed);
                    return;
                }
            }
        };
        {
            let mut state = self.lock();
            let state = &mut *state;
            if let Some(node) = state.folders.get_mut(&id) {
                // The listing token held the count above 0 while children
                // were claimed, so adding them now is the same as one by one.
                node.outstanding += claimed;
                node.created = Some(folder);
                if exhausted {
                    node.exhausted = true;
                    state.stack.retain(|&entry| entry != id);
                    self.release(state, Parent::Folder(id));
                }
            }
            self.wake.notify_all();
        }
        self.flush(batch, buffer);
    }

    /// Takes roots in capture order into a batch while they belong to this
    /// run and a root slot is free, gives the cursor back, then flushes.
    fn list_roots(&self, mut cursor: Box<Cursor<'r>>, buffer: &mut [u8]) {
        let mut batch = Batch::default();
        loop {
            if batch.should_close() {
                self.give_back(cursor, false);
                break;
            }
            if self.halted() {
                drop(batch);
                self.give_back(cursor, false);
                return;
            }
            let mut planned = match cursor.next_root(self.planner) {
                None => {
                    self.give_back(cursor, true);
                    break;
                }
                Some(Err(error)) => {
                    // A root that cannot be read has no outcome.
                    drop(batch);
                    self.give_back(cursor, true);
                    self.stop(error);
                    return;
                }
                Some(Ok(planned)) => planned,
            };
            if !cursor.fresh && (planned.key.is_none() || planned.key != cursor.key) {
                // This root starts the next run.
                cursor.peeked = Some(planned);
                self.give_back(cursor, true);
                break;
            }
            let checked = match planned.checked.take() {
                Some(checked) => checked,
                // The root takes this index below, once a slot is free.
                None => {
                    match self.check_root(&planned.source, cursor.next_index, &mut cursor.ancestors)
                    {
                        Ok(checked) => checked,
                        Err(error) => {
                            drop(batch);
                            self.give_back(cursor, true);
                            self.fail(error, Some(intentless(&planned.source)));
                            return;
                        }
                    }
                }
            };
            let index = {
                let mut state = self.lock();
                // Two roots in flight never share a target, so two pending
                // intents never share a destination. A done root keeps its
                // target until its RootDone is written: the reader rejects a
                // RootDone while an intent at or inside that target is
                // pending, which a later root with the same target would have
                // if the target were removed meanwhile. This wait cannot
                // deadlock: the done slot leaves once every earlier root is
                // done, and no earlier root waits for this later one.
                let blocked = state.roots.len() >= ROOT_WINDOW
                    || state.roots.iter().any(|slot| slot.target == checked.target);
                if blocked {
                    // In the same critical section as the check, so the slot
                    // that unblocks it cannot be missed.
                    planned.checked = Some(checked);
                    cursor.peeked = Some(planned);
                    state.roots_blocked = true;
                    state.cursor = Some(cursor);
                    self.wake.notify_all();
                    break;
                }
                let index = cursor.next_index;
                cursor.next_index += 1;
                cursor.fresh = false;
                state.roots.push_back(RootSlot {
                    index,
                    target: checked.target,
                    outstanding: 1,
                    done: false,
                    ancestors: Some(checked.ancestors),
                });
                index
            };
            let source = &planned.source;
            match open_and_prepare(
                source,
                &self.target,
                &checked.leaf,
                self.request.skip_existing,
                &self.plan,
            ) {
                Ok(entry) => batch.push(Item::new(entry, Parent::Root(index), 1)),
                Err((error, failed)) => {
                    drop(batch);
                    self.give_back(cursor, true);
                    self.fail(error, Some(failed.unwrap_or_else(|| intentless(source))));
                    return;
                }
            }
        }
        self.flush(batch, buffer);
    }

    fn give_back(&self, cursor: Box<Cursor<'r>>, exhausted: bool) {
        let mut state = self.lock();
        state.roots_exhausted |= exhausted;
        state.cursor = Some(cursor);
        self.wake.notify_all();
    }

    /// Today's root-level checks: both identities, the destination kind, the
    /// leaf, the ancestors of the source parent and the destination, and that
    /// no ancestor is the source itself. A root with the same source parent as
    /// the last one reuses its pinned chain: those pins were held all along,
    /// so the chain cannot have been renamed or replaced since.
    fn check_root(
        &self,
        source: &OperationSource,
        index: u64,
        last: &mut Option<Arc<Ancestors>>,
    ) -> Result<CheckedRoot, Fault> {
        let destination = self.request.destination;
        identity::recheck(source)?;
        identity::recheck(destination)?;
        if destination.kind != EntryKind::Folder {
            return Err(Fault::new(FaultCode::InvalidPath));
        }
        let leaf = match self
            .request
            .names
            .as_ref()
            .and_then(|names| names.of(index))
        {
            Some(name) => name,
            None => Path::new(&source.path)
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| Fault::new(FaultCode::InvalidPath))?,
        };
        validate_leaf_name(leaf)?;
        let source_parent = Path::new(&source.path)
            .parent()
            .ok_or_else(|| Fault::new(FaultCode::InvalidPath))?;
        let parent = path_text(source_parent)?;
        let ancestors = match last.take() {
            Some(ancestors) if ancestors.parent == parent => ancestors,
            _ => {
                let pins = guarded_io::ancestors(
                    &[source_parent, Path::new(&destination.path)],
                    &HashSet::new(),
                )?;
                let mut ids = Vec::with_capacity(pins.len());
                for pin in &pins {
                    let info = guarded_io::info(pin)?;
                    let index =
                        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
                    ids.push((info.dwVolumeSerialNumber, index));
                }
                Arc::new(Ancestors {
                    parent: parent.to_owned(),
                    ids,
                    _pins: pins,
                })
            }
        };
        *last = Some(Arc::clone(&ancestors));
        // Native identities also reject case aliases and destination-inside-source,
        // without trusting textual prefixes or mapped drive spellings.
        if ancestors.ids.contains(&(source.volume, source.file_index)) {
            return Err(Fault::new(FaultCode::InvalidPath));
        }
        let target = Path::new(&destination.path).join(leaf);
        Ok(CheckedRoot {
            leaf: leaf.to_owned(),
            target: path_text(&target)?.to_owned(),
            ancestors,
        })
    }

    /// Writes one batch of finalize intents, then applies each folder's basic
    /// info under the gate's read guard: a stop either waits for that
    /// outcome or turns it into `Failed`/E_ABORT, so no finalize follows the
    /// first failure.
    fn finalize(&self, folders: Vec<(u64, Box<CreatedFolder>)>) {
        let pairs: Vec<_> = folders
            .iter()
            .map(|(_, folder)| (folder.source.path.as_str(), folder.target.path.as_str()))
            .collect();
        let written = pairs.len();
        let recorded = self.record(&pairs);
        drop(pairs);
        if !recorded {
            return;
        }
        for (id, folder) in folders {
            if self.request.cancel.load(Ordering::Acquire) {
                self.stop(Fault::new(FaultCode::Cancelled));
            }
            let gate = self.read_gate();
            let reported = if gate.is_some() {
                drop(gate);
                self.report(aborted(&folder.source, &folder.target.path))
            } else {
                match finalize_folder(&folder) {
                    (failed, Some(error)) => {
                        drop(gate);
                        self.stop(error);
                        self.report(failed)
                    }
                    (changed, None) => {
                        let emitted = self.request.sink.outcome(changed);
                        drop(gate);
                        match emitted {
                            Ok(()) => true,
                            Err(error) => {
                                self.stop(error);
                                false
                            }
                        }
                    }
                }
            };
            drop(folder);
            if !reported {
                break;
            }
            self.finalized(id);
        }
        self.confirm(written);
    }
}

/// Opens a root (today's open, with its identity recheck) and prepares it.
fn open_and_prepare(
    source: &OperationSource,
    parent: &Arc<TargetFolder>,
    name: &str,
    skip_existing: bool,
    plan: &EnginePlan,
) -> Result<Entry, PrepareFailure> {
    timed!(OpenSource, guarded_io::open(source, false))
        .and_then(|input| prepare_entry(source, input, parent, name, skip_existing, plan))
        .map_err(|error| {
            let target = Path::new(&parent.path).join(name);
            let failed = path_text(&target)
                .ok()
                .map(|target| outcome(source, target, ItemStatus::Failed, E_FAIL));
            (error, failed)
        })
}

/// Opens one listed child relative to its pinned parent and prepares it.
fn prepare_child(
    listed: Result<ListedChild, Fault>,
    folder: &CreatedFolder,
    depth: usize,
    skip_existing: bool,
    plan: &EnginePlan,
) -> Result<Entry, PrepareFailure> {
    // A later listing error stops the copy with no outcome, as `ReadDir::next`
    // errors did. The first query already ran in `apply_entry`.
    let listed = listed.map_err(|error| (error, None))?;
    let target = Path::new(&folder.target.path).join(&listed.name);
    let target = path_text(&target).map_err(|error| (error, None))?;
    let ids = ListedIds::for_source(plan.source);
    let (child, input) =
        open_child(&folder.pin, &folder.source, &listed, ids).map_err(|error| {
            let source = Path::new(&folder.source.path).join(&listed.name);
            let failed = path_text(&source).ok().map(|source| ItemOutcome {
                source: source.to_owned(),
                destination: Some(target.to_owned()),
                status: ItemStatus::Failed,
                hresult: E_FAIL,
            });
            (error, failed)
        })?;
    if child.kind == EntryKind::Folder && depth >= MAX_DEPTH {
        return Err((Fault::new(FaultCode::ResourceLimit), None));
    }
    prepare_entry(
        &child,
        input,
        &folder.target,
        &listed.name,
        skip_existing,
        plan,
    )
    .map_err(|error| {
        let failed = outcome(&child, target, ItemStatus::Failed, E_FAIL);
        (error, Some(failed))
    })
}

#[cfg(test)]
mod tests {
    //! Task 3's batch-close rule and the scheduler's counters, on the private
    //! types. `Batch::started` stands in for the clock, so the window is
    //! tested without waiting for it.
    use super::*;
    use std::time::Duration;

    /// A batch holding one skipped item, opened at `started`.
    fn open_batch(started: Instant) -> Batch {
        let mut batch = Batch::default();
        batch.push(Item::Skip {
            outcome: ItemOutcome {
                source: "source".into(),
                destination: None,
                status: ItemStatus::Skipped,
                hresult: 0,
            },
            parent: Parent::Root(0),
        });
        batch.started = Some(started);
        batch
    }

    /// An opening time the window cannot run out from during a test.
    fn later() -> Instant {
        Instant::now() + Duration::from_secs(3600)
    }

    #[test]
    fn a_batch_closes_at_the_handle_limit() {
        let mut batch = open_batch(later());
        batch.handles = BATCH_HANDLE_LIMIT - 1;
        assert!(!batch.should_close());
        batch.handles = BATCH_HANDLE_LIMIT;
        assert!(batch.should_close());
    }

    #[test]
    fn a_batch_closes_at_the_intent_limit() {
        let mut batch = open_batch(later());
        batch.intents = INTENT_BATCH_LIMIT - 1;
        assert!(!batch.should_close());
        batch.intents = INTENT_BATCH_LIMIT;
        assert!(batch.should_close());
    }

    #[test]
    fn a_batch_closes_once_its_window_has_passed() {
        assert!(!open_batch(later()).should_close());
        let opened = Instant::now().checked_sub(INTENT_BATCH_WINDOW).unwrap();
        assert!(open_batch(opened).should_close());
    }

    #[test]
    fn an_empty_batch_never_closes() {
        let batch = Batch {
            handles: BATCH_HANDLE_LIMIT,
            intents: INTENT_BATCH_LIMIT,
            started: Instant::now().checked_sub(INTENT_BATCH_WINDOW),
            ..Batch::default()
        };
        assert!(!batch.should_close());
    }

    #[test]
    fn settle_takes_from_the_count() {
        let mut count = 3;
        settle(&mut count, 2);
        assert_eq!(count, 1);
        settle(&mut count, 1);
        assert_eq!(count, 0);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "accounting underflow")]
    fn settle_panics_on_underflow_in_a_test_build() {
        let mut count = 1;
        settle(&mut count, 2);
    }
}
