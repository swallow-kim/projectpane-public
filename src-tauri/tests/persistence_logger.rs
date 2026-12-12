use projectpane_core::{
    domain,
    persistence::{BoundedLogger, EventKind, LogEvent},
};
use std::{fs, time::Duration};

fn event() -> LogEvent {
    LogEvent::new(EventKind::AppStarted, None, None)
}

#[test]
fn shutdown_from_clone_drains_and_closes_every_producer() {
    let directory = tempfile::tempdir().unwrap();
    let logger = BoundedLogger::start(directory.path().into()).unwrap();
    logger.record(event());
    logger.record(LogEvent::new(
        EventKind::AppStopped,
        Some(3),
        Some(domain::FaultCode::IoError),
    ));
    logger.clone().shutdown(Duration::from_secs(2)).unwrap();
    let bytes = fs::read(directory.path().join("logs/current.jsonl")).unwrap();
    let records: Vec<serde_json::Value> = bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0]["event"], "app_started");
    assert_eq!(records[1]["event"], "app_stopped");
    assert_eq!(records[1]["code"], "io_error");
    for record in records {
        let object = record.as_object().unwrap();
        assert_eq!(object.len(), 5);
        assert!(
            object
                .keys()
                .all(|key| ["timestampMs", "time", "event", "pane", "code"].contains(&key.as_str()))
        );
        assert!(object["time"].as_str().unwrap().ends_with('Z'));
    }
    assert_eq!(logger.dropped_count(), 0);
    logger.record(event());
    assert_eq!(logger.dropped_count(), 1);
}

#[test]
fn partial_tail_and_oversized_logs_recover_with_bounded_rotation() {
    let directory = tempfile::tempdir().unwrap();
    let logs = directory.path().join("logs");
    fs::create_dir(&logs).unwrap();
    let line = b"{\"event\":\"app_started\",\"pane\":null,\"code\":null,\"timestampMs\":1}\n";
    let mut existing = Vec::new();
    while existing.len() + line.len() <= 512 * 1024 {
        existing.extend_from_slice(line);
    }
    existing.extend_from_slice(b"{\"interrupted");
    fs::write(logs.join("current.jsonl"), &existing).unwrap();
    fs::write(logs.join("1.jsonl"), line.repeat(10_000)).unwrap();
    fs::write(logs.join("2.jsonl"), line).unwrap();
    let logger = BoundedLogger::start(directory.path().into()).unwrap();
    for _ in 0..100 {
        logger.record(event());
    }
    logger.shutdown(Duration::from_secs(2)).unwrap();
    assert_eq!(fs::read_dir(&logs).unwrap().count(), 3);
    for name in ["current.jsonl", "1.jsonl", "2.jsonl"] {
        let bytes = fs::read(logs.join(name)).unwrap();
        assert!(bytes.len() <= 512 * 1024);
        assert!(bytes.ends_with(b"\n"));
        for line in bytes
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            assert!(serde_json::from_slice::<serde_json::Value>(line).is_ok());
        }
    }
    let current = fs::read_to_string(logs.join("current.jsonl")).unwrap();
    assert_eq!(current.lines().count(), 100);
}

#[test]
fn second_logger_cannot_open_active_writers_files() {
    let directory = tempfile::tempdir().unwrap();
    let logger = BoundedLogger::start(directory.path().into()).unwrap();
    assert!(matches!(
        BoundedLogger::start(directory.path().into()),
        Err(projectpane_core::persistence::LogError::Busy)
    ));
    logger.shutdown(Duration::from_secs(2)).unwrap();
    BoundedLogger::start(directory.path().into())
        .unwrap()
        .shutdown(Duration::from_secs(2))
        .unwrap();
}

#[test]
fn writer_io_failure_disables_logging_and_surfaces_at_shutdown() {
    let directory = tempfile::tempdir().unwrap();
    let logger = BoundedLogger::start(directory.path().into()).unwrap();
    fs::create_dir(directory.path().join("logs/current.jsonl")).unwrap();
    logger.record(event());
    assert_eq!(
        logger.shutdown(Duration::from_secs(2)),
        Err(projectpane_core::persistence::LogError::Io)
    );
}

#[test]
fn optional_fields_appear_only_when_set_and_keep_redacted_detail() {
    let directory = tempfile::tempdir().unwrap();
    let logger = BoundedLogger::start(directory.path().into()).unwrap();
    assert_eq!(
        logger.directory(),
        Some(directory.path().join("logs").as_path())
    );
    let mut started = event();
    started.version = Some("9.9.9".into());
    started.windows = Some("Windows 10 22H2 (19045.1)".into());
    logger.record(started);
    let mut failed = LogEvent::new(
        EventKind::CommandFailed,
        None,
        Some(domain::FaultCode::AccessDenied),
    );
    failed.command = Some("start_listing".into());
    failed.detail = Some(projectpane_core::persistence::redact_detail(
        "denied at C:\\Users\\x\\a.txt",
    ));
    logger.record(failed);
    logger.shutdown(Duration::from_secs(2)).unwrap();
    let text = fs::read_to_string(directory.path().join("logs/current.jsonl")).unwrap();
    let records: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records[0]["version"], "9.9.9");
    assert!(records[0].get("command").is_none());
    assert_eq!(records[1]["event"], "command_failed");
    assert_eq!(records[1]["command"], "start_listing");
    assert_eq!(records[1]["code"], "access_denied");
    assert_eq!(records[1]["detail"], "denied at <path>");
    assert!(!text.contains("Users"));
}
