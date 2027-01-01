//! Pushes watch, operation and copy-job changes to the main window, so the
//! webview asks for them only when told (and on a slow safety net) instead
//! of polling. The events carry no payload: the webview reads the state with
//! the existing commands.
use super::{operation_runtime::DesktopOperations, remote::DesktopRemote};
use projectpane_core::{
    domain::{Fault, FaultCode, operations::OperationStatus},
    services::{
        copy_jobs::{CopyJobs, Snapshot},
        operations::{OperationCloseState, OperationRuntimeState, OperationService},
        remote::jobs::{RemoteJob, RemoteJobs},
        watch::{MIN_POLL_GAP, WatchHub, WatchUpdate},
    },
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{Mutex, Notify};

const WATCH_EVENT: &str = "projectpane-watch";
const OPERATION_STATE_EVENT: &str = "projectpane-operation-state";
const COPY_JOBS_EVENT: &str = "projectpane-copy-jobs";
/// How often the watch target is polled.
const WATCH_INTERVAL: Duration = Duration::from_millis(500);
/// How often the state is compared while an operation runs or the close
/// sequence moves on its own: progress reaches the window at most four times
/// a second.
const OPERATION_INTERVAL: Duration = Duration::from_millis(250);
/// How often the job list is compared while a copy or delete job runs.
const COPY_JOB_INTERVAL: Duration = Duration::from_millis(500);
/// A new watch target retries a busy watch service this often, this many
/// times. Busy then means a shutdown holds the service.
const WATCH_BUSY_RETRY: Duration = Duration::from_millis(50);
const WATCH_BUSY_ATTEMPTS: u32 = 40;

/// Starts the watch poller and the operation and copy-job emitters.
pub fn spawn(app: &AppHandle) {
    // The watch service and its owner are managed on Windows only.
    if cfg!(windows) {
        let watch = app.clone();
        tauri::async_runtime::spawn(async move {
            let owner = watch.state::<WatchOwner>();
            let hub = watch.state::<WatchHub>();
            poll_watch_target(&owner, &*hub, WATCH_INTERVAL, || {
                let _ = watch.emit_to("main", WATCH_EVENT, ());
            })
            .await;
        });
    }
    let operations = app.clone();
    tauri::async_runtime::spawn(async move {
        let Ok(service) = operations.state::<DesktopOperations>().service().await else {
            return;
        };
        emit_changes(Operations(service), OPERATION_INTERVAL, || {
            let _ = operations.emit_to("main", OPERATION_STATE_EVENT, ());
        })
        .await;
    });
    let copies = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = copies.state::<DesktopOperations>();
        let list = CopyJobList {
            // There can be jobs with servers also without those of this PC.
            copies: super::copy_jobs::copies(&state).await.ok(),
            app: copies.clone(),
        };
        emit_changes(list, COPY_JOB_INTERVAL, || {
            let _ = copies.emit_to("main", COPY_JOBS_EVENT, ());
        })
        .await;
    });
}

/// True when `next` differs from the last bytes sent, and remembers it.
pub(crate) fn changed(last: &mut Option<Vec<u8>>, next: Vec<u8>) -> bool {
    if last.as_deref() == Some(next.as_slice()) {
        return false;
    }
    *last = Some(next);
    true
}

/// How a state may change after a read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pace {
    /// Also without a signal, as running progress does: compare each interval.
    Running,
    /// Only with a signal.
    Idle,
    /// Never again.
    Done,
}

pub(crate) trait ChangeSource {
    /// The state as bytes and its pace; `None` when it cannot be read.
    fn read(&self) -> impl Future<Output = Option<(Vec<u8>, Pace)>> + Send;
    /// Resolves after the next change signal, or at once for one not yet seen.
    fn signal(&self) -> impl Future<Output = ()> + Send;
}

