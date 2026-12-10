#![cfg(windows)]
//! Puts a window and a real Shell menu on screen through the `--shell-menu`
//! host. Every test is `#[ignore]`: run with `-- --ignored` only on an unlocked
//! interactive desktop. No menu command is ever chosen: the menu is closed with
//! `Cancel`, or by killing the host.

use projectpane_core::platform::explorer::{
    context_menu::MenuPhase,
    shell_protocol::{ShellEvent, ShellRequest},
};
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, WPARAM},
        System::Threading::{
            AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, BringWindowToTop, CreateWindowExW, DestroyWindow,
            DispatchMessageW, EnumWindows, GetClassNameW, GetForegroundWindow,
            GetWindowThreadProcessId, IsHungAppWindow, IsWindowVisible, MSG, PM_REMOVE,
            PeekMessageW, SMTO_ABORTIFHUNG, SW_SHOWNORMAL, SendMessageTimeoutW,
            SetForegroundWindow, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WM_NULL,
            WS_OVERLAPPEDWINDOW, WS_VISIBLE,
        },
    },
    core::{BOOL, PWSTR, w},
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TIMEOUT: Duration = Duration::from_secs(30);

/// Panics unless a desktop session is interactive and unlocked.
fn require_interactive_desktop() {
    // SAFETY: a plain query with no arguments.
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.is_invalid() {
        panic!("needs an interactive desktop session");
    }
    let name = process_name(window_pid(foreground)).to_ascii_lowercase();
    if name == "lockapp.exe" || name == "logonui.exe" {
        panic!("needs an unlocked interactive desktop session");
    }
}

fn window_pid(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: `pid` outlives the call; a stale window only yields 0.
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

/// The executable file name of `pid`, or empty when it cannot be read.
fn process_name(pid: u32) -> String {
    // SAFETY: query-only access; the handle is closed below.
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return String::new();
    };
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: `buffer` holds `length` UTF-16 units and outlives the call.
    let read = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    };
    // SAFETY: `process` was opened above and is closed once.
    let _ = unsafe { CloseHandle(process) };
    if read.is_err() {
        return String::new();
    }
    let path = String::from_utf16_lossy(&buffer[..length as usize]);
    path.rsplit('\\').next().unwrap_or_default().to_owned()
}

