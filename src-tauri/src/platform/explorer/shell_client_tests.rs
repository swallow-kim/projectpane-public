use super::*;
use crate::platform::explorer::menu_host;
use std::sync::{
    Mutex as StdMutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex},
    sync::mpsc::{UnboundedReceiver, unbounded_channel},
    task::JoinHandle,
};

const PID: u32 = 4242;
const PATH: &str = "C:\\t\\a.txt";

type Phases = Arc<StdMutex<Vec<MenuPhase>>>;

/// The test's side of one fake host start: it reads what the client wrote
/// and writes the host's events.
struct FakeHost {
    input: BufReader<DuplexStream>,
    output: DuplexStream,
}

impl FakeHost {
    /// The next request the client wrote, or `None` once the client closed
    /// the host's stdin.
    async fn request(&mut self) -> Option<ShellRequest> {
        let mut line = String::new();
        if self.input.read_line(&mut line).await.unwrap_or(0) == 0 {
            return None;
        }
        Some(serde_json::from_str(&line).expect("a request line"))
    }

    async fn send(&mut self, event: &ShellEvent) {
        let mut line = serde_json::to_vec(event).unwrap();
        line.push(b'\n');
        let _ = self.output.write_all(&line).await;
        let _ = self.output.flush().await;
    }

    async fn phase(&mut self, id: u64, phase: MenuPhase) {
        self.send(&ShellEvent::Phase { id, phase }).await;
    }

    async fn done(&mut self, id: u64, result: Result<bool, Fault>) {
        self.send(&ShellEvent::Done { id, result }).await;
    }
}

struct Fake {
    client: Arc<ShellHostClient>,
    starts: Arc<AtomicUsize>,
    hosts: UnboundedReceiver<FakeHost>,
    log: Arc<StdMutex<Vec<String>>>,
}

impl Fake {
    fn new() -> Self {
        let starts = Arc::new(AtomicUsize::new(0));
        let log = Arc::new(StdMutex::new(Vec::new()));
        let (sender, hosts) = unbounded_channel();
        let counted = Arc::clone(&starts);
        let factory = move || {
            counted.fetch_add(1, Ordering::SeqCst);
            let (client_input, host_input) = duplex(1 << 20);
            let (host_output, client_output) = duplex(1 << 20);
            let _ = sender.send(FakeHost {
                input: BufReader::new(host_input),
                output: host_output,
            });
            Ok((client_input, client_output, PID))
        };
        let allowed = Arc::clone(&log);
        let allow = move |pid: u32| allowed.lock().unwrap().push(format!("allow({pid})"));
        let mut client = ShellHostClient::with_transport(factory, allow);
        // Logged when the line is queued, inside the same call as `allow`, so
        // the log shows their order.
        let queued = Arc::clone(&log);
        client.queued = Some(Box::new(move |line: &[u8]| {
            let request: ShellRequest = serde_json::from_slice(line).unwrap();
            let kind = match request {
                ShellRequest::Warm { .. } => "warm",
                ShellRequest::Prepare { .. } => "prepare",
                ShellRequest::Show { .. } => "show",
                ShellRequest::ShowBackground { .. } => "show_background",
                ShellRequest::ListExtensions { .. } => "list_extensions",
                ShellRequest::RunExtension { .. } => "run_extension",
                ShellRequest::Cancel { .. } => "cancel",
            };
            queued.lock().unwrap().push(format!("queue({kind})"));
        }));
        Self {
            client: Arc::new(client),
            starts,
            hosts,
            log,
        }
    }

    fn starts(&self) -> usize {
        self.starts.load(Ordering::SeqCst)
    }

    /// The next host the client started, after it said `Ready`.
    async fn host(&mut self) -> FakeHost {
        let mut host = self.hosts.recv().await.expect("a host start");
        host.send(&ShellEvent::Ready { pid: PID }).await;
        host
    }

    fn warm(&self) -> JoinHandle<Result<(), Fault>> {
        let client = Arc::clone(&self.client);
        tokio::spawn(async move { client.warm(PATH.into()).await })
    }

    /// A `show` whose phases are recorded in the returned list.
    fn show(&self) -> (JoinHandle<Result<bool, Fault>>, Phases) {
        let client = Arc::clone(&self.client);
        let phases = Arc::new(StdMutex::new(Vec::new()));
        let seen = Arc::clone(&phases);
        let task = tokio::spawn(async move {
            client
                .show(0x1234, Some(7), vec![PATH.into()], move |phase| {
                    seen.lock().unwrap().push(phase)
                })
                .await
        });
        (task, phases)
    }
}

