//! One long-lived thread hosts every Shell context menu. OLE is initialised
//! there once, Shell extensions stay loaded between menus, and COM interfaces
//! and HWND/HMENU never leave it.
use super::{
    OleApartment,
    context_menu::{self, MenuLease, MenuPhase, MenuSource, Parked},
    extension_menu::{self, Asked},
    shell_protocol::ExtensionTarget,
};
use crate::domain::{ExtensionItem, Fault, FaultCode};
use std::{
    cell::RefCell,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::WAIT_FAILED,
    System::Threading::{CreateEventW, INFINITE, SetEvent},
    UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
        PeekMessageW, QS_ALLINPUT, TranslateMessage, WM_QUIT,
    },
};

type Job = Box<dyn FnOnce() + Send + 'static>;

/// An item of an extension's menu that was chosen in the app's own menu.
pub struct ChosenItem {
    pub target: ExtensionTarget,
    /// `{CLSID}`.
    pub class: String,
    pub command: u32,
    pub label: String,
}

/// How long a menu built by `prepare` waits for its show.
pub(crate) const PREPARED_TTL: Duration = Duration::from_secs(10);

/// Runs Shell menu work on one thread, created on the first request.
pub struct ShellMenuHost {
    worker: Mutex<Option<Worker>>,
    /// Menus requested and not yet finished; `warm` and `prepare` yield to them.
    showing: Arc<AtomicUsize>,
    /// How long a prepared menu is kept: `PREPARED_TTL`, shorter in tests.
    prepared_ttl: Duration,
}

impl Default for ShellMenuHost {
    fn default() -> Self {
        Self {
            worker: Mutex::default(),
            showing: Arc::default(),
            prepared_ttl: PREPARED_TTL,
        }
    }
}

