use super::*;

pub(super) async fn fixture(reply: &str) -> (Session, tempfile::NamedTempFile) {
    let (session, mut reply_files) = fixture_replies(&[reply]).await;
    (session, reply_files.remove(0))
}

/// A worker that answers each request with the next of `replies`, in order,
/// then blocks on one more request.
async fn fixture_replies(replies: &[&str]) -> (Session, Vec<tempfile::NamedTempFile>) {
    use std::io::Write;
    let reply_files: Vec<_> = replies
        .iter()
        .map(|reply| {
            let mut reply_file = tempfile::NamedTempFile::new().unwrap();
            writeln!(reply_file, "{reply}").unwrap();
            reply_file.flush().unwrap();
            reply_file
        })
        .collect();
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let answers: String = reply_files
            .iter()
            .map(|file| format!("set /P request= & type \"{}\" & ", file.path().display()))
            .collect();
        let mut command = Command::new("cmd.exe");
        command
            .as_std_mut()
            .raw_arg(format!("/D /S /C \"{answers}set /P blocked=\""));
        command.creation_flags(0x00000008);
        command
    };
    #[cfg(unix)]
    let mut command = {
        let answers: String = (1..=reply_files.len())
            .map(|index| format!("read request; cat \"${index}\"; "))
            .collect();
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", &format!("{answers}read blocked"), "fixture"])
            .args(reply_files.iter().map(|file| file.path().to_str().unwrap()));
        command
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    #[cfg(windows)]
    let job = {
        let job = worker_job::WorkerJob::new().unwrap();
        job.assign(&mut child).await.unwrap();
        job
    };
    let input = child.stdin.take().unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    let session = Session {
        binding: Mutex::new(Binding {
            identity: Some(identity("test-1")),
            path: Some(FIXTURE_PATH.into()),
            parked: 0,
        }),
        pid: child.id(),
        pipes: AsyncMutex::new(Pipes {
            child,
            input,
            output,
            #[cfg(windows)]
            _job: job,
            complete: false,
        }),
        cancelled: watch::channel(false).0,
    };
    (session, reply_files)
}

#[tokio::test]
async fn malformed_replies_are_protocol_errors_and_reaped_before_return() {
    for reply in [
        r#"{"Err":{"code":"unknown-private-value"}}"#,
        "not-json",
        r#"{"Ok":{"revision":1,"offset":0,"entries":[],"total":0,"complete":true,"capped":false,"snapshotBytes":0}}"#,
        r#"{"Ok":{"revision":1,"offset":1,"entries":[],"total":0,"complete":true,"capped":false,"snapshotBytes":0,"capReason":null}}"#,
        r#"{"Ok":{"revision":1,"offset":0,"entries":[],"total":100001,"complete":true,"capped":false,"snapshotBytes":0,"capReason":null}}"#,
        r#"{"Ok":{"revision":1,"offset":0,"entries":[],"total":0,"complete":true,"capped":true,"snapshotBytes":0,"capReason":"unknown"}}"#,
    ] {
        let (session, _reply_file) = fixture(reply).await;
        let result = session
            .exchange(
                &identity("test-1"),
                Request::Progress,
                Duration::from_secs(8),
            )
            .await;
        assert_eq!(result.unwrap_err().code, FaultCode::ProtocolError);
        let mut pipes = session.pipes.lock().await;
        assert_eq!(pipes.child.id(), None);
        assert!(pipes.child.try_wait().unwrap().is_some());
        assert!(*session.cancelled.borrow());
    }
}

#[tokio::test]
async fn a_payload_limit_keeps_the_worker_for_the_next_request() {
    let (session, _reply_files) = fixture_replies(&[PAYLOAD_LIMIT_REPLY, PROGRESS_REPLY]).await;
    let current = identity("test-1");
    let pid = session.pipes.lock().await.child.id();
    assert!(pid.is_some());
    // Too large to send: refused before anything is written to the worker.
    let oversized = Request::ActivateMany {
        entry_ids: vec!["x".repeat(MAX_FRAME)],
    };
    // Answered by the worker's own fault frame, as when its targets would not
    // fit one reply.
    let answered = Request::ActivateMany {
        entry_ids: vec!["a".into(), "b".into()],
    };
    for request in [oversized, answered] {
        let fault = session
            .exchange_response(&current, request, Duration::from_secs(8))
            .await
            .unwrap_err();
        assert_eq!(fault.code, FaultCode::PayloadLimit);
        assert!(!*session.cancelled.borrow());
        let mut pipes = session.pipes.lock().await;
        assert_eq!(pipes.child.id(), pid);
        assert!(pipes.child.try_wait().unwrap().is_none());
    }
    // The same worker answers the next request.
    let reply = session
        .exchange(&current, Request::Progress, Duration::from_secs(8))
        .await
        .unwrap();
    assert_eq!(reply.identity, current);
    assert_eq!(session.pipes.lock().await.child.id(), pid);
    session.stop().await;
}

