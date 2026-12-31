use super::*;
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::{
        JobObjects::{
            JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
            QueryInformationJobObject,
        },
        Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
            WaitForSingleObject,
        },
    },
};

#[test]
fn job_handle_cannot_be_inherited() {
    // Given: the exact job constructor used before spawning a worker.
    let job = WorkerJob::new().unwrap();
    let mut flags = 0;
    // When: query the live handle's inheritance flags.
    // SAFETY: job owns the handle and flags is a valid writable DWORD.
    let result = unsafe { GetHandleInformation(job.0.as_raw_handle(), &mut flags) };
    // Then: spawning cannot pass this handle to the child.
    assert_ne!(result, 0);
    assert_eq!(flags & HANDLE_FLAG_INHERIT, 0);
}

#[tokio::test]
async fn rejected_assignment_terminates_and_reaps_child() {
    // Given: a job with zero process capacity, which Windows must reject.
    let job = WorkerJob::new().unwrap();
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
    // SAFETY: live job; initialized SDK structure with matching class and size.
    let result = unsafe {
        SetInformationJobObject(
            job.0.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            ptr::from_ref(&limits).cast(),
            u32::try_from(size_of_val(&limits)).unwrap(),
        )
    };
    assert_ne!(result, 0);
    let mut child = Command::new("cmd.exe")
        .args(["/D", "/C", "set /P fixture="])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x00000008)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    // When: the same assignment/cleanup operation used by Broker is rejected.
    let error = job.assign(&mut child).await.unwrap_err();
    // Then: preserve the OS error and finish reaping before returning.
    assert!(error.raw_os_error().is_some());
    assert_eq!(child.id(), None);
    assert!(child.try_wait().unwrap().is_some());
}

/// Waits for a line that never comes.
fn waiting_command() -> Command {
    let mut command = Command::new("cmd.exe");
    command
        .args(["/D", "/C", "set /P fixture="])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

#[tokio::test]
async fn a_spawned_child_belongs_to_its_job_only() {
    let (job, other) = (WorkerJob::new().unwrap(), WorkerJob::new().unwrap());
    let child = job.spawn(&mut waiting_command()).unwrap();
    let id = child.id().unwrap();
    assert!(job.contains(id));
    assert!(!other.contains(id));
    assert!(!job.contains(std::process::id()));
    assert_eq!(parent_of(id), Some(std::process::id()));
}

#[tokio::test]
async fn a_spawned_child_runs_and_reports_its_exit_code() {
    let job = WorkerJob::new().unwrap();
    let mut command = Command::new("cmd.exe");
    command.args(["/D", "/C", "exit 7"]).stdin(Stdio::null());
    let mut child = job.spawn(&mut command).unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(20), child.wait()).await;
    assert_eq!(ended.unwrap().unwrap().code(), Some(7));
}

#[tokio::test]
async fn ending_a_job_ends_its_processes_while_it_is_still_open() {
    let job = WorkerJob::new().unwrap();
    let child = job.spawn(&mut waiting_command()).unwrap();
    let process = Process::open(child.id().unwrap());
    assert!(process.alive_after(Duration::ZERO));
    job.end();
    assert!(!process.alive_after(Duration::from_secs(20)));
}

#[test]
fn an_unknown_process_has_no_parent() {
    // Process ids are multiples of four.
    assert_eq!(parent_of(u32::MAX), None);
}

fn limit_flags(job: &WorkerJob) -> JOB_OBJECT_LIMIT {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    let mut returned = 0;
    // SAFETY: live job with QUERY rights; the writable structure, its size and
    // the information class match for this call.
    let result = unsafe {
        QueryInformationJobObject(
            job.0.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            ptr::from_mut(&mut limits).cast(),
            u32::try_from(size_of_val(&limits)).unwrap(),
            &mut returned,
        )
    };
    assert_ne!(result, 0);
    limits.BasicLimitInformation.LimitFlags
}

#[test]
fn only_the_breakaway_job_lets_started_processes_leave() {
    assert_eq!(
        limit_flags(&WorkerJob::new().unwrap()),
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    );
    assert_eq!(
        limit_flags(&WorkerJob::new_with_silent_breakaway().unwrap()),
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK
    );
}

/// A process opened by pid; it is terminated and closed on drop, so a failed
/// test leaves nothing running.
struct Process(HANDLE);

impl Process {
    fn open(pid: u32) -> Self {
        // SAFETY: a query by pid; the returned handle is owned by this guard.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid) };
        assert!(!handle.is_null(), "process {pid} not found");
        Self(handle)
    }

    /// Whether the process is still running after up to `wait`.
    fn alive_after(&self, wait: Duration) -> bool {
        let millis = u32::try_from(wait.as_millis()).unwrap();
        // SAFETY: the handle is live and has SYNCHRONIZE rights.
        match unsafe { WaitForSingleObject(self.0, millis) } {
            WAIT_TIMEOUT => true,
            WAIT_OBJECT_0 => false,
            other => panic!("wait returned {other}"),
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: the handle is live with TERMINATE rights and closed once.
        unsafe {
            TerminateProcess(self.0, 1);
            CloseHandle(self.0);
        }
    }
}

/// A hidden parent assigned to `job` that, only once assigned, starts a hidden
/// child and prints its pid. Returns the parent and the opened child.
async fn parent_with_child(job: &WorkerJob) -> (tokio::process::Child, Process) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = "$null = [Console]::In.ReadLine();         $child = Start-Process -FilePath ping.exe -ArgumentList '-n','60','127.0.0.1'         -WindowStyle Hidden -PassThru;         [Console]::Out.WriteLine($child.Id); [Console]::Out.Flush();         Start-Sleep -Seconds 60";
    let mut parent = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    job.assign(&mut parent).await.unwrap();
    let mut input = parent.stdin.take().unwrap();
    input
        .write_all(
            b"go
",
        )
        .await
        .unwrap();
    input.flush().await.unwrap();
    let mut line = String::new();
    let mut output = BufReader::new(parent.stdout.take().unwrap());
    tokio::time::timeout(Duration::from_secs(30), output.read_line(&mut line))
        .await
        .expect("child pid within 30s")
        .unwrap();
    let child = Process::open(line.trim().parse().expect("a child pid"));
    (parent, child)
}

/// Closes `job` and returns whether the child its parent started survived.
async fn child_survives_job_close(job: WorkerJob) -> bool {
    let (mut parent, child) = parent_with_child(&job).await;
    drop(job);
    // The parent is in the job either way and ends with it.
    let ended = tokio::time::timeout(Duration::from_secs(5), parent.wait()).await;
    assert!(ended.is_ok(), "parent still running after the job closed");
    child.alive_after(Duration::from_secs(2))
}

#[tokio::test]
async fn closing_the_strict_job_ends_processes_its_member_started() {
    assert!(!child_survives_job_close(WorkerJob::new().unwrap()).await);
}

#[tokio::test]
async fn closing_the_breakaway_job_leaves_processes_its_member_started() {
    let job = WorkerJob::new_with_silent_breakaway().unwrap();
    assert!(child_survives_job_close(job).await);
}