/// Calls `emit` each time the state differs from the last one seen. The first
/// read is the baseline: the webview reads the state itself when it starts.
/// Ends when the state is done or cannot be read.
pub(crate) async fn emit_changes(source: impl ChangeSource, interval: Duration, emit: impl Fn()) {
    let mut last = None;
    loop {
        let Some((bytes, pace)) = source.read().await else {
            return;
        };
        let baseline = last.is_none();
        if changed(&mut last, bytes) && !baseline {
            emit();
        }
        match pace {
            Pace::Done => return,
            Pace::Running => {
                tokio::select! {
                    () = tokio::time::sleep(interval) => {}
                    () = source.signal() => {}
                }
            }
            Pace::Idle => source.signal().await,
        }
    }
}

struct Operations(Arc<OperationService>);

impl ChangeSource for Operations {
    async fn read(&self) -> Option<(Vec<u8>, Pace)> {
        let state = self.0.state().await.ok()?;
        let bytes = serde_json::to_vec(&state).ok()?;
        Some((bytes, operation_pace(&state)))
    }
    async fn signal(&self) {
        self.0.changed().await;
    }
}

fn operation_pace(state: &OperationRuntimeState) -> Pace {
    if state.close_state == OperationCloseState::Stopped {
        return Pace::Done;
    }
    let working = state.progress.is_some()
        || state.operations.iter().any(|operation| {
            matches!(
                operation.status,
                OperationStatus::Queued
                    | OperationStatus::AwaitingUserDecision
                    | OperationStatus::Running
                    | OperationStatus::CancelRequested
            )
        });
    if working
        || matches!(
            state.close_state,
            OperationCloseState::Waiting | OperationCloseState::Stopping
        )
    {
        Pace::Running
    } else {
        Pace::Idle
    }
}

/// The jobs of this PC and those with servers.
struct CopyJobList {
    copies: Option<Arc<CopyJobs>>,
    app: AppHandle,
}

impl ChangeSource for CopyJobList {
    async fn read(&self) -> Option<(Vec<u8>, Pace)> {
        let copies = match self.copies.clone() {
            Some(copies) => tokio::task::spawn_blocking(move || copies.list())
                .await
                .ok()?
                .ok()?,
            None => Vec::new(),
        };
        let remote = self.app.state::<DesktopRemote>();
        let servers = remote.current_jobs().map(RemoteJobs::list);
        job_state(&copies, &servers.unwrap_or_default())
    }
    async fn signal(&self) {
        let state = self.app.state::<DesktopOperations>();
        state.copy_jobs_changed.notified().await;
    }
}

fn job_state(copies: &[Snapshot], servers: &[RemoteJob]) -> Option<(Vec<u8>, Pace)> {
    let mut all = copies.iter().chain(servers.iter().map(|job| &job.job));
    let pace = if all.any(|job| job.status.active()) {
        Pace::Running
    } else {
        Pace::Idle
    };
    Some((serde_json::to_vec(&(copies, servers)).ok()?, pace))
}

/// What the service has seen of the current watch target since the webview
/// last asked.
#[derive(Debug, Default)]
pub(crate) struct WatchAccumulator {
    paths: Vec<String>,
    changed: u8,
    unavailable: u8,
    /// The unavailable bits the webview last received.
    reported: u8,
    /// Sticky until the target changes: the watch service does not restart.
    failure: Option<Fault>,
    /// The webview was told and has not asked since.
    signalled: bool,
}

impl WatchAccumulator {
    /// The paths to poll; none while the target is empty or failed.
    fn pollable(&self) -> Option<Vec<String>> {
        (!self.paths.is_empty() && self.failure.is_none()).then(|| self.paths.clone())
    }

    /// Records a poll of the target. True when the webview should be told:
    /// on a change bit, a changed unavailable mask or a failure, once until
    /// it asks. A busy poll is skipped.
    pub(crate) fn record(&mut self, result: Result<WatchUpdate, Fault>) -> bool {
        match result {
            Ok(update) => {
                self.changed |= update.changed;
                self.unavailable = update.unavailable;
            }
            Err(fault) if fault.code == FaultCode::Busy => return false,
            Err(fault) => self.failure = Some(fault),
        }
        let news = self.changed & !self.unavailable != 0
            || self.unavailable != self.reported
            || self.failure.is_some();
        if news && !self.signalled {
            self.signalled = true;
            return true;
        }
        false
    }

