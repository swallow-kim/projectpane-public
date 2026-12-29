#![cfg(windows)]
//! Runs the helper executable in its `--shell-menu` host mode and talks to it
//! over pipes. Nothing here puts a window or a menu on screen.

use projectpane_core::{
    domain::{Fault, FaultCode},
    platform::explorer::{
        context_menu::MenuPhase,
        shell_protocol::{ExtensionTarget, ShellEvent, ShellRequest},
    },
};
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetForegroundWindow, WINDOW_EX_STYLE,
            WS_OVERLAPPEDWINDOW,
        },
    },
    core::w,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const READY_TIMEOUT: Duration = Duration::from_secs(10);
const DONE_TIMEOUT: Duration = Duration::from_secs(30);

/// One `--shell-menu` host child. Its stdout lines arrive on `events` from a
/// reader thread. Dropping it kills and reaps the child.
pub struct Host {
    child: Child,
    stdin: Option<ChildStdin>,
    events: Receiver<Result<ShellEvent, String>>,
}

impl Host {
    pub fn spawn() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_projectpane-read-worker"))
            .arg("--shell-menu")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let stdin = child.stdin.take();
        let (sender, events) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { return };
                let event = serde_json::from_str::<ShellEvent>(&line)
                    .map_err(|_| format!("not a shell event: {line}"));
                if sender.send(event).is_err() {
                    return;
                }
            }
        });
        Self {
            child,
            stdin,
            events,
        }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn send_line(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().expect("stdin is open");
        stdin.write_all(line.as_bytes()).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    }

    pub fn send(&mut self, request: &ShellRequest) {
        self.send_line(&serde_json::to_string(request).unwrap());
    }

    /// The next event, or `None` when none came within `timeout` or the host
    /// closed its stdout.
    pub fn next(&self, timeout: Duration) -> Option<ShellEvent> {
        match self.events.recv_timeout(timeout) {
            Ok(event) => Some(event.unwrap()),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => None,
        }
    }

    /// Reads up to `Ready` and returns its pid.
    pub fn ready(&self) -> u32 {
        match self.next(READY_TIMEOUT) {
            Some(ShellEvent::Ready { pid }) => pid,
            other => panic!("expected ready, got {other:?}"),
        }
    }

    /// The phases reported for `id` and its result, up to its `Done`. Events
    /// for other ids are skipped.
    pub fn finish(&self, id: u64, timeout: Duration) -> (Vec<MenuPhase>, Result<bool, Fault>) {
        let deadline = Instant::now() + timeout;
        let mut phases = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.next(left) {
                Some(ShellEvent::Phase { id: seen, phase }) if seen == id => phases.push(phase),
                Some(ShellEvent::Done { id: seen, result }) if seen == id => {
                    return (phases, result);
                }
                Some(_) => {}
                None => panic!("no done for request {id} within {timeout:?}"),
            }
        }
    }

    pub fn close_stdin(&mut self) {
        drop(self.stdin.take());
    }

    /// The exit status once the host ends within `timeout`.
    pub fn wait_exit(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return Some(status);
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A `.txt` fixture in a fresh temporary folder.
pub fn text_fixture() -> (tempfile::TempDir, String) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("a.txt");
    std::fs::write(&path, b"shell host fixture").unwrap();
    let path = path.to_str().unwrap().to_owned();
    (root, path)
}

/// A hidden top-level window of this process, destroyed on drop.
struct HiddenWindow(HWND);

impl HiddenWindow {
    fn new() -> Self {
        // SAFETY: the system STATIC class needs no registration; the window is
        // created without WS_VISIBLE and destroyed by `Drop` on this thread.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("shell host test parent"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                200,
                200,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        Self(hwnd)
    }
}

