use super::log_files::LogFiles;
use crate::domain::FaultCode;
use serde::Serialize;
use std::{
    fmt,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    time::Duration,
};

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    AppStarted,
    DuplicateInstance,
    InstanceFocused,
    InstanceFocusFailed,
    ListingStarted,
    ListingFailed,
    CancelFailed,
    WindowStateLoaded,
    WindowStateSaved,
    WindowStateInvalid,
    WindowStateUnavailable,
    WindowRestoreFailed,
    AppStopped,
    /// The operation log holds records this version cannot read; they were left alone.
    OperationRecordsSkipped,
    /// A command the window called failed; `command` and `code` say which and how.
    CommandFailed,
    /// The window met an error it did not handle; `detail` holds its redacted message.
    ClientError,
}

/// One line of the diagnostic log. It never holds file names or paths: `detail` is
/// redacted before it gets here, and the other text fields are fixed identifiers.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEvent {
    pub event: EventKind,
    pub pane: Option<u8>,
    pub code: Option<FaultCode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl LogEvent {
    pub fn new(event: EventKind, pane: Option<u8>, code: Option<FaultCode>) -> Self {
        Self {
            event,
            pane,
            code,
            version: None,
            windows: None,
            webview: None,
            command: None,
            detail: None,
        }
    }
}

/// The longest `detail` a log line keeps, in characters.
pub const MAX_DETAIL_CHARS: usize = 300;

/// Makes an error message safe for the log: paths and quoted text (which may be
/// file names) become `<path>` and `"…"`, control characters become spaces, and
/// the result is cut to [`MAX_DETAIL_CHARS`].
pub fn redact_detail(text: &str) -> String {
    let mut chars = Vec::new();
    for line in text.split_inclusive(['\n', '\r']) {
        // Anything can be in a name on a server, so what follows is not kept.
        match line.to_ascii_lowercase().find("sftp://") {
            Some(start) => chars.extend(line[..start].chars().chain("<path>\n".chars())),
            None => chars.extend(line.chars()),
        }
    }
    let mut out = String::new();
    let mut index = 0;
    // A path runs to the next character that cannot follow it in a message.
    let path_end = |mut at: usize| {
        while at < chars.len()
            && !matches!(
                chars[at],
                '"' | '\'' | '<' | '>' | '|' | ':' | '\n' | '\r' | '\t' | '`'
            )
        {
            at += 1;
        }
        at
    };
    while index < chars.len() {
        let c = chars[index];
        let rest: String = chars[index..chars.len().min(index + 8)].iter().collect();
        let drive = c.is_ascii_alphabetic()
            && chars.get(index + 1) == Some(&':')
            && matches!(chars.get(index + 2), Some('\\' | '/'))
            && (index == 0 || !chars[index - 1].is_alphanumeric());
        if drive {
            out.push_str("<path>");
            index = path_end(index + 2);
        } else if rest.to_ascii_lowercase().starts_with("file://") {
            out.push_str("<path>");
            // A URL has no spaces; it ends at the first one.
            index += 7;
            while index < chars.len()
                && !chars[index].is_whitespace()
                && !matches!(chars[index], '"' | '\'' | '`' | ')')
            {
                index += 1;
            }
        } else if c == '\\' && chars.get(index + 1) == Some(&'\\') {
            out.push_str("<path>");
            index = path_end(index + 2);
        } else if c == '"' || c == '\'' || c == '`' {
            match chars[index + 1..].iter().position(|other| *other == c) {
                Some(length) => {
                    out.push(c);
                    out.push('…');
                    out.push(c);
                    index += length + 2;
                }
                None => {
                    out.push(c);
                    index += 1;
                }
            }
        } else {
            out.push(if c.is_control() { ' ' } else { c });
            index += 1;
        }
    }
    let trimmed = out.trim();
    match trimmed.char_indices().nth(MAX_DETAIL_CHARS) {
        Some((cut, _)) => format!("{}…", &trimmed[..cut]),
        None => trimmed.to_owned(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogError {
    Io,
    Busy,
    Timeout,
    Unavailable,
}
impl fmt::Display for LogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Io => "log IO failed",
            Self::Busy => "log writer already active",
            Self::Timeout => "log drain timed out",
            Self::Unavailable => "log writer unavailable",
        })
    }
}
impl std::error::Error for LogError {}
impl From<std::io::Error> for LogError {
    fn from(_: std::io::Error) -> Self {
        Self::Io
    }
}

type Completion = (Mutex<Option<Result<(), LogError>>>, Condvar);
struct Shared {
    sender: Mutex<Option<SyncSender<LogEvent>>>,
    completion: Arc<Completion>,
    dropped: AtomicU64,
}

#[derive(Clone)]
pub struct BoundedLogger {
    shared: Arc<Shared>,
    directory: Option<PathBuf>,
}