    /// The webview asks for `paths`. When they are the target, returns what
    /// was seen since it last asked and clears it; else `None`: the target
    /// must change.
    pub(crate) fn take(&mut self, paths: &[String]) -> Option<Result<WatchUpdate, Fault>> {
        if paths != self.paths.as_slice() {
            return None;
        }
        self.signalled = false;
        if let Some(fault) = &self.failure {
            return Some(Err(fault.clone()));
        }
        let update = WatchUpdate {
            changed: self.changed & !self.unavailable,
            unavailable: self.unavailable,
        };
        self.changed = 0;
        self.reported = self.unavailable;
        Some(Ok(update))
    }

    /// Makes `paths` the target. `result` is the poll that subscribed them;
    /// it is returned for the webview with the changes already seen for the
    /// paths that stay in the target, moved to their new slots. The service
    /// reset those paths' signals when it reported them, so they are not
    /// reported again. Changes of paths that left the target are dropped, so
    /// they never reach another folder's pane.
    pub(crate) fn retarget(
        &mut self,
        paths: Vec<String>,
        result: Result<WatchUpdate, Fault>,
    ) -> Result<WatchUpdate, Fault> {
        let kept = paths
            .iter()
            .enumerate()
            .filter(|(_, path)| {
                self.paths
                    .iter()
                    .enumerate()
                    .any(|(old, previous)| previous == *path && self.changed & bit(old) != 0)
            })
            .fold(0, |mask, (index, _)| mask | bit(index));
        *self = Self {
            paths,
            ..Self::default()
        };
        match result {
            Ok(update) => {
                self.unavailable = update.unavailable;
                self.reported = update.unavailable;
                Ok(WatchUpdate {
                    changed: (update.changed | kept) & !update.unavailable,
                    unavailable: update.unavailable,
                })
            }
            Err(fault) => {
                self.failure = Some(fault.clone());
                Err(fault)
            }
        }
    }
}

/// The mask bit of slot `index`; none past the mask's width.
fn bit(index: usize) -> u8 {
    u32::try_from(index)
        .ok()
        .and_then(|index| 1_u8.checked_shl(index))
        .unwrap_or(0)
}

/// A watch service as the owner polls it.
pub(crate) trait WatchPoll: Sync {
    fn poll_paths(
        &self,
        paths: Vec<String>,
    ) -> impl Future<Output = Result<WatchUpdate, Fault>> + Send;
}

impl WatchPoll for WatchHub {
    fn poll_paths(
        &self,
        paths: Vec<String>,
    ) -> impl Future<Output = Result<WatchUpdate, Fault>> + Send {
        self.poll(paths)
    }
}

/// The one caller of the watch service: the poller and the webview's
/// requests take turns on one lock, so a request is never refused as busy.
pub struct WatchOwner {
    state: Mutex<Owned>,
    /// The target changed: the poller restarts its interval.
    retargeted: Notify,
    /// The service's shortest time between two polls.
    gap: Duration,
}

struct Owned {
    accumulator: WatchAccumulator,
    /// When the last poll started.
    last: Option<Instant>,
}

impl Default for WatchOwner {
    fn default() -> Self {
        Self::new(MIN_POLL_GAP)
    }
}

/// What one turn of the poller did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Turn {
    /// The target is empty or failed: nothing to poll until it changes.
    Idle,
    /// Polled, or too soon after the webview's own poll. True when the
    /// webview should be told.
    Polled(bool),
    /// The poll failed. A watch service that failed or closed stays so, so
    /// the poller ends. True when the webview should be told.
    Failed(bool),
}

impl WatchOwner {
    pub(crate) fn new(gap: Duration) -> Self {
        Self {
            state: Mutex::new(Owned {
                accumulator: WatchAccumulator::default(),
                last: None,
            }),
            retargeted: Notify::new(),
            gap,
        }
    }