/// Dispatches this thread's pending window messages, so the test window
/// answers the host and the system while the test waits.
fn pump() {
    let mut message = MSG::default();
    // SAFETY: `message` outlives the calls; only this thread's messages are removed.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

fn pump_for(duration: Duration) {
    let until = Instant::now() + duration;
    while Instant::now() < until {
        pump();
        thread::sleep(Duration::from_millis(10));
    }
}

/// A visible top-level window of this process, made foreground; destroyed on drop.
struct TestWindow(HWND);

impl TestWindow {
    fn foreground() -> Self {
        // SAFETY: the system STATIC class needs no registration; the window is
        // destroyed by `Drop` on this thread.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("shell host native test"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                200,
                200,
                480,
                360,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let window = Self(hwnd);
        // SAFETY: plain window calls on the live window created above. The
        // input attachment to the current foreground thread is undone at once;
        // it only lets this background test process take the foreground.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let foreground = GetForegroundWindow();
            let theirs = GetWindowThreadProcessId(foreground, None);
            let ours = GetCurrentThreadId();
            let attached =
                theirs != 0 && theirs != ours && AttachThreadInput(ours, theirs, true).as_bool();
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            if attached {
                let _ = AttachThreadInput(ours, theirs, false);
            }
        }
        pump_for(Duration::from_millis(200));
        // SAFETY: a plain query with no arguments.
        assert_eq!(
            unsafe { GetForegroundWindow() },
            hwnd,
            "test window is not foreground"
        );
        window
    }

    fn handle(&self) -> u64 {
        self.0.0 as usize as u64
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        // SAFETY: the window was created on this thread and is destroyed once.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// Visible popup menu windows (`#32768`) and the process owning each.
fn visible_menus() -> Vec<(HWND, u32)> {
    unsafe extern "system" fn collect(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the `Vec` passed to `EnumWindows` below, alive for the call.
        let found = unsafe { &mut *(found.0 as *mut Vec<(HWND, u32)>) };
        let mut class = [0u16; 16];
        // SAFETY: `class` outlives the calls on a window the system just listed.
        let length = unsafe { GetClassNameW(window, &mut class) } as usize;
        if String::from_utf16_lossy(&class[..length]) == "#32768"
            // SAFETY: as above.
            && unsafe { IsWindowVisible(window) }.as_bool()
        {
            found.push((window, window_pid(window)));
        }
        true.into()
    }
    let mut found: Vec<(HWND, u32)> = Vec::new();
    // SAFETY: `collect` only touches `found`, which outlives the enumeration.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&mut found as *mut _ as isize)) };
    found
}

/// The `--shell-menu` host, read while this thread keeps pumping its messages.
struct Host {
    child: Child,
    stdin: Option<ChildStdin>,
    events: Receiver<ShellEvent>,
}

impl Host {
    fn spawn() -> Self {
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
                let event = serde_json::from_str::<ShellEvent>(&line).unwrap();
                if sender.send(event).is_err() {
                    return;
                }
            }
        });
        let host = Self {
            child,
            stdin,
            events,
        };
        match host.next(TIMEOUT) {
            Some(ShellEvent::Ready { .. }) => host,
            other => panic!("expected ready, got {other:?}"),
        }
    }

    fn send(&mut self, request: &ShellRequest) {
        let stdin = self.stdin.as_mut().unwrap();
        let mut line = serde_json::to_vec(request).unwrap();
        line.push(b'\n');
        stdin.write_all(&line).unwrap();
        stdin.flush().unwrap();
    }

    /// The next event, pumping this thread's messages while waiting.
    fn next(&self, timeout: Duration) -> Option<ShellEvent> {
        let until = Instant::now() + timeout;
        loop {
            pump();
            match self.events.try_recv() {
                Ok(event) => return Some(event),
                Err(TryRecvError::Disconnected) => return None,
                Err(TryRecvError::Empty) if Instant::now() >= until => return None,
                Err(TryRecvError::Empty) => thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    /// Waits for `phase` of request `id`; panics on its `Done` or a timeout.
    fn expect_phase(&self, id: u64, wanted: MenuPhase) {
        loop {
            match self.next(TIMEOUT) {
                Some(ShellEvent::Phase { id: seen, phase }) if seen == id && phase == wanted => {
                    return;
                }
                Some(ShellEvent::Done { id: seen, result }) if seen == id => {
                    panic!("request {id} ended before {wanted:?}: {result:?}")
                }
                Some(_) => {}
                None => panic!("no {wanted:?} for request {id}"),
            }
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

fn text_fixture() -> (tempfile::TempDir, String) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("a.txt");
    std::fs::write(&path, b"shell host fixture").unwrap();
    let path = path.to_str().unwrap().to_owned();
    (root, path)
}

/// Held by each test for its whole run: they all need the foreground.
fn desktop() -> MutexGuard<'static, ()> {
    static DESKTOP: Mutex<()> = Mutex::new(());
    DESKTOP.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Shows the menu for a fixture over a fresh foreground window and waits until
/// it is tracking.
fn show_tracking(id: u64) -> (tempfile::TempDir, TestWindow, Host) {
    require_interactive_desktop();
    let (root, path) = text_fixture();
    let window = TestWindow::foreground();
    let mut host = Host::spawn();
    // SAFETY: this process owns the foreground, so it may pass it on.
    unsafe { AllowSetForegroundWindow(host.child.id()) }.unwrap();
    host.send(&ShellRequest::Show {
        id,
        key: None,
        parent: window.handle(),
        paths: vec![path],
    });
    host.expect_phase(id, MenuPhase::Tracking);
    (root, window, host)
}

#[test]
#[ignore = "shows a window and a Shell menu; needs an unlocked interactive desktop"]
fn native_host_menu_shows_over_parent_and_returns_focus() {
    let _desktop = desktop();
    let (_root, window, mut host) = show_tracking(1);
    pump_for(Duration::from_millis(400));
    let pid = host.child.id();
    let menus = visible_menus();
    assert!(
        menus.iter().any(|&(_, owner)| owner == pid),
        "no menu window of the host: {menus:?}"
    );
    host.send(&ShellRequest::Cancel { id: 1 });
    loop {
        match host.next(TIMEOUT) {
            Some(ShellEvent::Done { id: 1, result }) => {
                assert_eq!(result, Ok(false));
                break;
            }
            Some(ShellEvent::Phase { phase, .. }) => {
                assert_ne!(phase, MenuPhase::Invoking, "a command was chosen");
            }
            Some(_) => {}
            None => panic!("no done after cancel"),
        }
    }
    let until = Instant::now() + Duration::from_secs(2);
    // SAFETY: a plain query with no arguments.
    while unsafe { GetForegroundWindow() } != window.0 && Instant::now() < until {
        pump_for(Duration::from_millis(20));
    }
    // SAFETY: as above.
    assert_eq!(unsafe { GetForegroundWindow() }, window.0);
}

#[test]
#[ignore = "shows a window and a Shell menu; needs an unlocked interactive desktop"]
fn native_host_killed_while_tracking_leaves_the_parent_usable() {
    let _desktop = desktop();
    let (_root, window, mut host) = show_tracking(2);
    host.child.kill().unwrap();
    host.child.wait().unwrap();
    pump_for(Duration::from_secs(1));
    let menus = visible_menus();
    assert!(menus.is_empty(), "a menu window is left: {menus:?}");
    // SAFETY: a plain query on the live test window.
    assert!(!unsafe { IsHungAppWindow(window.0) }.as_bool());
    // Sent from another thread, so the test window must answer through its queue
    // while this thread pumps.
    let target = window.handle() as usize;
    let answered = thread::spawn(move || {
        let mut result = 0usize;
        // SAFETY: `result` outlives the call; a destroyed window only fails it.
        unsafe {
            SendMessageTimeoutW(
                HWND(target as *mut _),
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                1000,
                Some(&mut result),
            )
        }
        .0 != 0
    });
    while !answered.is_finished() {
        pump_for(Duration::from_millis(10));
    }
    assert!(
        answered.join().unwrap(),
        "test window did not answer WM_NULL"
    );
}