/// Reads the `Show` the client wrote and returns its id.
async fn show_id(host: &mut FakeHost) -> u64 {
    match host.request().await {
        Some(ShellRequest::Show { id, .. }) => id,
        other => panic!("expected show, got {other:?}"),
    }
}

/// Lets the client's tasks run until `phases` holds `count` entries.
async fn seen(phases: &StdMutex<Vec<MenuPhase>>, count: usize) {
    for _ in 0..1000 {
        if phases.lock().unwrap().len() >= count {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("phases seen: {:?}", phases.lock().unwrap());
}

async fn settle() {
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
}

fn fault(code: FaultCode) -> Fault {
    Fault::new(code)
}

#[test]
fn constants_match_the_design() {
    assert_eq!(BUILD_TIMEOUT, Duration::from_secs(10));
    assert_eq!(MAX_HOST_CRASHES, 3);
    assert_eq!(menu_host::PREPARED_TTL, Duration::from_secs(10));
}

#[tokio::test(start_paused = true)]
async fn host_starts_on_first_use_not_on_new() {
    let mut fake = Fake::new();
    settle().await;
    assert_eq!(fake.starts(), 0);
    let warm = fake.warm();
    let mut host = fake.host().await;
    let Some(ShellRequest::Warm { id, path }) = host.request().await else {
        panic!("expected warm");
    };
    assert_eq!(path, PATH);
    host.done(id, Ok(false)).await;
    assert_eq!(warm.await.unwrap(), Ok(()));
    assert_eq!(fake.starts(), 1);
    // The same host serves the next request.
    let prepare = {
        let client = Arc::clone(&fake.client);
        tokio::spawn(async move { client.prepare(9, vec![PATH.into()]).await })
    };
    let Some(ShellRequest::Prepare {
        id: second, key, ..
    }) = host.request().await
    else {
        panic!("expected prepare");
    };
    assert_eq!(key, 9);
    assert_ne!(second, id);
    host.done(second, Ok(false)).await;
    assert_eq!(prepare.await.unwrap(), Ok(()));
    assert_eq!(fake.starts(), 1);
}

#[tokio::test(start_paused = true)]
async fn show_calls_allow_set_foreground_before_writing_show() {
    let mut fake = Fake::new();
    let (show, _) = fake.show();
    let mut host = fake.host().await;
    let Some(ShellRequest::Show {
        id,
        key,
        parent,
        paths,
    }) = host.request().await
    else {
        panic!("expected show");
    };
    assert_eq!(
        (key, parent, paths),
        (Some(7), 0x1234, vec![PATH.to_string()])
    );
    assert_eq!(*fake.log.lock().unwrap(), ["allow(4242)", "queue(show)"]);
    host.done(id, Ok(true)).await;
    assert_eq!(show.await.unwrap(), Ok(true));
}

#[tokio::test(start_paused = true)]
async fn a_folder_background_menu_is_asked_for_and_answered_as_a_show() {
    let mut fake = Fake::new();
    let client = Arc::clone(&fake.client);
    let show =
        tokio::spawn(async move { client.show_background(0x1234, PATH.into(), |_| {}).await });
    let mut host = fake.host().await;
    let Some(ShellRequest::ShowBackground { id, parent, path }) = host.request().await else {
        panic!("expected show_background");
    };
    assert_eq!((parent, path.as_str()), (0x1234, PATH));
    assert_eq!(
        *fake.log.lock().unwrap(),
        ["allow(4242)", "queue(show_background)"]
    );
    host.done(id, Ok(true)).await;
    assert_eq!(show.await.unwrap(), Ok(true));
}

#[tokio::test(start_paused = true)]
async fn build_over_10s_kills_host_and_is_shell_host_unresponsive() {
    let mut fake = Fake::new();
    let (show, phases) = fake.show();
    let mut host = fake.host().await;
    let id = show_id(&mut host).await;
    host.phase(id, MenuPhase::Preparing).await;
    seen(&phases, 1).await;
    tokio::time::advance(BUILD_TIMEOUT + Duration::from_millis(1)).await;
    assert_eq!(
        show.await.unwrap(),
        Err(fault(FaultCode::ShellHostUnresponsive))
    );
    // The host was ended once: its stdin is closed.
    assert_eq!(host.request().await, None);
    assert_eq!(fake.starts(), 1);
    // Counted once, not again when its stdout ends.
    settle().await;
    assert_eq!(fake.client.crashes.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn tracking_has_no_timeout() {
    let mut fake = Fake::new();
    let (show, phases) = fake.show();
    let mut host = fake.host().await;
    let id = show_id(&mut host).await;
    host.phase(id, MenuPhase::Preparing).await;
    host.phase(id, MenuPhase::Tracking).await;
    seen(&phases, 2).await;
    tokio::time::advance(Duration::from_secs(60)).await;
    settle().await;
    assert!(!show.is_finished());
    host.done(id, Ok(false)).await;
    assert_eq!(show.await.unwrap(), Ok(false));
    assert_eq!(
        *phases.lock().unwrap(),
        [MenuPhase::Preparing, MenuPhase::Tracking]
    );
}

#[tokio::test(start_paused = true)]
async fn host_exit_after_tracking_is_shell_host_exited_and_next_show_respawns() {
    let mut fake = Fake::new();
    let (show, phases) = fake.show();
    let mut host = fake.host().await;
    let id = show_id(&mut host).await;
    host.phase(id, MenuPhase::Preparing).await;
    host.phase(id, MenuPhase::Tracking).await;
    seen(&phases, 2).await;
    drop(host);
    assert_eq!(show.await.unwrap(), Err(fault(FaultCode::ShellHostExited)));
    assert_eq!(fake.starts(), 1);
    let (show, _) = fake.show();
    let mut host = fake.host().await;
    let id = show_id(&mut host).await;
    assert_eq!(fake.starts(), 2);
    host.done(id, Ok(false)).await;
    assert_eq!(show.await.unwrap(), Ok(false));
}

#[tokio::test(start_paused = true)]
async fn host_exit_after_invoking_is_shell_command_interrupted() {
    let mut fake = Fake::new();
    let (show, phases) = fake.show();
    let mut host = fake.host().await;
    let id = show_id(&mut host).await;
    host.phase(id, MenuPhase::Preparing).await;
    host.phase(id, MenuPhase::Tracking).await;
    host.phase(id, MenuPhase::Invoking).await;
    seen(&phases, 3).await;
    // Invoking has no time limit either.
    tokio::time::advance(Duration::from_secs(60)).await;
    settle().await;
    assert!(!show.is_finished());
    drop(host);
    assert_eq!(
        show.await.unwrap(),
        Err(fault(FaultCode::ShellCommandInterrupted))
    );
}

#[tokio::test(start_paused = true)]
async fn three_crashes_stop_warm_and_prepare() {
    let mut fake = Fake::new();
    for crash in 1..=3 {
        let warm = fake.warm();
        let mut host = fake.host().await;
        assert!(matches!(
            host.request().await,
            Some(ShellRequest::Warm { .. })
        ));
        drop(host);
        let expected = if crash < 3 {
            FaultCode::ShellHostExited
        } else {
            FaultCode::ShellHostExitsRepeatedly
        };
        assert_eq!(warm.await.unwrap(), Err(fault(expected)));
        assert_eq!(fake.client.prebuild_allowed(), crash < 3);
    }
    assert_eq!(fake.starts(), 3);
    assert_eq!(fake.client.warm(PATH.into()).await, Ok(()));
    assert_eq!(fake.client.prepare(1, vec![PATH.into()]).await, Ok(()));
    assert_eq!(fake.starts(), 3);
    let (show, _) = fake.show();
    let mut host = fake.host().await;
    show_id(&mut host).await;
    assert_eq!(fake.starts(), 4);
    drop(host);
    assert_eq!(
        show.await.unwrap(),
        Err(fault(FaultCode::ShellHostExitsRepeatedly))
    );
}

#[tokio::test(start_paused = true)]
async fn second_show_while_showing_is_busy() {
    let mut fake = Fake::new();
    let (show, _) = fake.show();
    let mut host = fake.host().await;
    let id = show_id(&mut host).await;
    let (second, _) = fake.show();
    assert_eq!(second.await.unwrap(), Err(fault(FaultCode::Busy)));
    // warm and prepare yield to the show in flight as well.
    assert_eq!(
        fake.client.warm(PATH.into()).await,
        Err(fault(FaultCode::Busy))
    );
    assert_eq!(
        fake.client.prepare(1, vec![PATH.into()]).await,
        Err(fault(FaultCode::Busy))
    );
    host.done(id, Ok(false)).await;
    assert_eq!(show.await.unwrap(), Ok(false));
    assert_eq!(fake.starts(), 1);
}

#[tokio::test(start_paused = true)]
async fn selection_outside_1_to_128_is_rejected_without_spawning() {
    let fake = Fake::new();
    let client = &fake.client;
    let none = client.show(1, None, Vec::new(), |_| {}).await;
    assert_eq!(none, Err(fault(FaultCode::InvalidRequest)));
    let many = client.show(1, None, vec![PATH.into(); 129], |_| {}).await;
    assert_eq!(many, Err(fault(FaultCode::ResourceLimit)));
    assert_eq!(
        client.prepare(1, Vec::new()).await,
        Err(fault(FaultCode::InvalidRequest))
    );
    assert_eq!(
        client.prepare(1, vec![PATH.into(); 129]).await,
        Err(fault(FaultCode::ResourceLimit))
    );
    assert_eq!(
        client.warm(String::new()).await,
        Err(fault(FaultCode::InvalidRequest))
    );
    assert_eq!(fake.starts(), 0);
}

#[tokio::test(start_paused = true)]
async fn cancel_sends_cancel_for_the_show_in_flight() {
    let mut fake = Fake::new();
    // Nothing in flight: nothing to send, and no host is started.
    fake.client.cancel();
    assert_eq!(fake.starts(), 0);
    let (show, phases) = fake.show();
    let mut host = fake.host().await;
    let id = show_id(&mut host).await;
    host.phase(id, MenuPhase::Tracking).await;
    seen(&phases, 1).await;
    fake.client.cancel();
    assert_eq!(host.request().await, Some(ShellRequest::Cancel { id }));
    host.done(id, Ok(false)).await;
    assert_eq!(show.await.unwrap(), Ok(false));
}

#[tokio::test(start_paused = true)]
async fn host_faults_pass_through_and_stray_lines_are_ignored() {
    let mut fake = Fake::new();
    let warm = fake.warm();
    let mut host = fake.host().await;
    let Some(ShellRequest::Warm { id, .. }) = host.request().await else {
        panic!("expected warm");
    };
    // A malformed line and an event for no request in flight are skipped.
    let _ = host.output.write_all(b"not json\n").await;
    host.done(id + 100, Ok(true)).await;
    host.done(id, Err(fault(FaultCode::Busy))).await;
    assert_eq!(warm.await.unwrap(), Err(fault(FaultCode::Busy)));
    // Not a crash: the same host serves the next request.
    let warm = fake.warm();
    let Some(ShellRequest::Warm { id, .. }) = host.request().await else {
        panic!("expected warm");
    };
    host.done(id, Ok(false)).await;
    assert_eq!(warm.await.unwrap(), Ok(()));
    assert_eq!(fake.starts(), 1);
}

#[tokio::test(start_paused = true)]
async fn host_without_ready_in_5s_counts_as_an_exit() {
    let mut fake = Fake::new();
    let warm = fake.warm();
    // Keep the host's pipes open without saying Ready.
    let _silent = fake.hosts.recv().await.unwrap();
    tokio::time::advance(READY_TIMEOUT + Duration::from_millis(1)).await;
    assert_eq!(warm.await.unwrap(), Err(fault(FaultCode::ShellHostExited)));
    // The next request starts a new host.
    let warm = fake.warm();
    let mut host = fake.host().await;
    let Some(ShellRequest::Warm { id, .. }) = host.request().await else {
        panic!("expected warm");
    };
    host.done(id, Ok(false)).await;
    assert_eq!(warm.await.unwrap(), Ok(()));
    assert_eq!(fake.starts(), 2);
}

#[tokio::test(start_paused = true)]
async fn idle_host_exit_is_counted_and_the_next_request_respawns() {
    let mut fake = Fake::new();
    let warm = fake.warm();
    let mut host = fake.host().await;
    let Some(ShellRequest::Warm { id, .. }) = host.request().await else {
        panic!("expected warm");
    };
    host.done(id, Ok(false)).await;
    assert_eq!(warm.await.unwrap(), Ok(()));
    drop(host);
    settle().await;
    assert_eq!(fake.client.crashes.load(Ordering::SeqCst), 1);
    let warm = fake.warm();
    let mut host = fake.host().await;
    let Some(ShellRequest::Warm { id, .. }) = host.request().await else {
        panic!("expected warm");
    };
    host.done(id, Ok(false)).await;
    assert_eq!(warm.await.unwrap(), Ok(()));
    assert_eq!(fake.starts(), 2);
}

#[tokio::test(start_paused = true)]
async fn dropping_a_show_in_flight_cancels_its_menu() {
    let mut fake = Fake::new();
    let (show, phases) = fake.show();
    let mut host = fake.host().await;
    let id = show_id(&mut host).await;
    host.phase(id, MenuPhase::Tracking).await;
    seen(&phases, 1).await;
    show.abort();
    let _ = show.await;
    assert_eq!(host.request().await, Some(ShellRequest::Cancel { id }));
    host.done(id, Ok(false)).await;
    // The slot is free again and the same host serves the next show.
    let (show, _) = fake.show();
    let next = show_id(&mut host).await;
    host.done(next, Ok(true)).await;
    assert_eq!(show.await.unwrap(), Ok(true));
    assert_eq!(fake.starts(), 1);
}

#[test]
fn crash_count_does_not_wrap() {
    let crashes = AtomicU8::new(u8::MAX);
    count_crash(&crashes);
    assert_eq!(crashes.load(Ordering::SeqCst), u8::MAX);
}

#[tokio::test(start_paused = true)]
async fn exit_after_invoking_stays_interrupted_past_the_crash_limit() {
    let mut fake = Fake::new();
    for _ in 0..3 {
        let warm = fake.warm();
        drop(fake.host().await);
        assert!(warm.await.unwrap().is_err());
    }
    assert!(!fake.client.prebuild_allowed());
    let (show, phases) = fake.show();
    let mut host = fake.host().await;
    let id = show_id(&mut host).await;
    host.phase(id, MenuPhase::Tracking).await;
    host.phase(id, MenuPhase::Invoking).await;
    seen(&phases, 2).await;
    drop(host);
    assert_eq!(
        show.await.unwrap(),
        Err(fault(FaultCode::ShellCommandInterrupted))
    );
}

#[tokio::test(start_paused = true)]
async fn show_without_preparing_in_10s_is_unresponsive() {
    let mut fake = Fake::new();
    let (show, _) = fake.show();
    let mut host = fake.host().await;
    show_id(&mut host).await;
    // A host stuck in an earlier warm-up never says `Preparing`.
    tokio::time::advance(BUILD_TIMEOUT + Duration::from_millis(1)).await;
    // Bounded, so a missing deadline fails here instead of hanging.
    let result = tokio::time::timeout(Duration::from_secs(60), show)
        .await
        .expect("show returned");
    assert_eq!(
        result.unwrap(),
        Err(fault(FaultCode::ShellHostUnresponsive))
    );
    assert_eq!(host.request().await, None);
    settle().await;
    assert_eq!(fake.client.crashes.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn preparing_restarts_the_deadline() {
    let mut fake = Fake::new();
    let (show, phases) = fake.show();
    let mut host = fake.host().await;
    let id = show_id(&mut host).await;
    tokio::time::advance(Duration::from_secs(9)).await;
    host.phase(id, MenuPhase::Preparing).await;
    seen(&phases, 1).await;
    // 10 s + 1 ms after the request, 1 s + 1 ms after `Preparing`.
    tokio::time::advance(Duration::from_millis(1001)).await;
    settle().await;
    assert!(!show.is_finished());
    // 10 s + 1 ms after `Preparing`.
    tokio::time::advance(Duration::from_secs(9)).await;
    assert_eq!(
        show.await.unwrap(),
        Err(fault(FaultCode::ShellHostUnresponsive))
    );
}

#[tokio::test(start_paused = true)]
async fn end_host_returns_the_show_without_counting_a_crash() {
    let mut fake = Fake::new();
    let (show, phases) = fake.show();
    let mut host = fake.host().await;
    let id = show_id(&mut host).await;
    host.phase(id, MenuPhase::Tracking).await;
    seen(&phases, 1).await;
    fake.client.end_host().await;
    assert_eq!(show.await.unwrap(), Err(fault(FaultCode::ShellHostExited)));
    assert_eq!(host.request().await, None);
    settle().await;
    assert_eq!(fake.client.crashes.load(Ordering::SeqCst), 0);
    // Nothing running: nothing to end.
    fake.client.end_host().await;
    let (show, _) = fake.show();
    let mut host = fake.host().await;
    let id = show_id(&mut host).await;
    assert_eq!(fake.starts(), 2);
    host.done(id, Ok(false)).await;
    assert_eq!(show.await.unwrap(), Ok(false));
}

#[path = "shell_client_extension_tests.rs"]
mod extensions;
