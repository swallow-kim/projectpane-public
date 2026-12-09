//! Records the names a directory change notification reports, on one thread
//! that keeps an overlapped `ReadDirectoryChangesW` pending on the folder.

use super::changes::{PendingChanges, parse_notifications};
use std::{
    fs::OpenOptions,
    io,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    },
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_NOTIFY_ENUM_DIR, ERROR_OPERATION_ABORTED,
        HANDLE, WAIT_OBJECT_0,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
        FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_DIR_NAME,
        FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        GetFileInformationByHandle, ReadDirectoryChangesW,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Threading::{
            CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
        },
    },
};

/// 64 KiB, DWORD-aligned as `ReadDirectoryChangesW` requires.
const BUFFER_WORDS: usize = 16 * 1024;
const BUFFER_BYTES: usize = BUFFER_WORDS * size_of::<u32>();
const NOTIFY_FILTER: u32 = FILE_NOTIFY_CHANGE_FILE_NAME
    | FILE_NOTIFY_CHANGE_DIR_NAME
    | FILE_NOTIFY_CHANGE_ATTRIBUTES
    | FILE_NOTIFY_CHANGE_SIZE
    | FILE_NOTIFY_CHANGE_LAST_WRITE;
const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

/// What the thread and its owner both reach. The lock is taken only to parse
/// or to take, never across a wait or a system call.
#[derive(Default)]
pub(super) struct Shared {
    pub(super) pending: Mutex<PendingChanges>,
    pub(super) failed: AtomicBool,
    /// Makes the thread panic right after it re-arms a read.
    #[cfg(test)]
    pub(super) panic_after_rearm: AtomicBool,
}

impl Shared {
    pub(super) fn take(&self) -> PendingChanges {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *pending)
    }
}

/// Dropping it signals the thread, cancels the pending read, waits for that
/// read to complete and joins the thread: do not hold a lock while dropping.
pub(super) struct ChangeTracker {
    directory: Arc<OwnedHandle>,
    stop: Arc<OwnedHandle>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl ChangeTracker {
    /// Opens the folder and returns once the first read is pending, so every
    /// change made after this returns is recorded.
    pub(super) fn start(root: &Path) -> io::Result<Self> {
        let directory: OwnedHandle = OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY)
            .share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED)
            .open(root)?
            .into();
        let directory = Arc::new(directory);
        let stop = Arc::new(new_event()?);
        let shared = Arc::new(Shared::default());
        let (ready_send, ready_receive) = mpsc::sync_channel(1);
        let thread = {
            let directory = Arc::clone(&directory);
            let stop = Arc::clone(&stop);
            let shared = Arc::clone(&shared);
            thread::Builder::new()
                .name("projectpane-change-tracker".into())
                .spawn(move || Watch::run(&directory, &stop, &shared, &ready_send))?
        };
        // From here `Drop` stops and joins the thread on every early return.
        let tracker = Self {
            directory,
            stop,
            shared,
            thread: Some(thread),
        };
        match ready_receive.recv() {
            Ok(Ok(())) => Ok(tracker),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(io::Error::other("change tracker ended before reading")),
        }
    }

    /// Every recorded name, overflow and limit at once; the set starts empty.
    pub(super) fn take(&self) -> PendingChanges {
        self.shared.take()
    }

    /// The thread ended other than by `Drop` (a read error or a panic);
    /// later changes are not recorded.
    pub(super) fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Acquire)
    }

    /// The held handle and `root` opened now name the same folder. A path
    /// that cannot be opened does not match.
    pub(super) fn root_matches(&self, root: &Path) -> bool {
        let Ok(current) = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(root)
        else {
            return false;
        };
        match (
            file_id(self.directory.as_raw_handle()),
            file_id(current.as_raw_handle()),
        ) {
            // The 64-bit file index is the identity. It is not guaranteed
            // unique on ReFS; that is accepted because a mismatch only forces
            // a full read, and a false match needs the same index on the
            // same volume.
            (Some(held), Some(now)) => held == now,
            _ => false,
        }
    }
}

