use std::{
    io,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
};
use tokio::process::{Child, Command};
use windows_sys::{
    Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation},
    Win32::{
        Foundation::{ERROR_SUCCESS, HANDLE, STATUS_SUCCESS},
        System::{
            Diagnostics::ProcessSnapshotting::{
                PSS_CAPTURE_THREADS, PSS_THREAD_ENTRY, PSS_WALK_THREADS, PssCaptureSnapshot,
                PssFreeSnapshot, PssWalkMarkerCreate, PssWalkMarkerFree, PssWalkSnapshot,
            },
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject, TerminateJobObject,
            },
            Threading::{
                CREATE_NO_WINDOW, CREATE_SUSPENDED, GetCurrentProcess, OpenProcess, OpenThread,
                PROCESS_BASIC_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, ResumeThread,
                THREAD_SUSPEND_RESUME,
            },
        },
    },
};

pub(crate) struct WorkerJob(OwnedHandle);

impl WorkerJob {
    /// Every process in the job, and every process they start, ends when the
    /// job handle closes.
    pub(crate) fn new() -> io::Result<Self> {
        Self::with_limits(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)
    }

    /// The assigned process ends when the job handle closes, but processes it
    /// starts stay out of the job and outlive it: programs the Windows menu
    /// opens must keep running after the app closes.
    pub(crate) fn new_with_silent_breakaway() -> io::Result<Self> {
        Self::with_limits(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK)
    }

    fn with_limits(flags: JOB_OBJECT_LIMIT) -> io::Result<Self> {
        // SAFETY: null attributes/name create an unnamed, non-inheritable job.
        // No other process receives a handle that could keep the job alive.
        let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateJobObjectW returned a unique valid handle; ownership is
        // transferred exactly once, and OwnedHandle closes it on every exit path.
        let job = Self(unsafe { OwnedHandle::from_raw_handle(raw) });
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = flags;
        let length = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
            .map_err(io::Error::other)?;
        // SAFETY: the live job has SET_ATTRIBUTES rights; the initialized SDK
        // structure, pointer, size and information class match for this call.
        let set = unsafe {
            SetInformationJobObject(
                job.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                ptr::from_ref(&limits).cast(),
                length,
            )
        };
        if set == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    pub(crate) async fn assign(&self, child: &mut Child) -> io::Result<()> {
        let result = self.try_assign(child);
        if result.is_err() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        result
    }

    pub(crate) fn assign_std(&self, child: &mut std::process::Child) -> io::Result<()> {
        // SAFETY: live owned process and job; child is waiting for stdin.
        if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), child.as_raw_handle()) } == 0 {
            let error = io::Error::last_os_error();
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok(())
    }

    /// Starts a child without a window. It stands still until it is in the job,
    /// so nothing it starts can be outside.
    pub(crate) fn spawn(&self, command: &mut Command) -> io::Result<Child> {
        command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
        let mut child = command.spawn()?;
        let started = self.try_assign(&child).and_then(|()| resume(&child));
        if let Err(error) = started {
            let _ = child.start_kill();
            return Err(error);
        }
        Ok(child)
    }

    pub(crate) fn contains(&self, process: u32) -> bool {
        let Some(process) = open_process(process) else {
            return false;
        };
        let (process, job) = (process.as_raw_handle(), self.0.as_raw_handle());
        let mut inside = 0;
        // SAFETY: two live handles and a writable BOOL.
        unsafe { IsProcessInJob(process, job, &mut inside) != 0 && inside != 0 }
    }

    /// Ends every process in the job now.
    pub(crate) fn end(&self) {
        // SAFETY: the live job was created here, so with TERMINATE rights.
        unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
    }

    fn try_assign(&self, child: &Child) -> io::Result<()> {
        let process = handle_of(child)?;
        // SAFETY: both handles remain owned and live across the call. Tokio's
        // spawned process handle has SET_QUOTA and TERMINATE rights. No request
        // has been sent: until assignment succeeds, the worker only awaits stdin.
        if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), process) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

fn handle_of(child: &Child) -> io::Result<HANDLE> {
    child
        .raw_handle()
        .ok_or_else(|| io::Error::other("worker already reaped"))
}

/// Lets a process go on that was started suspended and so has one thread. The
/// list of all threads on the PC would tell which one as well, but some
/// security programs make that take 100 ms.
fn resume(child: &Child) -> io::Result<()> {
    let process = handle_of(child)?;
    // SAFETY: a live process that is only read. The snapshot, the marker and
    // the thread's handle are checked and closed once, and the entry has the
    // size that goes with it.
    unsafe {
        let mut snapshot = ptr::null_mut();
        check(PssCaptureSnapshot(
            process,
            PSS_CAPTURE_THREADS,
            0,
            &mut snapshot,
        ))?;
        let mut thread = PSS_THREAD_ENTRY::default();
        let mut marker = ptr::null_mut();
        let mut found = PssWalkMarkerCreate(ptr::null(), &mut marker);
        if found == ERROR_SUCCESS {
            found = PssWalkSnapshot(
                snapshot,
                PSS_WALK_THREADS,
                marker,
                (&raw mut thread).cast(),
                size_of_val(&thread) as u32,
            );
            PssWalkMarkerFree(marker);
        }
        PssFreeSnapshot(GetCurrentProcess(), snapshot);
        check(found)?;
        let raw = OpenThread(THREAD_SUSPEND_RESUME, 0, thread.ThreadId);
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let thread = OwnedHandle::from_raw_handle(raw);
        if ResumeThread(thread.as_raw_handle()) == u32::MAX {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn check(code: u32) -> io::Result<()> {
    match code {
        ERROR_SUCCESS => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// The process that started `process`. It may be gone already.
pub(crate) fn parent_of(process: u32) -> Option<u32> {
    let process = open_process(process)?;
    let mut facts = PROCESS_BASIC_INFORMATION::default();
    // SAFETY: a live handle with the right to ask, and a structure of the size
    // that goes with it.
    let status = unsafe {
        NtQueryInformationProcess(
            process.as_raw_handle(),
            ProcessBasicInformation,
            (&raw mut facts).cast(),
            size_of_val(&facts) as u32,
            ptr::null_mut(),
        )
    };
    (status == STATUS_SUCCESS).then_some(facts.InheritedFromUniqueProcessId as u32)
}

/// Only to ask about it.
fn open_process(process: u32) -> Option<OwnedHandle> {
    // SAFETY: the returned handle is checked and owned once.
    unsafe {
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
        (!raw.is_null()).then(|| OwnedHandle::from_raw_handle(raw))
    }
}

#[cfg(test)]
#[path = "worker_job_tests.rs"]
mod tests;