impl ShellMenuHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// `context_menu::show` on the host thread, after any job already queued
    /// there (such as a running `warm` or `prepare`). A `warm` or `prepare`
    /// asked for meanwhile is `Busy`. A menu kept by `prepare` is dropped
    /// before the build: without a key it is never used.
    pub fn show(
        &self,
        lease: MenuLease,
        parent: usize,
        paths: Vec<String>,
        phase: impl Fn(MenuPhase) + Send + 'static,
    ) -> Result<bool, Fault> {
        self.show_menu(lease, parent, None, paths, phase)
    }

    /// As `show`, for the empty space of the open folder `path`.
    pub fn show_background(
        &self,
        lease: MenuLease,
        parent: usize,
        path: String,
        phase: impl Fn(MenuPhase) + Send + 'static,
    ) -> Result<bool, Fault> {
        let _showing = Showing::new(&self.showing);
        self.run(move || {
            discard_prepared();
            context_menu::show(lease, parent, MenuSource::Background(path), phase)
        })
    }

    /// As `show`, but shows the menu `prepare` kept for the same `key` and the
    /// same `paths`, while it is fresh, instead of building one. A kept menu
    /// that does not match is dropped before the build.
    pub fn show_keyed(
        &self,
        lease: MenuLease,
        parent: usize,
        key: u64,
        paths: Vec<String>,
        phase: impl Fn(MenuPhase) + Send + 'static,
    ) -> Result<bool, Fault> {
        self.show_menu(lease, parent, Some(key), paths, phase)
    }

    fn show_menu(
        &self,
        lease: MenuLease,
        parent: usize,
        key: Option<u64>,
        paths: Vec<String>,
        phase: impl Fn(MenuPhase) + Send + 'static,
    ) -> Result<bool, Fault> {
        let _showing = Showing::new(&self.showing);
        self.run(move || {
            let source = match take_prepared(key, &paths) {
                Some(prepared) => MenuSource::Prepared(prepared),
                None => MenuSource::Items(paths),
            };
            context_menu::show(lease, parent, source, phase)
        })
    }

    /// Builds the Shell menu for `paths` on the host thread and keeps it there
    /// for a `show_keyed` with the same `key` and `paths`, for at most
    /// `PREPARED_TTL`. It replaces a menu kept before. `Busy` while a menu is
    /// requested or showing; it takes no `MenuSession` lease.
    pub fn prepare(&self, key: u64, paths: Vec<String>) -> Result<(), Fault> {
        if self.showing.load(Ordering::Acquire) > 0 {
            return Err(Fault::new(FaultCode::Busy));
        }
        let showing = Arc::clone(&self.showing);
        let ttl = self.prepared_ttl;
        self.run(move || prepare_here(&showing, key, paths, ttl))
    }

    /// Builds the Shell menu for `path` on the host thread and discards it.
    /// `Busy` while a menu is requested or showing. While a fresh prepared
    /// menu is kept nothing is built: its Shell extensions are loaded already.
    pub fn warm(&self, path: String) -> Result<(), Fault> {
        if self.showing.load(Ordering::Acquire) > 0 {
            return Err(Fault::new(FaultCode::Busy));
        }
        self.run(move || {
            if holds_fresh_prepared() {
                return Ok(());
            }
            discard_prepared();
            context_menu::warm(path)
        })
    }

    /// The items the extension `class` offers for `target`. `reading` is called
    /// on the host thread right before the extension is loaded, so earlier jobs
    /// are over and the paths are looked up by then. `Busy` while a menu is requested or showing.
    pub fn read_extension(
        &self,
        target: ExtensionTarget,
        class: String,
        reading: impl FnOnce() + Send + 'static,
    ) -> Result<Vec<ExtensionItem>, Fault> {
        let busy = |showing: &AtomicUsize| {
            (showing.load(Ordering::Acquire) > 0).then(|| Fault::new(FaultCode::Busy))
        };
        if let Some(fault) = busy(&self.showing) {
            return Err(fault);
        }
        let showing = Arc::clone(&self.showing);
        self.run(move || {
            if let Some(fault) = busy(&showing) {
                return Err(fault);
            }
            discard_prepared();
            let asked = Asked::new(&target)?;
            reading();
            extension_menu::read(&asked, &class)
        })
    }

    /// Runs the item `command` of the extension `class` for `target`, if it is
    /// still called `label`; `reading` as for `read_extension`.
    pub fn run_extension(
        &self,
        lease: MenuLease,
        parent: usize,
        item: ChosenItem,
        reading: impl FnOnce() + Send + 'static,
        phase: impl Fn(MenuPhase) + Send + 'static,
    ) -> Result<bool, Fault> {
        let _showing = Showing::new(&self.showing);
        self.run(move || {
            if lease.cancelled() {
                return Ok(false);
            }
            discard_prepared();
            let asked = Asked::new(&item.target)?;
            reading();
            extension_menu::run(&item, &asked, parent, &phase)
        })
    }

    /// Runs `job` on the host thread and waits for its result. Tests inject
    /// jobs through it too.
    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> Result<T, Fault> + Send + 'static,
    ) -> Result<T, Fault> {
        let (reply, result) = mpsc::sync_channel(1);
        self.submit(Box::new(move || {
            let _ = reply.send(job());
        }))?;
        // A job that panicked, or a thread that ended first, drops `reply`.
        result
            .recv()
            .map_err(|_| Fault::new(FaultCode::WorkerUnavailable))?
    }

    fn submit(&self, mut job: Job) -> Result<(), Fault> {
        let mut worker = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(current) = worker
            .as_ref()
            .filter(|current| !current.thread.is_finished())
        {
            match current.send(job) {
                Ok(()) => return Ok(()),
                // The thread ended after the check: start a new one.
                Err(returned) => job = returned,
            }
        }
        let fresh = Worker::spawn()?;
        fresh
            .send(job)
            .map_err(|_| Fault::new(FaultCode::WorkerUnavailable))?;
        *worker = Some(fresh);
        Ok(())
    }
}

impl Drop for ShellMenuHost {
    fn drop(&mut self) {
        let worker = self
            .worker
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(Worker { jobs, wake, .. }) = worker {
            // Disconnect, then wake the idle thread so it sees the end and returns.
            drop(jobs);
            // SAFETY: `wake` owns a live event handle for this call.
            unsafe { SetEvent(wake.as_raw_handle()) };
        }
    }
}