    /// The webview's request. For the current target it returns what the
    /// poller saw since the last request. For new paths it waits its turn and
    /// the service's gap, then subscribes them and returns that poll's result,
    /// whose change bits are the newly watched paths and the changes already
    /// seen for paths that stay.
    pub async fn request(
        &self,
        paths: Vec<String>,
        service: &impl WatchPoll,
    ) -> Result<WatchUpdate, Fault> {
        let mut owned = self.state.lock().await;
        if let Some(result) = owned.accumulator.take(&paths) {
            return result;
        }
        if let Some(last) = owned.last {
            tokio::time::sleep_until((last + self.gap).into()).await;
        }
        let mut attempts = 0;
        let result = loop {
            owned.last = Some(Instant::now());
            match service.poll_paths(paths.clone()).await {
                Err(fault) if fault.code == FaultCode::Busy && attempts < WATCH_BUSY_ATTEMPTS => {
                    attempts += 1;
                    tokio::time::sleep(WATCH_BUSY_RETRY).await;
                }
                result => break result,
            }
        };
        if result
            .as_ref()
            .is_err_and(|fault| fault.code == FaultCode::Busy)
        {
            return result;
        }
        let result = owned.accumulator.retarget(paths, result);
        self.retargeted.notify_one();
        result
    }

    /// One poll of the current target by the poller.
    pub(crate) async fn turn(&self, service: &impl WatchPoll) -> Turn {
        let mut owned = self.state.lock().await;
        let Some(paths) = owned.accumulator.pollable() else {
            return Turn::Idle;
        };
        if owned.last.is_some_and(|last| last.elapsed() < self.gap) {
            return Turn::Polled(false);
        }
        owned.last = Some(Instant::now());
        let result = service.poll_paths(paths).await;
        let failed = result
            .as_ref()
            .is_err_and(|fault| fault.code != FaultCode::Busy);
        let tell = owned.accumulator.record(result);
        if failed {
            Turn::Failed(tell)
        } else {
            Turn::Polled(tell)
        }
    }
}

