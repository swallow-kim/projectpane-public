//! One long-lived thread hosts every Shell context menu. OLE is initialised
//! there once, Shell extensions stay loaded between menus, and COM interfaces
//! and HWND/HMENU never leave it.
use super::{
    OleApartment,
    context_menu::{self, MenuLease, MenuPhase},
};
use crate::domain::{Fault, FaultCode};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread::{self, JoinHandle},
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

/// Runs Shell menu work on one thread, created on the first request.
#[derive(Default)]
pub struct ShellMenuHost {
    worker: Mutex<Option<Worker>>,
    /// Menus requested and not yet finished; `warm` yields to them.
    showing: AtomicUsize,
}

impl ShellMenuHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// `context_menu::show` on the host thread, after any job already queued
    /// there (such as a running `warm`). A `warm` asked for meanwhile is `Busy`.
    pub fn show(
        &self,
        lease: MenuLease,
        parent: usize,
        paths: Vec<String>,
        phase: impl Fn(MenuPhase) + Send + 'static,
    ) -> Result<bool, Fault> {
        let _showing = Showing::new(&self.showing);
        self.run(move || context_menu::show(lease, parent, paths, phase))
    }

    /// Builds the Shell menu for `path` on the host thread and discards it.
    /// `Busy` while a menu is requested or showing.
    pub fn warm(&self, path: String) -> Result<(), Fault> {
        if self.showing.load(Ordering::Acquire) > 0 {
            return Err(Fault::new(FaultCode::Busy));
        }
        self.run(move || context_menu::warm(path))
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

fn serve(queue: Receiver<Job>, wake: &OwnedHandle) {
    // Dropping the queue on failure fails the waiting request; the next starts a new thread.
    let Ok(_ole) = OleApartment::new() else {
        return;
    };
    loop {
        match queue.try_recv() {
            // A job that panics drops its reply, so its caller gets a fault;
            // this thread keeps serving.
            Ok(job) => {
                let _ = catch_unwind(AssertUnwindSafe(job));
            }
            Err(TryRecvError::Disconnected) => return,
            Err(TryRecvError::Empty) => {
                if !pump(wake) {
                    return;
                }
            }
        }
    }
}

/// Dispatches this thread's window messages, then blocks until a message
/// arrives or `wake` is set. False when the thread should end.
fn pump(wake: &OwnedHandle) -> bool {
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
            INFINITE,
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE,
        ) != WAIT_FAILED
    }
}

#[cfg(test)]
impl ShellMenuHost {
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

    fn fixture() -> (tempfile::TempDir, String) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("한글 warm fixture.txt");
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
}