struct Showing<'a>(&'a AtomicUsize);
impl<'a> Showing<'a> {
    fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Self(count)
    }
}
impl Drop for Showing<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The host thread, its job queue and the event that wakes it.
struct Worker {
    jobs: Sender<Job>,
    wake: Arc<OwnedHandle>,
    thread: JoinHandle<()>,
}

impl Worker {
    fn spawn() -> Result<Self, Fault> {
        // SAFETY: null attributes and name create an unnamed, initially
        // unsignalled auto-reset event.
        let raw = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if raw.is_null() {
            return Err(Fault::from(std::io::Error::last_os_error()));
        }
        // SAFETY: CreateEventW returned a new handle; ownership moves here once
        // and the last of the two `Arc`s closes it.
        let wake = Arc::new(unsafe { OwnedHandle::from_raw_handle(raw) });
        let (jobs, queue) = mpsc::channel();
        let thread_wake = Arc::clone(&wake);
        let thread = thread::Builder::new()
            .name("projectpane-shell-menu".into())
            .spawn(move || serve(queue, &thread_wake))
            .map_err(|_| Fault::new(FaultCode::WorkerUnavailable))?;
        Ok(Self { jobs, wake, thread })
    }

    /// Queues `job` and wakes the thread; gives the job back if the thread is gone.
    fn send(&self, job: Job) -> Result<(), Job> {
        self.jobs.send(job).map_err(|error| error.0)?;
        // SAFETY: this worker owns the event handle for the call. The event
        // stays set until the thread waits, so a wake cannot be lost.
        unsafe { SetEvent(self.wake.as_raw_handle()) };
        Ok(())
    }
}

/// The menu `prepare` built, kept on the host thread: its COM interfaces and
/// HMENU never leave it.
struct Prepared {
    key: u64,
    paths: Vec<String>,
    expires: Instant,
    menu: Parked,
}

thread_local! {
    /// At most one prepared menu per host thread.
    static PREPARED: RefCell<Option<Prepared>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// When the host thread last let an expired prepared menu go.
    static EXPIRED_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Takes the prepared menu out of its slot. The caller drops it outside the
/// borrow, so COM releases never run while the slot is borrowed.
fn take_slot() -> Option<Prepared> {
    PREPARED.with(|slot| slot.borrow_mut().take())
}

/// Drops the prepared menu, if any: done before every other build on this
/// thread, so a kept menu never waits beside another one.
fn discard_prepared() {
    drop(take_slot());
}

fn holds_fresh_prepared() -> bool {
    PREPARED.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|prepared| Instant::now() < prepared.expires)
    })
}

/// For a show of `paths` under `key`: the prepared menu when the key and the
/// paths both match and it is fresh. Any other kept menu is dropped here, before
/// the show builds its own.
fn take_prepared(key: Option<u64>, paths: &[String]) -> Option<Parked> {
    let prepared = take_slot()?;
    if key == Some(prepared.key)
        && prepared.paths.as_slice() == paths
        && Instant::now() < prepared.expires
    {
        Some(prepared.menu)
    } else {
        None
    }
}

/// `prepare` on the host thread. A show asked for after this job was queued
/// runs right behind it and builds its own menu, so this one builds nothing.
/// A fresh menu kept for the same key and paths stays as it is: building it
/// again would only run the Shell extensions again.
fn prepare_here(
    showing: &AtomicUsize,
    key: u64,
    paths: Vec<String>,
    ttl: Duration,
) -> Result<(), Fault> {
    if showing.load(Ordering::Acquire) > 0 {
        return Err(Fault::new(FaultCode::Busy));
    }
    let kept = PREPARED.with(|slot| {
        slot.borrow().as_ref().is_some_and(|prepared| {
            prepared.key == key && prepared.paths == paths && Instant::now() < prepared.expires
        })
    });
    if kept {
        return Ok(());
    }
    discard_prepared();
    let menu = context_menu::prepare(&paths)?;
    let prepared = Prepared {
        key,
        paths,
        expires: Instant::now() + ttl,
        menu,
    };
    let replaced = PREPARED.with(|slot| slot.replace(Some(prepared)));
    drop(replaced);
    Ok(())
}

