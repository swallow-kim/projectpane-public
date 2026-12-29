//! Extension items: listing them, leaving out one that hangs or crashes, and
//! running one.
use super::*;
use crate::domain::ExtensionItem;

const ZIP: &str = "{AAAAAAAA-0000-0000-0000-000000000001}";
const COMPARE: &str = "{AAAAAAAA-0000-0000-0000-000000000002}";
const THIRD: &str = "{AAAAAAAA-0000-0000-0000-000000000003}";

fn target() -> ExtensionTarget {
    ExtensionTarget::Items {
        paths: vec![PATH.into()],
    }
}

fn item(label: &str) -> ExtensionItem {
    ExtensionItem {
        label: label.into(),
        command: Some(1),
        disabled: false,
        children: Vec::new(),
    }
}

/// What the app gets for the extension `class` with one item `label`.
fn listed(class: &str, label: &str) -> ProgramItems {
    ProgramItems {
        program: format!("ext:{class}"),
        class: class.into(),
        items: vec![item(label)],
    }
}

type Listing = JoinHandle<Result<Vec<ProgramItems>, Fault>>;

impl Fake {
    fn list(&self, classes: &[&str]) -> Listing {
        let client = Arc::clone(&self.client);
        let classes = classes
            .iter()
            .map(|&class| ProgramClass {
                program: format!("ext:{class}"),
                class: class.into(),
            })
            .collect();
        tokio::spawn(async move { client.list_extensions(target(), classes).await })
    }

    fn run(&self) -> (JoinHandle<Result<bool, Fault>>, Phases) {
        let client = Arc::clone(&self.client);
        let phases = Arc::new(StdMutex::new(Vec::new()));
        let seen = Arc::clone(&phases);
        let task = tokio::spawn(async move {
            client
                .run_extension(
                    0x1234,
                    target(),
                    ZIP.into(),
                    1,
                    "Zip".into(),
                    move |phase| seen.lock().unwrap().push(phase),
                )
                .await
        });
        (task, phases)
    }

    fn crashes(&self) -> u8 {
        self.client.crashes.load(Ordering::SeqCst)
    }
}

impl FakeHost {
    /// The next request, which lists `classes`; returns its id.
    async fn listing(&mut self, classes: &[&str]) -> u64 {
        match self.request().await {
            Some(ShellRequest::ListExtensions {
                id, classes: asked, ..
            }) => {
                assert_eq!(asked, classes);
                id
            }
            other => panic!("expected list_extensions, got {other:?}"),
        }
    }

    async fn reading(&mut self, id: u64, class: &str) {
        let class = class.into();
        self.send(&ShellEvent::Reading { id, class }).await;
    }

    /// Reads `class` and answers with the items called `labels`.
    async fn read(&mut self, id: u64, class: &str, labels: &[&str]) {
        self.reading(id, class).await;
        let items = labels.iter().map(|label| item(label)).collect();
        let class = class.into();
        self.send(&ShellEvent::Items { id, class, items }).await;
    }
}

/// Lets `time` pass once every task has seen what was sent before.
async fn pass(time: Duration) {
    settle().await;
    tokio::time::advance(time).await;
    settle().await;
}

#[tokio::test(start_paused = true)]
async fn extensions_without_items_are_not_listed() {
    let mut fake = Fake::new();
    let list = fake.list(&[ZIP, COMPARE]);
    let mut host = fake.host().await;
    let id = host.listing(&[ZIP, COMPARE]).await;
    host.read(id, ZIP, &[]).await;
    host.read(id, COMPARE, &["Compare"]).await;
    host.done(id, Ok(false)).await;
    assert_eq!(list.await.unwrap(), Ok(vec![listed(COMPARE, "Compare")]));
    // Nothing to ask: no request.
    assert_eq!(fake.list(&[]).await.unwrap(), Ok(vec![]));
    assert_eq!(
        *fake.log.lock().unwrap(),
        ["queue(list_extensions)".to_owned()]
    );
}