impl BoundedLogger {
    pub fn start(directory: PathBuf) -> Result<Self, LogError> {
        let root = directory.clone();
        let (sender, receiver) = mpsc::sync_channel(128);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let completion = Arc::new((Mutex::new(None), Condvar::new()));
        let finished = Arc::clone(&completion);
        std::thread::Builder::new()
            .name("foundation-log".into())
            .spawn(move || {
                let result = match LogFiles::open(directory) {
                    Ok(files) => {
                        if ready_tx.send(Ok(())).is_err() {
                            return;
                        }
                        drain(&files, receiver)
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        Err(error)
                    }
                };
                if let Ok(mut status) = finished.0.lock() {
                    *status = Some(result);
                    finished.1.notify_all();
                }
            })?;
        wait_for_ready(ready_rx)?;
        Ok(Self {
            directory: Some(LogFiles::directory_for(&root)),
            shared: Arc::new(Shared {
                sender: Mutex::new(Some(sender)),
                completion,
                dropped: AtomicU64::new(0),
            }),
        })
    }

    pub fn record(&self, event: LogEvent) {
        let sent = self.shared.sender.try_lock().ok().is_some_and(|sender| {
            sender
                .as_ref()
                .is_some_and(|sender| sender.try_send(event).is_ok())
        });
        if !sent {
            let _ =
                self.shared
                    .dropped
                    .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                        Some(count.saturating_add(1))
                    });
        }
    }

    /// The folder that holds the log files, to show and open for a problem report.
    pub fn directory(&self) -> Option<&std::path::Path> {
        self.directory.as_deref()
    }

    pub fn dropped_count(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }

    pub fn shutdown(&self, timeout: Duration) -> Result<(), LogError> {
        self.shared
            .sender
            .lock()
            .map_err(|_| LogError::Unavailable)?
            .take();
        let (lock, condition) = &*self.shared.completion;
        let status = lock.lock().map_err(|_| LogError::Unavailable)?;
        let (status, _) = condition
            .wait_timeout_while(status, timeout.min(Duration::from_secs(2)), |result| {
                result.is_none()
            })
            .map_err(|_| LogError::Unavailable)?;
        (*status).unwrap_or(Err(LogError::Timeout))
    }
}

fn wait_for_ready(receiver: mpsc::Receiver<Result<(), LogError>>) -> Result<(), LogError> {
    receiver
        .recv_timeout(Duration::from_secs(2))
        .map_err(|error| match error {
            mpsc::RecvTimeoutError::Timeout => LogError::Timeout,
            mpsc::RecvTimeoutError::Disconnected => LogError::Unavailable,
        })?
}

fn drain(files: &LogFiles, receiver: mpsc::Receiver<LogEvent>) -> Result<(), LogError> {
    for event in receiver {
        files.write(&event)?;
    }
    files.sync()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_wait_times_out_when_worker_never_responds() {
        let (sender, receiver) = mpsc::sync_channel(1);
        assert_eq!(wait_for_ready(receiver), Err(LogError::Timeout));
        assert!(sender.send(Ok(())).is_err());
    }

    #[test]
    fn ready_wait_preserves_startup_error_and_disconnect() {
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.send(Err(LogError::Busy)).unwrap();
        assert_eq!(wait_for_ready(receiver), Err(LogError::Busy));
        let (sender, receiver) = mpsc::sync_channel(1);
        drop(sender);
        assert_eq!(wait_for_ready(receiver), Err(LogError::Unavailable));
    }

    #[test]
    fn full_queue_drops_without_waiting_for_a_consumer() {
        let (sender, receiver) = mpsc::sync_channel(128);
        let logger = BoundedLogger {
            shared: Arc::new(Shared {
                sender: Mutex::new(Some(sender)),
                completion: Arc::new((Mutex::new(None), Condvar::new())),
                dropped: AtomicU64::new(0),
            }),
            directory: None,
        };
        for _ in 0..140 {
            logger.record(LogEvent::new(EventKind::AppStarted, None, None));
        }
        assert_eq!(logger.dropped_count(), 12);
        assert_eq!(receiver.try_iter().count(), 128);
    }

    #[test]
    fn shutdown_reports_a_writer_that_cannot_finish() {
        let (sender, _receiver) = mpsc::sync_channel(128);
        let logger = BoundedLogger {
            shared: Arc::new(Shared {
                sender: Mutex::new(Some(sender)),
                completion: Arc::new((Mutex::new(None), Condvar::new())),
                dropped: AtomicU64::new(0),
            }),
            directory: None,
        };
        assert_eq!(logger.shutdown(Duration::ZERO), Err(LogError::Timeout));
    }

    #[test]
    fn redaction_removes_paths_and_quoted_names() {
        assert_eq!(
            redact_detail("TypeError: cannot read C:\\Users\\Kim Min\\보고서.docx: denied"),
            "TypeError: cannot read <path>: denied"
        );
        assert_eq!(redact_detail("at \\\\server\\share\\a b"), "at <path>");
        // Anything can be in a name on a server.
        assert_eq!(
            redact_detail("no tab \"SFTP://web/Kim's \"a\"|`<b>` c:d\"\nin a line"),
            "no tab \"<path> in a line"
        );
        assert_eq!(
            redact_detail("load file:///D:/x/y.js failed"),
            "load <path> failed"
        );
        assert_eq!(
            redact_detail("open \"한글.txt\" or 'a.txt'"),
            "open \"…\" or '…'"
        );
        assert_eq!(redact_detail("it's\nfine"), "it's fine");
        assert_eq!(redact_detail("ABC:\\x"), "ABC:\\x");
        let long = "x".repeat(400);
        assert_eq!(redact_detail(&long).chars().count(), MAX_DETAIL_CHARS + 1);
    }
}