/// Drops the prepared menu once its time is up.
fn discard_expired() {
    let expired = PREPARED.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot
            .as_ref()
            .is_some_and(|prepared| Instant::now() >= prepared.expires)
        {
            slot.take()
        } else {
            None
        }
    });
    if expired.is_some() {
        drop(expired);
        #[cfg(test)]
        EXPIRED_AT.set(Some(Instant::now()));
    }
}

/// Milliseconds the host thread may wait before the prepared menu expires,
/// rounded up; `INFINITE` when none is kept.
fn prepared_wait() -> u32 {
    PREPARED.with(|slot| match slot.borrow().as_ref() {
        None => INFINITE,
        Some(prepared) => {
            let left = prepared.expires.saturating_duration_since(Instant::now());
            let millis = left.as_nanos().div_ceil(1_000_000);
            u32::try_from(millis).map_or(INFINITE - 1, |millis| millis.min(INFINITE - 1))
        }
    })
}

/// Drops the prepared menu when the host thread ends, before OLE is
/// uninitialised: thread-local values are dropped only after that.
struct DiscardOnExit;
impl Drop for DiscardOnExit {
    fn drop(&mut self) {
        discard_prepared();
    }
}

fn serve(queue: Receiver<Job>, wake: &OwnedHandle) {
    // Dropping the queue on failure fails the waiting request; the next starts a new thread.
    let Ok(_ole) = OleApartment::new() else {
        return;
    };
    // Declared after `_ole`, so it drops first.
    let _prepared = DiscardOnExit;
    loop {
        match queue.try_recv() {
            // A job that panics drops its reply, so its caller gets a fault;
            // this thread keeps serving.
            Ok(job) => {
                let _ = catch_unwind(AssertUnwindSafe(job));
            }
            Err(TryRecvError::Disconnected) => return,
            Err(TryRecvError::Empty) => {
                if !pump(wake, prepared_wait()) {
                    return;
                }
                discard_expired();
            }
        }
    }
}

/// Dispatches this thread's window messages, then blocks until a message
/// arrives, `wake` is set or `timeout` milliseconds pass. False when the
/// thread should end.
fn pump(wake: &OwnedHandle, timeout: u32) -> bool {
    let handles = [wake.as_raw_handle()];
    let mut message = MSG::default();
    // SAFETY: the live event handle and the initialised MSG stay valid for
    // these synchronous calls; only this thread removes its own messages.
    unsafe {
        while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            if message.message == WM_QUIT {
                return false;
            }
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        MsgWaitForMultipleObjectsEx(
            1,
            handles.as_ptr(),
            timeout,
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE,
        ) != WAIT_FAILED
    }
}

#[cfg(test)]
impl ShellMenuHost {
    fn with_prepared_ttl(prepared_ttl: Duration) -> Self {
        let mut host = Self::default();
        host.prepared_ttl = prepared_ttl;
        host
    }

    fn alive(&self) -> bool {
        self.worker
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|worker| !worker.thread.is_finished())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use context_menu::MenuSession;
    use std::sync::MutexGuard;

    /// A test's folder, and its turn to build menus. Kept until its host is gone.
    struct Root {
        dir: tempfile::TempDir,
        _alone: MutexGuard<'static, ()>,
    }

    fn fixture() -> (Root, String) {
        let root = Root {
            _alone: context_menu::one_menu_at_a_time(),
            dir: tempfile::tempdir().unwrap(),
        };
        let path = root.dir.path().join("한글 warm fixture.txt");
        std::fs::write(&path, b"owned fixture").unwrap();
        let path = path.to_str().unwrap().to_owned();
        (root, path)
    }

    #[test]
    fn host_reuses_one_thread() {
        let host = ShellMenuHost::new();
        let first = host.run(|| Ok(thread::current().id())).unwrap();
        let second = host.run(|| Ok(thread::current().id())).unwrap();
        assert_eq!(first, second);
        assert_ne!(first, thread::current().id());
    }