#[tokio::test]
async fn a_broken_pipe_kills_the_worker_even_with_a_code_that_keeps_it() {
    let (session, _reply_file) = fixture(PROGRESS_REPLY).await;
    let current = identity("test-1");
    {
        let mut pipes = session.pipes.lock().await;
        pipes.complete = true;
        // The worker's own NotFound fault line leaves the pipe framed.
        let answered = Err(Failed::from(Fault::new(FaultCode::NotFound)));
        session.settle(&mut pipes, &answered).await;
        assert!(pipes.child.try_wait().unwrap().is_none());
        assert!(!*session.cancelled.borrow());
        // A pipe that failed with an I/O error of kind NotFound may be mid-frame.
        let lost = Failed::lost(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert!(lost.transport);
        assert_eq!(lost.fault.code, FaultCode::NotFound);
        session.settle(&mut pipes, &Err(lost)).await;
        assert_eq!(pipes.child.id(), None);
        assert!(pipes.child.try_wait().unwrap().is_some());
    }
    assert!(*session.cancelled.borrow());
    // Neither parked for the next folder nor claimed by it.
    assert_eq!(session.park(&current), None);
    assert!(
        session
            .try_claim(identity("test-2"), NEXT_PATH.into())
            .is_none()
    );
}

/// The folder the fixture session was opened for.
const FIXTURE_PATH: &str = r"C:\fixture";

/// The folder a claim in these tests opens.
const NEXT_PATH: &str = r"C:\next";

const PROGRESS_REPLY: &str = r#"{"Ok":{"revision":1,"offset":0,"entries":[],"total":0,"complete":true,"capped":false,"snapshotBytes":0,"capReason":null}}"#;

const PAYLOAD_LIMIT_REPLY: &str = r#"{"Err":{"code":"payload_limit"}}"#;

pub(super) fn identity(request_id: &str) -> Identity {
    Identity {
        pane: 0,
        tab_id: "test".into(),
        request_id: request_id.into(),
        generation: 1,
    }
}

#[tokio::test]
async fn exchange_for_a_replaced_identity_is_stale_and_keeps_the_worker() {
    let (session, _reply_file) = fixture(PROGRESS_REPLY).await;
    let (a, b) = (identity("test-1"), identity("test-2"));
    drop(session.try_claim(b.clone(), NEXT_PATH.into()).unwrap());
    assert_eq!(
        session
            .exchange(&a, Request::Progress, Duration::from_secs(8))
            .await
            .unwrap_err()
            .code,
        FaultCode::StaleRequest
    );
    assert!(!*session.cancelled.borrow());
    let reply = session
        .exchange(&b, Request::Progress, Duration::from_secs(8))
        .await
        .unwrap();
    assert_eq!(reply.identity, b);
    session.stop().await;
}

#[tokio::test]
async fn cancel_of_a_replaced_identity_leaves_the_claimed_session_alone() {
    let (session, _reply_file) = fixture(PROGRESS_REPLY).await;
    let (a, b) = (identity("test-1"), identity("test-2"));
    let claim = session.try_claim(b.clone(), NEXT_PATH.into()).unwrap();
    assert_eq!(session.park(&a), None);
    // A wrong stop would wait for the claim's pipe lock; fail instead of hanging.
    assert!(
        !timeout(Duration::from_secs(5), session.stop_if(&a))
            .await
            .unwrap()
    );
    assert!(!*session.cancelled.borrow());
    drop(claim);
    assert_eq!(session.park(&a), None);
    assert!(!session.stop_if(&a).await);
    session
        .exchange(&b, Request::Progress, Duration::from_secs(8))
        .await
        .unwrap();
    assert!(session.stop_if(&b).await);
    assert!(
        session
            .try_claim(identity("test-3"), r"C:\c".into())
            .is_none()
    );
}

#[tokio::test]
async fn a_claim_reports_the_folder_it_opens_and_a_park_forgets_it() {
    let (session, _reply_file) = fixture(PROGRESS_REPLY).await;
    let (a, b) = (identity("test-1"), identity("test-2"));
    assert_eq!(session.listing_path(&a).as_deref(), Some(FIXTURE_PATH));
    drop(session.try_claim(b.clone(), NEXT_PATH.into()).unwrap());
    // The reused worker never reports the folder of the listing it served before.
    assert_eq!(session.listing_path(&a), None);
    assert_eq!(session.listing_path(&b).as_deref(), Some(NEXT_PATH));
    session
        .exchange(&b, Request::Progress, Duration::from_secs(8))
        .await
        .unwrap();
    assert!(session.park(&b).is_some());
    assert_eq!(session.listing_path(&b), None);
    session.stop().await;
}