impl Drop for ChangeTracker {
    fn drop(&mut self) {
        // SAFETY: handle category 7: `stop` is a live event shared with the
        // thread; it closes only after both release their `Arc`.
        unsafe {
            SetEvent(self.stop.as_raw_handle() as HANDLE);
        }
        // SAFETY: FFI category 8: the directory handle lives until this
        // tracker is dropped. A null OVERLAPPED cancels whatever read the
        // thread has pending; the thread still waits for that read to
        // complete before it frees the buffer or the OVERLAPPED.
        unsafe {
            CancelIoEx(self.directory.as_raw_handle() as HANDLE, std::ptr::null());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        // The handles close exactly once, as the last `Arc`s drop after the join.
    }
}

fn new_event() -> io::Result<OwnedHandle> {
    // SAFETY: FFI category 8: null optional attributes and name create an
    // unnamed manual-reset event, initially unsignaled, owned by the caller.
    let raw = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: handle category 7: CreateEventW returned a new non-null handle;
    // ownership transfers here exactly once.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

/// Volume serial number and file index of an open handle.
fn file_id(handle: RawHandle) -> Option<(u32, u64)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: FFI category 8: borrowed live handle; exclusive initialized
    // output that the call does not retain.
    if unsafe { GetFileInformationByHandle(handle as HANDLE, &mut info) } == 0 {
        return None;
    }
    Some((
        info.dwVolumeSerialNumber,
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

/// Marks the tracker failed when the thread ends any way but a clean stop,
/// unwinding from a panic included.
struct FailUnlessClean<'a> {
    shared: &'a Shared,
    clean: bool,
}

impl Drop for FailUnlessClean<'_> {
    fn drop(&mut self) {
        if !self.clean {
            self.shared.failed.store(true, Ordering::Release);
        }
    }
}

/// The thread's own read state. The OVERLAPPED and the buffer are boxed so
/// their addresses never move while a read is pending. `pending` is set once
/// a read is issued and cleared only when its completion has been observed;
/// `Drop` waits out a read still pending, so unwinding never frees the
/// buffer or the OVERLAPPED under the kernel.
struct Watch<'a> {
    directory: &'a OwnedHandle,
    stop: &'a OwnedHandle,
    completed: OwnedHandle,
    overlapped: Box<OVERLAPPED>,
    buffer: Box<[u32]>,
    pending: bool,
}

impl Drop for Watch<'_> {
    fn drop(&mut self) {
        if self.pending {
            self.finish();
        }
    }
}