    #[test]
    fn warm_builds_and_discards_a_menu() {
        let (_root, path) = fixture();
        let host = ShellMenuHost::new();
        host.warm(path.clone()).unwrap();
        assert!(host.alive());
        assert_eq!(std::fs::read(path).unwrap(), b"owned fixture");
    }

    #[test]
    fn host_recovers_after_a_panicking_job() {
        let (_root, path) = fixture();
        let host = ShellMenuHost::new();
        let before = host.run(|| Ok(thread::current().id())).unwrap();
        let failed = host.run::<()>(|| panic!("injected shell menu job panic"));
        assert_eq!(failed.unwrap_err().code, FaultCode::WorkerUnavailable);
        host.warm(path).unwrap();
        // The same thread served on: the panic did not end it.
        assert_eq!(host.run(|| Ok(thread::current().id())).unwrap(), before);
    }

    #[test]
    fn warm_is_busy_while_a_menu_shows() {
        let (_root, path) = fixture();
        let host = ShellMenuHost::new();
        let showing = Showing::new(&host.showing);
        assert_eq!(host.warm(path.clone()).unwrap_err().code, FaultCode::Busy);
        drop(showing);
        host.warm(path).unwrap();
    }

    const KEY: u64 = 7;
    const OTHER_KEY: u64 = 8;

    /// A second owned file next to the fixture.
    fn sibling(root: &Root) -> String {
        let path = root.dir.path().join("second fixture.txt");
        std::fs::write(&path, b"owned fixture").unwrap();
        path.to_str().unwrap().to_owned()
    }

    /// Menus built on the host thread so far.
    fn builds(host: &ShellMenuHost) -> usize {
        host.run(|| Ok(context_menu::builds())).unwrap()
    }

    /// Whether the host thread holds a prepared menu, fresh or not.
    fn holds_prepared(host: &ShellMenuHost) -> bool {
        host.run(|| Ok(PREPARED.with(|slot| slot.borrow().is_some())))
            .unwrap()
    }

    /// What a show of `paths` under `key` does before it would build: true
    /// when it takes a prepared menu.
    fn take(host: &ShellMenuHost, key: u64, paths: &[String]) -> bool {
        let paths = paths.to_vec();
        host.run(move || Ok(take_prepared(Some(key), &paths).is_some()))
            .unwrap()
    }

    #[test]
    fn prepared_menu_is_used_once() {
        let (_root, path) = fixture();
        let paths = vec![path];
        let host = ShellMenuHost::new();
        host.prepare(KEY, paths.clone()).unwrap();
        assert_eq!(builds(&host), 1);
        // A show with the same key and paths takes it instead of building.
        assert!(take(&host, KEY, &paths));
        assert_eq!(builds(&host), 1);
        // Once only: the next show finds none.
        assert!(!take(&host, KEY, &paths));
        // The keyed show takes it first; an invalid parent then fails before
        // anything is displayed or built.
        host.prepare(KEY, paths.clone()).unwrap();
        let session = Arc::new(MenuSession::default());
        let shown = host.show_keyed(session.begin().unwrap(), 0, KEY, paths, |_| {});
        assert_eq!(shown.unwrap_err().code, FaultCode::InvalidState);
        assert!(!holds_prepared(&host));
        assert_eq!(builds(&host), 2);
    }

    #[test]
    fn prepared_menu_expires_after_ten_seconds() {
        assert_eq!(PREPARED_TTL, Duration::from_secs(10));
        assert_eq!(ShellMenuHost::new().prepared_ttl, PREPARED_TTL);
        let (_root, path) = fixture();
        let paths = vec![path];
        // The same rule with a short lifetime, so the test does not wait ten seconds.
        let host = ShellMenuHost::with_prepared_ttl(Duration::from_millis(300));
        host.prepare(KEY, paths.clone()).unwrap();
        assert!(holds_prepared(&host));
        thread::sleep(Duration::from_millis(600));
        let asked = Instant::now();
        // The host thread let it go by itself, before anything asked.
        let released = host.run(|| Ok(EXPIRED_AT.get())).unwrap();
        assert!(released.is_some_and(|released| released < asked));
        assert!(!holds_prepared(&host));
        assert!(!take(&host, KEY, &paths));
        // A fresh one is used.
        host.prepare(KEY, paths.clone()).unwrap();
        assert!(take(&host, KEY, &paths));
    }

