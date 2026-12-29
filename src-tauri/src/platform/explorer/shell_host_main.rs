//! `projectpane-read-worker --shell-menu`: hosts the Shell context menu in its
//! own process, so a Shell extension that crashes or hangs takes down only this
//! host. Requests arrive as one `ShellRequest` per stdin line; `Ready`, `Phase`,
//! `Reading`, `Items` and `Done` leave as one `ShellEvent` per stdout line. stdout carries only
//! protocol lines; short diagnostics, never paths, go to stderr.
use super::{
    context_menu::{MenuLease, MenuPhase, MenuSession},
    menu_host::{ChosenItem, ShellMenuHost},
    shell_protocol::{ShellEvent, ShellRequest, validate},
};
use crate::domain::{Fault, FaultCode, MAX_FRAME};
use serde::Deserialize;
use std::{
    io::{self, BufRead, Stdout, Write},
    sync::{Arc, Mutex, PoisonError},
    thread,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

/// What one read from stdin produced.
#[derive(Debug, PartialEq)]
enum Frame {
    /// A complete line, without its line ending.
    Line,
    /// A line longer than `MAX_FRAME` bytes, read and dropped whole.
    TooLong,
    Eof,
}

/// Reads one `\n`-terminated line into `line` without holding more than
/// `MAX_FRAME` bytes of it. A final line without `\n` still counts.
fn read_frame(input: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<Frame> {
    line.clear();
    let mut too_long = false;
    let mut read_any = false;
    loop {
        let available = match input.fill_buf() {
            Ok(available) => available,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            return Ok(match (read_any, too_long) {
                (false, _) => Frame::Eof,
                (true, true) => Frame::TooLong,
                (true, false) => Frame::Line,
            });
        }
        read_any = true;
        let (chunk, used, ended) = match available.iter().position(|&byte| byte == b'\n') {
            Some(end) => (&available[..end], end + 1, true),
            None => (available, available.len(), false),
        };
        if !too_long {
            if line.len() + chunk.len() > MAX_FRAME {
                too_long = true;
                line.clear();
            } else {
                line.extend_from_slice(chunk);
            }
        }
        input.consume(used);
        if ended {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return Ok(if too_long {
                Frame::TooLong
            } else {
                Frame::Line
            });
        }
    }
}

/// What a line asks for: a valid request, a fault to answer for a readable
/// id, or nothing to answer.
#[derive(Debug, PartialEq)]
enum Parsed {
    Request(ShellRequest),
    Reject { id: u64, fault: Fault },
    Unreadable,
}

fn parse(line: &[u8]) -> Parsed {
    #[derive(Deserialize)]
    struct IdOnly {
        id: u64,
    }
    match serde_json::from_slice::<ShellRequest>(line) {
        Ok(request) => match validate(&request) {
            Ok(()) => Parsed::Request(request),
            Err(fault) => Parsed::Reject {
                id: request_id(&request),
                fault,
            },
        },
        Err(_) => match serde_json::from_slice::<IdOnly>(line) {
            Ok(IdOnly { id }) => Parsed::Reject {
                id,
                fault: Fault::new(FaultCode::InvalidRequest),
            },
            Err(_) => Parsed::Unreadable,
        },
    }
}

fn request_id(request: &ShellRequest) -> u64 {
    match request {
        ShellRequest::Warm { id, .. }
        | ShellRequest::Prepare { id, .. }
        | ShellRequest::Show { id, .. }
        | ShellRequest::ShowBackground { id, .. }
        | ShellRequest::ListExtensions { id, .. }
        | ShellRequest::RunExtension { id, .. }
        | ShellRequest::Cancel { id } => *id,
    }
}

/// stdout, shared by every thread; each event is written and flushed as one
/// line under the lock. A failed write is dropped: the app reading it is gone
/// and stdin ends next.
#[derive(Clone)]
struct Output(Arc<Mutex<Stdout>>);

impl Output {
    fn emit(&self, event: &ShellEvent) {
        let Ok(mut line) = serde_json::to_vec(event) else {
            return;
        };
        line.push(b'\n');
        let mut stdout = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = stdout.write_all(&line).and_then(|()| stdout.flush());
    }

    fn done(&self, id: u64, result: Result<bool, Fault>) {
        self.emit(&ShellEvent::Done { id, result });
    }
}

/// Reports that the extension `class` is about to be loaded for request `id`.
fn reading(output: &Output, id: u64, class: &str) -> impl FnOnce() + Send + 'static {
    let output = output.clone();
    let class = class.to_owned();
    move || output.emit(&ShellEvent::Reading { id, class })
}

/// Where a menu reports its phases.
type PhaseSink = Box<dyn Fn(MenuPhase) + Send>;

/// The host state the stdin loop hands to request threads.
struct Host {
    menus: Arc<ShellMenuHost>,
    session: Arc<MenuSession>,
    /// The id of the `Show` or `RunExtension` holding the session lease, if any. Set on the
    /// stdin thread, cleared by its request thread once the menu is over.
    showing: Arc<Mutex<Option<u64>>>,
    output: Output,
}

impl Host {
    fn handle(&self, request: ShellRequest) {
        match request {
            ShellRequest::Warm { id, path } => {
                let menus = Arc::clone(&self.menus);
                self.spawn(id, move || menus.warm(path).map(|()| false));
            }
            ShellRequest::Prepare { id, key, paths } => {
                let menus = Arc::clone(&self.menus);
                self.spawn(id, move || menus.prepare(key, paths).map(|()| false));
            }
            ShellRequest::Show {
                id,
                key,
                parent,
                paths,
            } => self.show(id, parent, move |menus, lease, parent, phase| match key {
                Some(key) => menus.show_keyed(lease, parent, key, paths, phase),
                None => menus.show(lease, parent, paths, phase),
            }),
            ShellRequest::ShowBackground { id, parent, path } => {
                self.show(id, parent, move |menus, lease, parent, phase| {
                    menus.show_background(lease, parent, path, phase)
                });
            }
            ShellRequest::ListExtensions {
                id,
                target,
                classes,
            } => {
                let menus = Arc::clone(&self.menus);
                let output = self.output.clone();
                self.spawn(id, move || {
                    for class in classes {
                        let reading = reading(&output, id, &class);
                        let items =
                            match menus.read_extension(target.clone(), class.clone(), reading) {
                                Ok(items) => items,
                                Err(fault) if fault.code == FaultCode::Busy => return Err(fault),
                                // One that fails offers nothing; the others still do.
                                Err(_) => Vec::new(),
                            };
                        output.emit(&ShellEvent::Items { id, class, items });
                    }
                    Ok(false)
                });
            }
            ShellRequest::RunExtension {
                id,
                parent,
                target,
                class,
                command,
                label,
            } => {
                let reading = reading(&self.output, id, &class);
                let item = ChosenItem {
                    target,
                    class,
                    command,
                    label,
                };
                self.show(id, parent, move |menus, lease, parent, phase| {
                    menus.run_extension(lease, parent, item, reading, phase)
                });
            }
            ShellRequest::Cancel { id } => {
                let showing = self.showing.lock().unwrap_or_else(PoisonError::into_inner);
                if *showing == Some(id) {
                    self.session.cancel();
                }
            }
        }
    }

    /// Runs `menu`, which shows one menu over `parent`, on a request thread.
    fn show(
        &self,
        id: u64,
        parent: u64,
        menu: impl FnOnce(&ShellMenuHost, MenuLease, usize, PhaseSink) -> Result<bool, Fault>
        + Send
        + 'static,
    ) {
        let Ok(parent) = usize::try_from(parent) else {
            self.output
                .done(id, Err(Fault::new(FaultCode::InvalidRequest)));
            return;
        };
        // Taken here, in request order, so a `Cancel` read next finds it.
        let lease = match self.session.begin() {
            Ok(lease) => lease,
            Err(fault) => {
                self.output.done(id, Err(fault));
                return;
            }
        };
        *self.showing.lock().unwrap_or_else(PoisonError::into_inner) = Some(id);
        let menus = Arc::clone(&self.menus);
        let showing = Arc::clone(&self.showing);
        let output = self.output.clone();
        self.spawn(id, move || {
            let phase = move |phase: MenuPhase| output.emit(&ShellEvent::Phase { id, phase });
            let result = menu(&menus, lease, parent, Box::new(phase));
            // The lease is released by now; a newer show may own the slot.
            let mut showing = showing.lock().unwrap_or_else(PoisonError::into_inner);
            if *showing == Some(id) {
                *showing = None;
            }
            result
        });
    }

    /// Runs `work` on a short request thread and answers `Done` with its result.
    fn spawn(&self, id: u64, work: impl FnOnce() -> Result<bool, Fault> + Send + 'static) {
        let output = self.output.clone();
        let spawned = thread::Builder::new()
            .name("projectpane-shell-request".into())
            .spawn(move || output.done(id, work()));
        if spawned.is_err() {
            // The closure, and any lease in it, is dropped already.
            let mut showing = self.showing.lock().unwrap_or_else(PoisonError::into_inner);
            if *showing == Some(id) {
                *showing = None;
            }
            drop(showing);
            self.output
                .done(id, Err(Fault::new(FaultCode::WorkerUnavailable)));
        }
    }

    /// stdin ended: close the menu still showing, if any.
    fn finish(&self) {
        if self
            .showing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
        {
            self.session.cancel();
        }
    }
}

/// Serves requests from stdin until it ends, then cancels any menu still
/// showing and returns. Request threads still running end with the process.
pub fn run() -> io::Result<()> {
    // Before any window, COM or Shell work. The packaged helper is built with
    // the `desktop` feature and carries Tauri's manifest, which sets no DPI
    // mode. When a manifest already set one this fails with access denied:
    // either way the mode is fixed by now, so the result is ignored.
    // SAFETY: takes a predefined context value and touches no memory of ours.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let output = Output(Arc::new(Mutex::new(io::stdout())));
    output.emit(&ShellEvent::Ready {
        pid: std::process::id(),
    });
    let host = Host {
        menus: Arc::new(ShellMenuHost::new()),
        session: Arc::new(MenuSession::default()),
        showing: Arc::default(),
        output,
    };
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut line = Vec::new();
    let ended = loop {
        match read_frame(&mut input, &mut line) {
            Ok(Frame::Line) => match parse(&line) {
                Parsed::Request(request) => host.handle(request),
                Parsed::Reject { id, fault } => host.output.done(id, Err(fault)),
                Parsed::Unreadable => {
                    if !line.iter().all(u8::is_ascii_whitespace) {
                        eprintln!("shell menu host: skipped a line without a readable id");
                    }
                }
            },
            Ok(Frame::TooLong) => eprintln!("shell menu host: skipped a line over the frame limit"),
            Ok(Frame::Eof) => break Ok(()),
            Err(error) => break Err(error),
        }
    };
    host.finish();
    ended
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Cursor};

    fn frames(bytes: &[u8], capacity: usize) -> Vec<(Frame, Vec<u8>)> {
        let mut input = BufReader::with_capacity(capacity, Cursor::new(bytes.to_vec()));
        let mut line = Vec::new();
        let mut seen = Vec::new();
        loop {
            let frame = read_frame(&mut input, &mut line).unwrap();
            if frame == Frame::Eof {
                return seen;
            }
            seen.push((frame, line.clone()));
        }
    }

    #[test]
    fn frames_split_on_newlines_and_drop_long_lines_whole() {
        let long = vec![b'x'; MAX_FRAME + 1];
        let fits = vec![b'y'; MAX_FRAME];
        let mut bytes = b"one\r\n".to_vec();
        bytes.extend_from_slice(&long);
        bytes.push(b'\n');
        bytes.extend_from_slice(&fits);
        bytes.extend_from_slice(b"\nlast");
        // A small buffer makes every line span several reads.
        let seen = frames(&bytes, 7);
        assert_eq!(
            seen,
            [
                (Frame::Line, b"one".to_vec()),
                (Frame::TooLong, Vec::new()),
                (Frame::Line, fits),
                (Frame::Line, b"last".to_vec()),
            ]
        );
        assert!(frames(b"", 7).is_empty());
    }

    #[test]
    fn parse_answers_a_readable_id_and_skips_the_rest() {
        let warm = br#"{"type":"warm","id":1,"path":"C:\\t\\a.txt"}"#;
        assert!(matches!(
            parse(warm),
            Parsed::Request(ShellRequest::Warm { id: 1, .. })
        ));
        assert_eq!(
            parse(br#"{"type":"launch","id":4}"#),
            Parsed::Reject {
                id: 4,
                fault: Fault::new(FaultCode::InvalidRequest)
            }
        );
        let many = serde_json::to_vec(&ShellRequest::Show {
            id: 9,
            key: None,
            parent: 1,
            paths: vec!["C:\\t\\a.txt".into(); 129],
        })
        .unwrap();
        assert_eq!(
            parse(&many),
            Parsed::Reject {
                id: 9,
                fault: Fault::new(FaultCode::ResourceLimit)
            }
        );
        assert_eq!(parse(b"not json"), Parsed::Unreadable);
        assert_eq!(parse(br#"{"type":"warm"}"#), Parsed::Unreadable);
        assert_eq!(parse(br#"{"id":-1}"#), Parsed::Unreadable);
    }
}