#[tokio::test(start_paused = true)]
async fn a_silent_extension_is_left_out_and_the_rest_are_listed() {
    let mut fake = Fake::new();
    let list = fake.list(&[ZIP, COMPARE, THIRD]);
    let mut host = fake.host().await;
    let id = host.listing(&[ZIP, COMPARE, THIRD]).await;
    host.read(id, ZIP, &["Zip"]).await;
    host.reading(id, COMPARE).await;
    pass(READ_TIMEOUT - Duration::from_millis(1)).await;
    assert_eq!(fake.starts(), 1);
    pass(Duration::from_millis(2)).await;
    assert_eq!(host.request().await, None);
    // A new host reads what is left.
    let mut host = fake.host().await;
    let id = host.listing(&[THIRD]).await;
    host.read(id, THIRD, &["Third"]).await;
    host.done(id, Ok(false)).await;
    assert_eq!(
        list.await.unwrap(),
        Ok(vec![listed(ZIP, "Zip"), listed(THIRD, "Third")])
    );
    // It is not asked again.
    let list = fake.list(&[COMPARE, ZIP]);
    let id = host.listing(&[ZIP]).await;
    host.done(id, Ok(false)).await;
    assert_eq!(list.await.unwrap(), Ok(vec![]));
    assert_eq!(fake.crashes(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_crashing_extension_does_not_count_against_the_windows_menu() {
    let mut fake = Fake::new();
    let list = fake.list(&[ZIP, COMPARE, THIRD]);
    for left in [&[ZIP, COMPARE, THIRD][..], &[COMPARE, THIRD], &[THIRD]] {
        let mut host = fake.host().await;
        let id = host.listing(left).await;
        host.reading(id, left[0]).await;
        drop(host);
    }
    assert_eq!(list.await.unwrap(), Ok(vec![]));
    assert_eq!(fake.starts(), 3);
    assert_eq!(fake.crashes(), 0);
    assert!(fake.client.prebuild_allowed());
    // Between two extensions it is the host that failed.
    let list = fake.list(&["{AAAAAAAA-0000-0000-0000-000000000004}"]);
    let mut host = fake.host().await;
    host.request().await;
    drop(host);
    assert_eq!(list.await.unwrap(), Err(fault(FaultCode::ShellHostExited)));
    assert_eq!(fake.crashes(), 1);
}

#[tokio::test(start_paused = true)]
async fn listing_waits_for_an_earlier_prepare() {
    let mut fake = Fake::new();
    let list = fake.list(&[ZIP, COMPARE]);
    let mut host = fake.host().await;
    let id = host.listing(&[ZIP, COMPARE]).await;
    // Before the first and between two extensions a Windows menu is built.
    pass(READ_TIMEOUT * 2).await;
    host.read(id, ZIP, &["Zip"]).await;
    pass(READ_TIMEOUT * 2).await;
    assert!(!list.is_finished());
    host.read(id, COMPARE, &["Compare"]).await;
    host.done(id, Ok(false)).await;
    assert_eq!(
        list.await.unwrap(),
        Ok(vec![listed(ZIP, "Zip"), listed(COMPARE, "Compare")])
    );
    assert_eq!(fake.starts(), 1);

    // A host that never gets to it is stuck in the menu it builds.
    let list = fake.list(&[ZIP]);
    host.listing(&[ZIP]).await;
    pass(BUILD_TIMEOUT + Duration::from_millis(1)).await;
    assert_eq!(
        list.await.unwrap(),
        Err(fault(FaultCode::ShellHostUnresponsive))
    );
    assert_eq!(fake.crashes(), 1);
}

#[tokio::test(start_paused = true)]
async fn listing_does_not_disturb_an_open_windows_menu() {
    let mut fake = Fake::new();
    let list = fake.list(&[ZIP, COMPARE]);
    let mut host = fake.host().await;
    let id = host.listing(&[ZIP, COMPARE]).await;
    host.read(id, ZIP, &["Zip"]).await;
    let (show, phases) = fake.show();
    let menu = show_id(&mut host).await;
    host.phase(menu, MenuPhase::Tracking).await;
    seen(&phases, 1).await;
    // The open menu keeps the host from the second extension.
    pass(BUILD_TIMEOUT + Duration::from_millis(1)).await;
    assert_eq!(list.await.unwrap(), Ok(vec![listed(ZIP, "Zip")]));
    assert_eq!(
        fake.list(&[ZIP]).await.unwrap(),
        Err(fault(FaultCode::Busy))
    );
    host.done(menu, Ok(true)).await;
    assert_eq!(show.await.unwrap(), Ok(true));
    assert_eq!(fake.starts(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_windows_menu_asked_for_while_an_extension_hangs_is_shown_by_a_new_host() {
    let mut fake = Fake::new();
    let list = fake.list(&[ZIP]);
    let mut host = fake.host().await;
    let id = host.listing(&[ZIP]).await;
    host.reading(id, ZIP).await;
    let (show, phases) = fake.show();
    let menu = show_id(&mut host).await;
    pass(READ_TIMEOUT + Duration::from_millis(1)).await;
    assert_eq!(list.await.unwrap(), Ok(vec![]));
    let mut host = fake.host().await;
    assert_eq!(show_id(&mut host).await, menu);
    host.phase(menu, MenuPhase::Tracking).await;
    seen(&phases, 1).await;
    host.done(menu, Ok(true)).await;
    assert_eq!(show.await.unwrap(), Ok(true));
    // The new host may take the foreground too.
    let allow = format!("allow({PID})");
    assert_eq!(
        *fake.log.lock().unwrap(),
        [
            "queue(list_extensions)",
            &allow,
            "queue(show)",
            &allow,
            "queue(show)"
        ]
    );
    assert_eq!(fake.crashes(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_windows_menu_cancelled_while_an_extension_hangs_is_not_shown() {
    let mut fake = Fake::new();
    let list = fake.list(&[ZIP]);
    let mut host = fake.host().await;
    let id = host.listing(&[ZIP]).await;
    host.reading(id, ZIP).await;
    let (show, phases) = fake.show();
    show_id(&mut host).await;
    fake.client.cancel();
    pass(READ_TIMEOUT + Duration::from_millis(1)).await;
    assert_eq!(list.await.unwrap(), Ok(vec![]));
    if let Ok(mut host) = fake.hosts.try_recv() {
        host.send(&ShellEvent::Ready { pid: PID }).await;
    }
    assert_eq!(show.await.unwrap(), Ok(false));
    assert!(phases.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn another_listing_survives_an_extension_that_crashes() {
    let mut fake = Fake::new();
    let first = fake.list(&[ZIP]);
    let mut host = fake.host().await;
    let id = host.listing(&[ZIP]).await;
    let second = fake.list(&[ZIP, COMPARE]);
    host.listing(&[ZIP, COMPARE]).await;
    host.reading(id, ZIP).await;
    drop(host);
    let mut host = fake.host().await;
    let id = host.listing(&[COMPARE]).await;
    host.read(id, COMPARE, &["Compare"]).await;
    host.done(id, Ok(false)).await;
    assert_eq!(first.await.unwrap(), Ok(vec![]));
    assert_eq!(second.await.unwrap(), Ok(vec![listed(COMPARE, "Compare")]));
}

#[tokio::test(start_paused = true)]
async fn a_chosen_item_runs_like_a_menu_command() {
    let mut fake = Fake::new();
    let (run, phases) = fake.run();
    let mut host = fake.host().await;
    let Some(ShellRequest::RunExtension {
        id,
        class,
        command,
        label,
        ..
    }) = host.request().await
    else {
        panic!("expected run_extension");
    };
    assert_eq!((&*class, command, &*label), (ZIP, 1, "Zip"));
    // The host may put the program it starts in front.
    assert_eq!(
        *fake.log.lock().unwrap(),
        [format!("allow({PID})"), "queue(run_extension)".into()]
    );
    // Only one command or Windows menu at a time.
    let (show, _) = fake.show();
    assert_eq!(show.await.unwrap(), Err(fault(FaultCode::Busy)));
    host.reading(id, ZIP).await;
    host.phase(id, MenuPhase::Invoking).await;
    seen(&phases, 1).await;
    // A command may ask something first, for as long as it likes.
    pass(Duration::from_secs(60)).await;
    host.done(id, Ok(true)).await;
    assert_eq!(run.await.unwrap(), Ok(true));
}

#[tokio::test(start_paused = true)]
async fn a_host_lost_while_running_reports_an_interrupted_command() {
    let mut fake = Fake::new();
    let (run, phases) = fake.run();
    let mut host = fake.host().await;
    let Some(ShellRequest::RunExtension { id, .. }) = host.request().await else {
        panic!("expected run_extension");
    };
    host.reading(id, ZIP).await;
    host.phase(id, MenuPhase::Invoking).await;
    seen(&phases, 1).await;
    drop(host);
    assert_eq!(
        run.await.unwrap(),
        Err(fault(FaultCode::ShellCommandInterrupted))
    );
    settle().await;
    assert_eq!(fake.crashes(), 0);
}

#[tokio::test(start_paused = true)]
async fn an_extension_that_hangs_before_its_command_is_left_out() {
    let mut fake = Fake::new();
    let (run, _) = fake.run();
    let mut host = fake.host().await;
    let Some(ShellRequest::RunExtension { id, .. }) = host.request().await else {
        panic!("expected run_extension");
    };
    host.reading(id, ZIP).await;
    pass(READ_TIMEOUT + Duration::from_millis(1)).await;
    assert_eq!(
        run.await.unwrap(),
        Err(fault(FaultCode::ShellHostUnresponsive))
    );
    assert_eq!(fake.crashes(), 0);
    assert_eq!(fake.list(&[ZIP]).await.unwrap(), Ok(vec![]));
}