    #[test]
    fn a_different_selection_discards_the_prepared_menu() {
        let (root, first) = fixture();
        let second = sibling(&root);
        let host = ShellMenuHost::new();
        // Another key: dropped, not kept for a later match.
        host.prepare(KEY, vec![first.clone()]).unwrap();
        assert!(!take(&host, OTHER_KEY, std::slice::from_ref(&first)));
        assert!(!holds_prepared(&host));
        // The same key with other paths: the listing changed under it.
        host.prepare(KEY, vec![first.clone()]).unwrap();
        assert!(!take(&host, KEY, std::slice::from_ref(&second)));
        assert!(!holds_prepared(&host));
        // A newer prepare replaces an older one.
        host.prepare(KEY, vec![first.clone()]).unwrap();
        host.prepare(OTHER_KEY, vec![second.clone()]).unwrap();
        assert!(!take(&host, KEY, std::slice::from_ref(&first)));
        // A show without a key drops it too.
        host.prepare(KEY, vec![first.clone()]).unwrap();
        let session = Arc::new(MenuSession::default());
        let shown = host.show(session.begin().unwrap(), 0, vec![first], |_| {});
        assert_eq!(shown.unwrap_err().code, FaultCode::InvalidState);
        assert!(!holds_prepared(&host));
        assert_eq!(builds(&host), 5);
    }

    #[test]
    fn a_background_show_drops_the_prepared_menu() {
        let (root, path) = fixture();
        let host = ShellMenuHost::new();
        host.prepare(KEY, vec![path]).unwrap();
        let session = Arc::new(MenuSession::default());
        let folder = root.dir.path().to_str().unwrap().to_owned();
        let shown = host.show_background(session.begin().unwrap(), 0, folder, |_| {});
        assert_eq!(shown.unwrap_err().code, FaultCode::InvalidState);
        assert!(!holds_prepared(&host));
        assert_eq!(builds(&host), 1);
    }

    #[test]
    fn prepare_yields_to_a_requested_show_and_keeps_the_prepared_menu() {
        let (_root, path) = fixture();
        let host = ShellMenuHost::new();
        host.prepare(KEY, vec![path.clone()]).unwrap();
        let showing = Showing::new(&host.showing);
        let busy = host.prepare(OTHER_KEY, vec![path.clone()]);
        assert_eq!(busy.unwrap_err().code, FaultCode::Busy);
        drop(showing);
        // A prepare that was already queued when the show was asked for
        // builds nothing when its turn comes.
        let queued = vec![path.clone()];
        let busy =
            host.run(move || prepare_here(&AtomicUsize::new(1), OTHER_KEY, queued, PREPARED_TTL));
        assert_eq!(busy.unwrap_err().code, FaultCode::Busy);
        assert_eq!(builds(&host), 1);
        assert!(take(&host, KEY, &[path]));
    }

    #[test]
    fn a_second_prepare_for_the_same_selection_keeps_the_fresh_menu() {
        let (root, first) = fixture();
        let second = sibling(&root);
        let host = ShellMenuHost::new();
        host.prepare(KEY, vec![first.clone()]).unwrap();
        // The same key and paths while it is fresh: kept, no extension runs again.
        host.prepare(KEY, vec![first.clone()]).unwrap();
        assert_eq!(builds(&host), 1);
        assert!(take(&host, KEY, std::slice::from_ref(&first)));
        // Another key builds again.
        host.prepare(KEY, vec![first.clone()]).unwrap();
        host.prepare(OTHER_KEY, vec![first.clone()]).unwrap();
        assert_eq!(builds(&host), 3);
        assert!(take(&host, OTHER_KEY, std::slice::from_ref(&first)));
        // So does the same key with other paths.
        host.prepare(KEY, vec![first]).unwrap();
        host.prepare(KEY, vec![second.clone()]).unwrap();
        assert_eq!(builds(&host), 5);
        assert!(take(&host, KEY, &[second]));
    }