/// Polls the target each `interval` and calls `signal` when the webview
/// should ask. An empty or failed target is not polled, so no worker starts
/// for it; the interval restarts after each target change. Ends when a poll
/// fails, as it does once the watch service is closed at exit.
pub(crate) async fn poll_watch_target(
    owner: &WatchOwner,
    service: &impl WatchPoll,
    interval: Duration,
    signal: impl Fn(),
) {
    let mut ticks = tokio::time::interval(interval);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut idle = true;
    loop {
        tokio::select! {
            _ = ticks.tick(), if !idle => {}
            () = owner.retargeted.notified() => {
                idle = false;
                ticks.reset();
                continue;
            }
        }
        match owner.turn(service).await {
            Turn::Idle => idle = true,
            Turn::Polled(tell) => {
                if tell {
                    signal();
                }
            }
            Turn::Failed(tell) => {
                if tell {
                    signal();
                }
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use projectpane_core::domain::remote::ServerName;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    };

    fn update(changed: u8, unavailable: u8) -> Result<WatchUpdate, Fault> {
        Ok(WatchUpdate {
            changed,
            unavailable,
        })
    }
    fn paths(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }
    fn taken(accumulator: &mut WatchAccumulator, target: &[String]) -> (u8, u8) {
        let update = accumulator.take(target).unwrap().unwrap();
        (update.changed, update.unavailable)
    }

    #[test]
    fn emitter_compares_bytes() {
        let mut last = None;
        assert!(changed(&mut last, b"one".to_vec()));
        assert!(!changed(&mut last, b"one".to_vec()));
        assert!(changed(&mut last, b"two".to_vec()));
        assert!(!changed(&mut last, b"two".to_vec()));
    }

    #[test]
    fn running_operation_progress_is_compared_four_times_a_second() {
        assert_eq!(OPERATION_INTERVAL, Duration::from_millis(250));
    }

    #[test]
    fn a_job_with_a_server_is_followed_like_one_of_this_pc() {
        let copy = |status: &str| -> Snapshot {
            let counts = serde_json::json!({"changed":0,"skipped":0,"failed":0,"unknown":0});
            let copy = serde_json::json!({
                "id": "x", "projectId": null, "status": status, "counts": counts,
                "rootsTotal": 1, "rootsCompleted": 0, "outcomeCount": 0, "journalSaved": true,
            });
            serde_json::from_value(copy).unwrap()
        };
        let upload = |status: &str| RemoteJob {
            job: copy(status),
            server: ServerName::parse("test-server").unwrap(),
            unseen: false,
            waits: false,
        };
        let (none, idle) = job_state(&[], &[]).unwrap();
        assert_eq!(idle, Pace::Idle);
        let (ended, idle) = job_state(&[copy("succeeded")], &[upload("failed")]).unwrap();
        assert_eq!(idle, Pace::Idle);
        let (running, pace) = job_state(&[copy("succeeded")], &[upload("running")]).unwrap();
        assert_eq!(pace, Pace::Running);
        let (_, pace) = job_state(&[copy("running")], &[]).unwrap();
        assert_eq!(pace, Pace::Running);
        // Each of them is another state.
        assert!(none != ended && ended != running);
        let (unseen, waits) = (upload("failed"), upload("running"));
        let unseen = RemoteJob {
            unseen: true,
            ..unseen
        };
        let waits = RemoteJob {
            waits: true,
            ..waits
        };
        let (unseen, idle) = job_state(&[copy("succeeded")], &[unseen]).unwrap();
        assert_eq!(idle, Pace::Idle);
        let (waits, _) = job_state(&[copy("succeeded")], &[waits]).unwrap();
        assert!(unseen != ended && waits != running);
    }

    #[test]
    fn accumulates_bits_until_taken() {
        let target = paths(&["C:\\a", "C:\\b"]);
        let mut accumulator = WatchAccumulator::default();
        let _ = accumulator.retarget(target.clone(), update(0b11, 0));
        assert!(
            accumulator.record(update(0b01, 0)),
            "the first change signals"
        );
        assert!(
            !accumulator.record(update(0b10, 0)),
            "one signal until taken"
        );
        assert!(!accumulator.record(update(0, 0)));
        assert_eq!(taken(&mut accumulator, &target), (0b11, 0));
        assert_eq!(taken(&mut accumulator, &target), (0, 0));
        assert!(!accumulator.record(update(0, 0)), "nothing new, no signal");
        assert!(
            accumulator.record(update(0b10, 0)),
            "signals again after a take"
        );
        assert_eq!(taken(&mut accumulator, &target), (0b10, 0));
    }

    #[test]
    fn unavailable_bits_and_failures_signal() {
        let target = paths(&["C:\\a", "C:\\b"]);
        let mut accumulator = WatchAccumulator::default();
        let _ = accumulator.retarget(target.clone(), update(0b11, 0));
        assert!(accumulator.record(update(0b01, 0b10)));
        assert_eq!(taken(&mut accumulator, &target), (0b01, 0b10));
        assert!(
            !accumulator.record(update(0, 0b10)),
            "an unchanged mask is old news"
        );
        assert!(accumulator.record(update(0, 0)), "a cleared mask is news");
        assert_eq!(taken(&mut accumulator, &target), (0, 0));
        // A bit seen before its slot became unavailable is not reported as a change.
        assert!(accumulator.record(update(0b10, 0)));
        assert!(!accumulator.record(update(0, 0b10)));
        assert_eq!(taken(&mut accumulator, &target), (0, 0b10));
        let busy = Err(Fault::new(FaultCode::Busy));
        assert!(!accumulator.record(busy), "a busy poll is skipped");
        assert!(accumulator.record(Err(Fault::new(FaultCode::WorkerUnavailable))));
        for _ in 0..2 {
            assert_eq!(
                accumulator.take(&target).unwrap().unwrap_err().code,
                FaultCode::WorkerUnavailable
            );
        }
    }

    #[test]
    fn taking_with_different_paths_resets() {
        let old = paths(&["C:\\a", "C:\\b"]);
        let new = paths(&["C:\\c", "C:\\a"]);
        let mut accumulator = WatchAccumulator::default();
        let _ = accumulator.retarget(old.clone(), update(0b11, 0));
        assert!(accumulator.record(update(0b10, 0)));
        assert!(
            accumulator.take(&new).is_none(),
            "a new target needs a poll"
        );
        // The bit of the path that left is dropped; the new path's admission
        // is the only bit, and nothing is kept for the next take.
        assert_eq!(
            accumulator.retarget(new.clone(), update(0b01, 0)),
            update(0b01, 0)
        );
        assert_eq!(taken(&mut accumulator, &new), (0, 0));
        assert!(accumulator.take(&old).is_none());
        assert!(
            accumulator.record(update(0b01, 0b10)),
            "signals for the new target"
        );
        assert_eq!(taken(&mut accumulator, &new), (0b01, 0b10));
    }

    #[test]
    fn a_change_seen_for_a_path_that_stays_survives_a_retarget() {
        let (a, b, c) = (r"C:\a", r"C:\b", r"C:\c");
        let mut accumulator = WatchAccumulator::default();
        let _ = accumulator.retarget(paths(&[a, b, c]), update(0b111, 0));
        assert!(accumulator.record(update(0b110, 0)), "b and c changed");
        // b moves from slot 1 to slot 0 and keeps its bit; c left, so its
        // bit is dropped; a stays without a change; x is admitted in slot 1.
        let moved = paths(&[b, r"C:\x", a]);
        assert_eq!(
            accumulator.retarget(moved.clone(), update(0b010, 0)),
            update(0b011, 0)
        );
        assert_eq!(taken(&mut accumulator, &moved), (0, 0), "reported once");
        // A kept bit for a path that is now unavailable is not a change.
        assert!(accumulator.record(update(0b001, 0)));
        let again = paths(&[r"C:\y", b]);
        assert_eq!(
            accumulator.retarget(again.clone(), update(0b01, 0b10)),
            update(0b01, 0b10)
        );
        assert_eq!(taken(&mut accumulator, &again), (0, 0b10));
    }

    struct FakeSource {
        state: Mutex<(u32, Pace)>,
        signal: Notify,
        reads: AtomicUsize,
    }
    impl FakeSource {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                state: Mutex::new((0, Pace::Idle)),
                signal: Notify::new(),
                reads: AtomicUsize::new(0),
            })
        }
        fn set(&self, value: u32, pace: Pace) {
            *self.state.lock().unwrap() = (value, pace);
            self.signal.notify_one();
        }
    }
    impl ChangeSource for Arc<FakeSource> {
        async fn read(&self) -> Option<(Vec<u8>, Pace)> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let (value, pace) = *self.state.lock().unwrap();
            Some((value.to_le_bytes().to_vec(), pace))
        }
        async fn signal(&self) {
            self.signal.notified().await;
        }
    }
    fn spawn_emitter(
        source: &Arc<FakeSource>,
        interval: Duration,
    ) -> (
        tokio::sync::mpsc::UnboundedReceiver<()>,
        tokio::task::JoinHandle<()>,
    ) {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(emit_changes(source.clone(), interval, move || {
            let _ = sender.send(());
        }));
        (receiver, task)
    }

    #[tokio::test]
    async fn idle_emitter_sends_nothing_for_two_seconds() {
        let source = FakeSource::new();
        let (mut emitted, task) = spawn_emitter(&source, Duration::from_millis(100));
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(emitted.try_recv().is_err(), "no change, no event");
        assert_eq!(source.reads.load(Ordering::SeqCst), 1, "idle reads once");
        task.abort();
    }

    #[tokio::test]
    async fn submitting_work_wakes_the_emitter_within_200ms() {
        let source = FakeSource::new();
        // A slow running pace: only the submit signal can wake it in time.
        let (mut emitted, task) = spawn_emitter(&source, Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(300)).await;
        while emitted.try_recv().is_ok() {}
        let started = std::time::Instant::now();
        source.set(1, Pace::Running);
        tokio::time::timeout(Duration::from_millis(200), emitted.recv())
            .await
            .expect("the emitter woke within 200 ms")
            .unwrap();
        assert!(started.elapsed() < Duration::from_millis(200));
        task.abort();
    }

    #[tokio::test]
    async fn running_emitter_compares_each_interval_and_stops_when_done() {
        let source = FakeSource::new();
        let (mut emitted, task) = spawn_emitter(&source, Duration::from_millis(50));
        while source.reads.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        source.set(1, Pace::Running);
        tokio::time::timeout(Duration::from_millis(500), emitted.recv())
            .await
            .expect("a signalled change is sent")
            .unwrap();
        // A change without a signal, as a progress counter makes.
        *source.state.lock().unwrap() = (2, Pace::Running);
        tokio::time::timeout(Duration::from_millis(500), emitted.recv())
            .await
            .expect("a running state is compared each interval")
            .unwrap();
        source.set(3, Pace::Done);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("the emitter ends when done")
            .unwrap();
        assert!(emitted.try_recv().is_ok(), "the final state is sent");
    }

    /// Answers like the watch service: a poll within the gap of the last one
    /// is refused as busy, new paths are marked, and `change` is reported once.
    struct FakeHub {
        gap: Duration,
        calls: Mutex<Vec<(Instant, Vec<String>)>>,
        busy: AtomicUsize,
        fail: AtomicBool,
        change: AtomicU8,
    }
    impl FakeHub {
        fn new(gap: Duration) -> Arc<Self> {
            Arc::new(Self {
                gap,
                calls: Mutex::default(),
                busy: AtomicUsize::new(0),
                fail: AtomicBool::new(false),
                change: AtomicU8::new(0),
            })
        }
        fn polls(&self) -> usize {
            self.calls.lock().unwrap().len()
        }
    }
    impl WatchPoll for FakeHub {
        async fn poll_paths(&self, paths: Vec<String>) -> Result<WatchUpdate, Fault> {
            let admitted = {
                let mut calls = self.calls.lock().unwrap();
                let now = Instant::now();
                if calls
                    .last()
                    .is_some_and(|(last, _)| now.duration_since(*last) < self.gap)
                {
                    self.busy.fetch_add(1, Ordering::SeqCst);
                    return Err(Fault::new(FaultCode::Busy));
                }
                let previous = calls
                    .last()
                    .map(|(_, paths)| paths.clone())
                    .unwrap_or_default();
                calls.push((now, paths.clone()));
                paths
                    .iter()
                    .enumerate()
                    .filter(|(_, path)| !previous.contains(path))
                    .fold(0u8, |mask, (index, _)| mask | (1 << index))
            };
            // A worker exchange takes a moment.
            tokio::time::sleep(Duration::from_millis(5)).await;
            if self.fail.load(Ordering::SeqCst) {
                return Err(Fault::new(FaultCode::WorkerUnavailable));
            }
            update(admitted | self.change.swap(0, Ordering::SeqCst), 0)
        }
    }
    fn spawn_poller(
        owner: &Arc<WatchOwner>,
        hub: &Arc<FakeHub>,
        interval: Duration,
    ) -> (
        tokio::sync::mpsc::UnboundedReceiver<()>,
        tokio::task::JoinHandle<()>,
    ) {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let (owner, hub) = (owner.clone(), hub.clone());
        let task = tokio::spawn(async move {
            poll_watch_target(&owner, &*hub, interval, move || {
                let _ = sender.send(());
            })
            .await;
        });
        (receiver, task)
    }

    #[tokio::test]
    async fn a_new_target_waits_its_turn_instead_of_being_refused() {
        let hub = FakeHub::new(Duration::from_millis(150));
        let owner = Arc::new(WatchOwner::new(hub.gap));
        let (_signals, poller) = spawn_poller(&owner, &hub, Duration::from_millis(40));
        for round in 0..6u64 {
            let target = vec![format!(r"C:\{round}")];
            let update = owner
                .request(target, &*hub)
                .await
                .expect("a new target is never refused");
            assert_eq!(update.changed, 1, "the newly watched path is marked");
            tokio::time::sleep(Duration::from_millis(35 * round)).await;
        }
        assert_eq!(
            hub.busy.load(Ordering::SeqCst),
            0,
            "no poll came within the gap"
        );
        assert!(hub.polls() > 6, "the poller polled between the requests");
        poller.abort();
    }

    #[tokio::test]
    async fn an_empty_or_failed_target_is_never_polled() {
        let hub = FakeHub::new(Duration::from_millis(10));
        let owner = WatchOwner::new(hub.gap);
        assert_eq!(owner.turn(&*hub).await, Turn::Idle);
        assert_eq!(owner.request(vec![], &*hub).await, update(0, 0));
        assert_eq!(hub.polls(), 0, "no worker starts for an empty target");
        hub.fail.store(true, Ordering::SeqCst);
        let target = vec![r"C:\a".to_owned()];
        assert_eq!(
            owner.request(target.clone(), &*hub).await.unwrap_err().code,
            FaultCode::WorkerUnavailable
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(owner.turn(&*hub).await, Turn::Idle);
        assert_eq!(
            owner.request(target, &*hub).await.unwrap_err().code,
            FaultCode::WorkerUnavailable
        );
        assert_eq!(hub.polls(), 1, "a failed target is not polled again");
    }

    #[tokio::test]
    async fn the_poller_signals_a_change_once_until_the_webview_asks() {
        let hub = FakeHub::new(Duration::from_millis(10));
        let owner = Arc::new(WatchOwner::new(hub.gap));
        let target = vec![r"C:\a".to_owned()];
        assert_eq!(owner.request(target.clone(), &*hub).await, update(1, 0));
        let (mut signals, poller) = spawn_poller(&owner, &hub, Duration::from_millis(30));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(signals.try_recv().is_err(), "no change, no signal");
        hub.change.store(1, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(1), signals.recv())
            .await
            .expect("a change is signalled")
            .unwrap();
        hub.change.store(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            signals.try_recv().is_err(),
            "one signal until the webview asks"
        );
        assert_eq!(owner.request(target.clone(), &*hub).await, update(1, 0));
        assert_eq!(owner.request(target, &*hub).await, update(0, 0));
        hub.change.store(1, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(1), signals.recv())
            .await
            .expect("signals again after the webview asked")
            .unwrap();
        poller.abort();
    }

    #[tokio::test]
    async fn the_poller_signals_a_failure_and_ends() {
        let hub = FakeHub::new(Duration::from_millis(10));
        let owner = Arc::new(WatchOwner::new(hub.gap));
        let target = vec![r"C:\a".to_owned()];
        assert_eq!(owner.request(target.clone(), &*hub).await, update(1, 0));
        let (mut signals, poller) = spawn_poller(&owner, &hub, Duration::from_millis(30));
        hub.fail.store(true, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(1), signals.recv())
            .await
            .expect("a failure is signalled")
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), poller)
            .await
            .expect("the poller ends")
            .unwrap();
        let polls = hub.polls();
        assert_eq!(
            owner.request(target, &*hub).await.unwrap_err().code,
            FaultCode::WorkerUnavailable
        );
        assert_eq!(hub.polls(), polls, "the failure is kept for the target");
    }

    #[tokio::test]
    async fn a_change_seen_before_another_pane_moves_is_still_reported() {
        let hub = FakeHub::new(Duration::from_millis(10));
        let owner = Arc::new(WatchOwner::new(hub.gap));
        let stays = r"C:\a".to_owned();
        assert_eq!(
            owner.request(vec![stays.clone()], &*hub).await,
            update(1, 0)
        );
        let (mut signals, poller) = spawn_poller(&owner, &hub, Duration::from_millis(30));
        hub.change.store(1, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(1), signals.recv())
            .await
            .expect("the change is signalled")
            .unwrap();
        // Another pane opens a folder before the webview asks: the new
        // target's answer carries the admission of the new folder in slot 0
        // and the change already seen for the folder that stays, now slot 1.
        let target = vec![r"C:\b".to_owned(), stays];
        assert_eq!(owner.request(target.clone(), &*hub).await, update(0b11, 0));
        assert_eq!(owner.request(target, &*hub).await, update(0, 0));
        poller.abort();
    }
}