impl Watch<'_> {
    fn run(
        directory: &OwnedHandle,
        stop: &OwnedHandle,
        shared: &Shared,
        ready: &mpsc::SyncSender<io::Result<()>>,
    ) {
        // Declared before `watch`, so on unwinding the read is finished
        // first and the failure is recorded after.
        let mut exit = FailUnlessClean {
            shared,
            clean: false,
        };
        let completed = match new_event() {
            Ok(event) => event,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        let mut watch = Watch {
            directory,
            stop,
            overlapped: Box::new(OVERLAPPED {
                hEvent: completed.as_raw_handle() as HANDLE,
                ..OVERLAPPED::default()
            }),
            completed,
            buffer: vec![0; BUFFER_WORDS].into_boxed_slice(),
            pending: false,
        };
        if let Err(error) = watch.issue() {
            let _ = ready.send(Err(error));
            return;
        }
        let _ = ready.send(Ok(()));
        exit.clean = watch.serve(shared);
    }

    fn directory(&self) -> HANDLE {
        self.directory.as_raw_handle() as HANDLE
    }

    /// Starts the next read. On success it stays pending until `serve`
    /// observes its completion or `finish` waits it out.
    fn issue(&mut self) -> io::Result<()> {
        // SAFETY: FFI category 8: the directory handle outlives the thread;
        // the boxed buffer (DWORD-aligned, BUFFER_BYTES long) and OVERLAPPED
        // stay at fixed addresses and are not read, reused or freed until
        // `pending` is cleared on an observed completion (`serve`, `finish`);
        // `Watch::drop` waits out a read still pending, unwinding included.
        // Non-recursive, no completion routine.
        let issued = unsafe {
            ReadDirectoryChangesW(
                self.directory(),
                self.buffer.as_mut_ptr().cast(),
                BUFFER_BYTES as u32,
                0,
                NOTIFY_FILTER,
                std::ptr::null_mut(),
                &mut *self.overlapped,
                None,
            )
        };
        if issued == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
        }
        self.pending = true;
        Ok(())
    }

    /// Bytes of the finished read, or its error. `wait` blocks until done.
    fn result(&self, wait: bool) -> io::Result<usize> {
        let mut bytes = 0u32;
        // SAFETY: FFI category 8: the OVERLAPPED belongs to the read issued
        // on this handle; the output is an exclusive initialized u32.
        let done = unsafe {
            GetOverlappedResult(
                self.directory(),
                &*self.overlapped,
                &mut bytes,
                i32::from(wait),
            )
        };
        if done == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(bytes as usize)
        }
    }

    /// Cancels the pending read and blocks until it has completed, so the
    /// buffer and OVERLAPPED may be freed.
    fn finish(&mut self) {
        // SAFETY: FFI category 8: cancels only this thread's read on a live
        // handle; a failure means the read had already completed.
        unsafe {
            CancelIoEx(self.directory(), &*self.overlapped);
        }
        // A blocking wait returns only once the read is no longer pending.
        let _ = self.result(true);
        self.pending = false;
    }

    fn stopping(&self) -> bool {
        // SAFETY: handle category 7: a live event borrowed for a zero-timeout
        // wait that never blocks.
        unsafe { WaitForSingleObject(self.stop.as_raw_handle() as HANDLE, 0) == WAIT_OBJECT_0 }
    }

    /// Records changes until stopped. True for a clean stop by `Drop`.
    fn serve(&mut self, shared: &Shared) -> bool {
        // Stop comes first so it wins when both are signaled.
        let handles = [
            self.stop.as_raw_handle() as HANDLE,
            self.completed.as_raw_handle() as HANDLE,
        ];
        let mut received: Vec<u8> = Vec::with_capacity(BUFFER_BYTES);
        loop {
            // SAFETY: FFI category 8: two live event handles in an array that
            // outlives this call; no lock is held while waiting.
            let woke = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
            if woke != WAIT_OBJECT_0 + 1 {
                // Stop, or a failed wait: end with no read pending.
                self.finish();
                return woke == WAIT_OBJECT_0;
            }
            let outcome = self.result(false);
            if matches!(&outcome, Err(error) if error.raw_os_error() == Some(ERROR_IO_INCOMPLETE as i32))
            {
                // Signaled but not complete: the read stays pending and
                // `Watch::drop` waits it out.
                return false;
            }
            self.pending = false;
            let overflow = match outcome {
                Ok(0) => true,
                Ok(bytes) => {
                    received.clear();
                    received.extend(
                        self.buffer
                            .iter()
                            .flat_map(|word| word.to_ne_bytes())
                            .take(bytes.min(BUFFER_BYTES)),
                    );
                    false
                }
                Err(error) if error.raw_os_error() == Some(ERROR_NOTIFY_ENUM_DIR as i32) => true,
                Err(error) => {
                    // A cancel from `Drop` ends the thread cleanly.
                    let cancelled = error.raw_os_error() == Some(ERROR_OPERATION_ABORTED as i32);
                    return cancelled && self.stopping();
                }
            };
            // Re-arm before parsing so the system fills the buffer meanwhile.
            let rearmed = self.issue();
            #[cfg(test)]
            if shared.panic_after_rearm.load(Ordering::Acquire) {
                panic!("change tracker test panic");
            }
            {
                let mut pending = shared
                    .pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if overflow {
                    pending.mark_overflow();
                } else {
                    parse_notifications(&received, &mut pending);
                }
            }
            if rearmed.is_err() {
                return false;
            }
        }
    }
}

impl super::changes::ChangeSource for ChangeTracker {
    fn take(&self) -> PendingChanges {
        ChangeTracker::take(self)
    }

    fn failed(&self) -> bool {
        ChangeTracker::failed(self)
    }

    fn root_matches(&self, root: &Path) -> bool {
        ChangeTracker::root_matches(self, root)
    }
}

#[cfg(test)]
#[path = "tracker_tests.rs"]
mod tests;