    /// A class no program registered.
    const NO_CLASS: &str = "{AAAAAAAA-0000-0000-0000-000000000009}";

    #[test]
    fn an_extension_is_read_after_earlier_jobs_and_not_beside_a_menu() {
        let (_root, path) = fixture();
        let paths = vec![path];
        let host = ShellMenuHost::new();
        host.prepare(KEY, paths.clone()).unwrap();
        let read = |reading: Box<dyn FnOnce() + Send>| {
            let target = ExtensionTarget::Items {
                paths: paths.clone(),
            };
            host.read_extension(target, NO_CLASS.into(), reading)
        };
        let showing = Showing::new(&host.showing);
        let busy = read(Box::new(|| panic!("nothing may be loaded")));
        assert_eq!(busy.unwrap_err().code, FaultCode::Busy);
        assert!(holds_prepared(&host));
        drop(showing);

        let (told, reading) = mpsc::channel();
        let failed = read(Box::new(move || {
            told.send((
                thread::current().id(),
                PREPARED.with(|slot| slot.borrow().is_some()),
            ))
            .unwrap();
        }));
        assert_eq!(failed.unwrap_err().code, FaultCode::IoError);
        let thread = host.run(|| Ok(thread::current().id())).unwrap();
        // On the host thread, with the kept menu let go.
        assert_eq!(reading.try_recv(), Ok((thread, false)));
    }

    #[test]
    fn finding_the_items_is_not_charged_to_an_extension() {
        let (_root, path) = fixture();
        let host = ShellMenuHost::new();
        // Windows answers for a missing path only after it looked for it, which
        // can take long on a network drive.
        let missing = || ExtensionTarget::Items {
            paths: vec![format!("{path}.missing")],
        };
        let failed = host.read_extension(missing(), NO_CLASS.into(), || {
            panic!("no extension may be named before the items are found")
        });
        assert_ne!(failed.unwrap_err().code, FaultCode::WorkerUnavailable);
        let session = Arc::new(MenuSession::default());
        let item = ChosenItem {
            target: missing(),
            class: NO_CLASS.into(),
            command: 1,
            label: "Zip".into(),
        };
        let failed = host.run_extension(
            session.begin().unwrap(),
            0,
            item,
            || panic!("no extension may be named before the items are found"),
            |_| {},
        );
        assert_ne!(failed.unwrap_err().code, FaultCode::WorkerUnavailable);
    }

    #[test]
    fn a_cancelled_item_is_not_run() {
        let (_root, path) = fixture();
        let host = ShellMenuHost::new();
        let session = Arc::new(MenuSession::default());
        let run = |cancelled: bool| {
            let lease = session.begin().unwrap();
            if cancelled {
                session.cancel();
            }
            let item = ChosenItem {
                target: ExtensionTarget::Items {
                    paths: vec![path.clone()],
                },
                class: NO_CLASS.into(),
                command: 1,
                label: "Zip".into(),
            };
            host.run_extension(lease, 0, item, || {}, |_| {})
        };
        assert_eq!(run(true), Ok(false));
        assert_eq!(run(false).unwrap_err().code, FaultCode::InvalidState);
    }

    #[test]
    fn warm_leaves_a_prepared_menu_in_place() {
        let (_root, path) = fixture();
        let host = ShellMenuHost::new();
        host.prepare(KEY, vec![path.clone()]).unwrap();
        // Its Shell extensions are loaded already: nothing to build.
        host.warm(path.clone()).unwrap();
        assert_eq!(builds(&host), 1);
        assert!(take(&host, KEY, std::slice::from_ref(&path)));
        host.warm(path).unwrap();
        assert_eq!(builds(&host), 2);
    }
}