impl Drop for HiddenWindow {
    fn drop(&mut self) {
        // SAFETY: the window was created on this thread and is destroyed once.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

#[test]
fn host_says_ready_with_its_pid() {
    let host = Host::spawn();
    assert_eq!(host.ready(), host.pid());
}

#[test]
fn warm_on_a_temp_text_file_is_done_ok() {
    let (_root, path) = text_fixture();
    let mut host = Host::spawn();
    host.ready();
    host.send(&ShellRequest::Warm { id: 1, path });
    let (_, result) = host.finish(1, DONE_TIMEOUT);
    assert_eq!(result, Ok(false));
}

#[test]
fn prepare_rejects_129_paths_with_resource_limit() {
    let (_root, path) = text_fixture();
    let mut host = Host::spawn();
    host.ready();
    host.send(&ShellRequest::Prepare {
        id: 2,
        key: 9,
        paths: vec![path.clone(); 129],
    });
    let (_, result) = host.finish(2, DONE_TIMEOUT);
    assert_eq!(result, Err(Fault::new(FaultCode::ResourceLimit)));
    // Still serving.
    host.send(&ShellRequest::Warm { id: 3, path });
    assert_eq!(host.finish(3, DONE_TIMEOUT).1, Ok(false));
}

#[test]
fn malformed_lines_are_answered_or_skipped_and_the_host_stays() {
    let (_root, path) = text_fixture();
    let mut host = Host::spawn();
    host.ready();
    // No readable id: skipped.
    host.send_line("not json");
    host.send_line("{\"type\":\"warm\"}");
    // A readable id with a bad body: answered with invalid_request.
    host.send_line("{\"type\":\"launch\",\"id\":4}");
    // The skipped lines were not answered: the first event is for id 4.
    assert_eq!(
        host.next(DONE_TIMEOUT),
        Some(ShellEvent::Done {
            id: 4,
            result: Err(Fault::new(FaultCode::InvalidRequest)),
        })
    );
    // An empty path fails validation.
    host.send(&ShellRequest::Warm {
        id: 5,
        path: String::new(),
    });
    let (_, result) = host.finish(5, DONE_TIMEOUT);
    assert_eq!(result, Err(Fault::new(FaultCode::InvalidRequest)));
    // A line past the frame limit is dropped whole, id or not.
    let long = format!(
        "{{\"type\":\"warm\",\"id\":6,\"path\":\"{}\"}}",
        "a".repeat(300 * 1024)
    );
    host.send_line(&long);
    host.send(&ShellRequest::Warm { id: 7, path });
    assert_eq!(
        host.next(DONE_TIMEOUT),
        Some(ShellEvent::Done {
            id: 7,
            result: Ok(false),
        })
    );
}

#[test]
fn show_over_a_background_parent_is_inactive_without_tracking() {
    let (_root, path) = text_fixture();
    let parent = HiddenWindow::new();
    // SAFETY: a plain query with no arguments.
    assert_ne!(unsafe { GetForegroundWindow() }, parent.0);
    let mut host = Host::spawn();
    host.ready();
    host.send(&ShellRequest::Show {
        id: 3,
        key: None,
        parent: parent.0.0 as usize as u64,
        paths: vec![path],
    });
    let (phases, result) = host.finish(3, DONE_TIMEOUT);
    assert_eq!(phases, [MenuPhase::Inactive]);
    assert_eq!(result, Ok(false));
}

#[test]
fn eof_ends_the_host_within_2s() {
    let mut host = Host::spawn();
    host.ready();
    host.close_stdin();
    let status = host.wait_exit(Duration::from_secs(2));
    assert!(status.is_some_and(|status| status.success()), "{status:?}");
}

/// The packaged helper carries Tauri's manifest, not ours, so the host must set
/// its DPI mode itself. Holds in the featureless and the `desktop` build.
#[test]
fn host_process_is_per_monitor_dpi_aware() {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        UI::HiDpi::{
            AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            GetDpiAwarenessContextForProcess, GetProcessDpiAwareness, PROCESS_DPI_UNAWARE,
            PROCESS_PER_MONITOR_DPI_AWARE,
        },
    };

    let host = Host::spawn();
    let pid = host.ready();
    // SAFETY: a query by pid with the least access both DPI queries accept;
    // the handle is closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    assert!(!process.is_null(), "cannot open host {pid}");
    let mut awareness = PROCESS_DPI_UNAWARE;
    // SAFETY: the handle is live and `awareness` is writable for the call.
    let queried = unsafe { GetProcessDpiAwareness(process, &mut awareness) };
    // SAFETY: the handle is live; the returned context is a value, not owned.
    let context = unsafe { GetDpiAwarenessContextForProcess(process) };
    // SAFETY: closed once.
    unsafe { CloseHandle(process) };
    assert_eq!(queried, 0, "GetProcessDpiAwareness failed for host {pid}");
    assert_eq!(awareness, PROCESS_PER_MONITOR_DPI_AWARE);
    // SAFETY: compares two context values; neither is dereferenced by us.
    let v2 = unsafe {
        AreDpiAwarenessContextsEqual(context, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
    };
    assert_ne!(v2, 0, "host is per-monitor aware but not v2");
}

#[tokio::test]
async fn dropping_the_client_ends_the_host_process() {
    use projectpane_core::platform::explorer::shell_client::ShellHostClient;
    use windows::Win32::{
        Foundation::{CloseHandle, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };

    let (_root, path) = text_fixture();
    let client = ShellHostClient::new(env!("CARGO_BIN_EXE_projectpane-read-worker").into());
    assert_eq!(client.host_pid(), None);
    assert_eq!(client.warm(path).await, Ok(()));
    let pid = client.host_pid().expect("a running host");
    // SAFETY: a query by pid; the handle, if any, is closed below.
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.unwrap();
    drop(client);
    // SAFETY: the handle is live until closed right after.
    let waited = unsafe { WaitForSingleObject(process, 2000) };
    // SAFETY: closed once.
    let _ = unsafe { CloseHandle(process) };
    assert_eq!(waited, WAIT_OBJECT_0, "host {pid} still running after 2s");
}

/// Working set and private bytes of one process, in bytes.
fn process_memory(pid: u32) -> (usize, usize) {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    };

    // SAFETY: a query by pid with the least access that
    // `GetProcessMemoryInfo` accepts; the handle is closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    assert!(!process.is_null(), "cannot open host {pid}");
    // SAFETY: an all-zero counters struct is valid plain data.
    let mut counters: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    counters.cb = size;
    // SAFETY: the handle is live; `counters` is writable and `size` is its
    // exact size (the EX layout begins with the base counters).
    let ok = unsafe {
        GetProcessMemoryInfo(
            process,
            (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
            size,
        )
    };
    // SAFETY: closed once.
    unsafe { CloseHandle(process) };
    assert_ne!(ok, 0, "GetProcessMemoryInfo failed for host {pid}");
    (counters.WorkingSetSize, counters.PrivateUsage)
}

/// Prints one JSON line with the host's memory after `Ready` and after each of
/// two `Warm` round trips. Run by hand, in release mode, with `--ignored`.
#[test]
#[ignore = "measurement: run by hand with --release --ignored --nocapture"]
fn shell_host_memory_after_warm() {
    let (_root, path) = text_fixture();
    let mut host = Host::spawn();
    let pid = host.ready();
    let ready = process_memory(pid);
    let mut round = |id: u64| {
        let started = Instant::now();
        host.send(&ShellRequest::Warm {
            id,
            path: path.clone(),
        });
        let (_, result) = host.finish(id, DONE_TIMEOUT);
        assert_eq!(result, Ok(false));
        (started.elapsed(), process_memory(pid))
    };
    let (first_time, first) = round(1);
    let (second_time, second) = round(2);
    let mb = |bytes: usize| (bytes as f64 / 1_048_576.0 * 10.0).round() / 10.0;
    let ms = |time: Duration| (time.as_secs_f64() * 10_000.0).round() / 10.0;
    println!(
        "{{\"after_ready\":{{\"working_set_mb\":{},\"private_mb\":{}}},\"after_warm_1\":{{\"working_set_mb\":{},\"private_mb\":{},\"warm_ms\":{}}},\"after_warm_2\":{{\"working_set_mb\":{},\"private_mb\":{},\"warm_ms\":{}}}}}",
        mb(ready.0),
        mb(ready.1),
        mb(first.0),
        mb(first.1),
        ms(first_time),
        mb(second.0),
        mb(second.1),
        ms(second_time),
    );
    assert!(
        second_time < first_time,
        "{second_time:?} !< {first_time:?}"
    );
}

#[test]
fn every_extension_is_answered_even_when_it_cannot_be_loaded() {
    const FIRST: &str = "{AAAAAAAA-0000-0000-0000-000000000008}";
    const SECOND: &str = "{AAAAAAAA-0000-0000-0000-000000000009}";
    let root = tempfile::tempdir().unwrap();
    let target = ExtensionTarget::Space {
        path: root.path().to_str().unwrap().to_owned(),
    };
    let mut host = Host::spawn();
    host.ready();
    host.send(&ShellRequest::ListExtensions {
        id: 5,
        target: target.clone(),
        classes: vec![FIRST.into(), SECOND.into()],
    });
    let reading = |class: &str| ShellEvent::Reading {
        id: 5,
        class: class.into(),
    };
    let nothing = |class: &str| ShellEvent::Items {
        id: 5,
        class: class.into(),
        items: Vec::new(),
    };
    let expected = [
        reading(FIRST),
        nothing(FIRST),
        reading(SECOND),
        nothing(SECOND),
        ShellEvent::Done {
            id: 5,
            result: Ok(false),
        },
    ];
    for event in expected {
        assert_eq!(host.next(DONE_TIMEOUT), Some(event));
    }
    // No window to run a command over.
    host.send(&ShellRequest::RunExtension {
        id: 6,
        parent: 0,
        target,
        class: FIRST.into(),
        command: 1,
        label: "Zip".into(),
    });
    assert_eq!(
        host.next(DONE_TIMEOUT),
        Some(ShellEvent::Reading {
            id: 6,
            class: FIRST.into()
        })
    );
    let (phases, result) = host.finish(6, DONE_TIMEOUT);
    assert!(phases.is_empty());
    assert_eq!(result, Err(Fault::new(FaultCode::InvalidState)));
}
