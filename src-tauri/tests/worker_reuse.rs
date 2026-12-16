use projectpane_core::{
    domain::{FaultCode, Identity, ListingView, Reply},
    services::Broker,
};
use std::{
    fs,
    time::{Duration, Instant},
};
use tempfile::TempDir;

fn broker() -> Broker {
    Broker::with_park_grace(
        env!("CARGO_BIN_EXE_projectpane-read-worker").into(),
        Duration::from_secs(8),
        Duration::from_millis(300),
    )
}

fn identity(generation: u64) -> Identity {
    Identity {
        pane: 0,
        tab_id: "tab".into(),
        request_id: format!("request-{generation}"),
        generation,
    }
}

/// Folders `a` (`a1`, `a2`) and `b` (`b1`) in a new temporary folder.
fn fixture() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    for (folder, files) in [("a", &["a1", "a2"][..]), ("b", &["b1"][..])] {
        fs::create_dir(root.path().join(folder)).unwrap();
        for file in files {
            fs::write(root.path().join(folder).join(file), b"fixture").unwrap();
        }
    }
    root
}

fn path(root: &TempDir, name: &str) -> String {
    root.path().join(name).to_string_lossy().into_owned()
}

fn names(reply: &Reply) -> Vec<String> {
    let mut names: Vec<_> = reply.batch.entries.iter().map(|e| e.name.clone()).collect();
    names.sort();
    names
}

#[tokio::test]
async fn second_listing_in_the_same_pane_reuses_the_worker_process() {
    let root = fixture();
    let broker = broker();
    broker.start(identity(1), path(&root, "a")).await.unwrap();
    let first = broker.worker_pid(0).unwrap();
    let reply = broker.start(identity(2), path(&root, "b")).await.unwrap();
    assert_eq!(names(&reply), ["b1"]);
    assert_eq!(broker.worker_pid(0), Some(first));
    assert_eq!(broker.worker_counters(), (1, 1));
    broker.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancel_then_start_reuses_the_parked_worker() {
    let root = fixture();
    let broker = broker();
    let a = identity(1);
    broker.start(a.clone(), path(&root, "a")).await.unwrap();
    let first = broker.worker_pid(0).unwrap();
    broker.cancel(&a).await.unwrap();
    let reply = broker.start(identity(2), path(&root, "b")).await.unwrap();
    assert_eq!(names(&reply), ["b1"]);
    assert_eq!(broker.worker_pid(0), Some(first));
    broker.shutdown().await.unwrap();
}

#[tokio::test]
async fn parked_worker_exits_after_the_grace_period() {
    let root = fixture();
    let broker = broker();
    let a = identity(1);
    broker.start(a.clone(), path(&root, "a")).await.unwrap();
    broker.cancel(&a).await.unwrap();
    assert!(broker.worker_pid(0).is_some());
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(broker.worker_pid(0), None);
    broker.shutdown().await.unwrap();
}

#[tokio::test]
async fn busy_worker_is_replaced_not_reused() {
    let root = fixture();
    let broker = broker();
    broker.start(identity(1), path(&root, "a")).await.unwrap();
    let first = broker.worker_pid(0).unwrap();
    let hold = broker.hold_worker(0).await.unwrap();
    let reply = broker.start(identity(2), path(&root, "b")).await.unwrap();
    assert_ne!(broker.worker_pid(0), Some(first));
    assert_eq!(names(&reply), ["b1"]);
    drop(hold);
    broker.shutdown().await.unwrap();
}

#[tokio::test]
async fn stale_identity_cannot_read_after_rebind() {
    let root = fixture();
    let broker = broker();
    let (a, b) = (identity(1), identity(2));
    broker.start(a.clone(), path(&root, "a")).await.unwrap();
    broker.start(b.clone(), path(&root, "b")).await.unwrap();
    assert_eq!(
        broker.read(a, None).await.unwrap_err().code,
        FaultCode::StaleRequest
    );
    assert_eq!(names(&broker.read(b, Some(0)).await.unwrap()), ["b1"]);
    broker.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_reused_worker_reports_the_folder_it_opened() {
    let root = fixture();
    let broker = broker();
    let (a, b) = (identity(1), identity(2));
    broker.start(a.clone(), path(&root, "a")).await.unwrap();
    assert_eq!(broker.listing_path(&a).unwrap(), path(&root, "a"));
    broker.start(b.clone(), path(&root, "b")).await.unwrap();
    assert_eq!(broker.worker_counters(), (1, 1));
    assert_eq!(broker.listing_path(&b).unwrap(), path(&root, "b"));
    assert_eq!(
        broker.listing_path(&a).unwrap_err().code,
        FaultCode::StaleRequest
    );
    broker.shutdown().await.unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn reuse_after_worker_death_respawns_once() {
    let root = fixture();
    let broker = broker();
    broker.start(identity(1), path(&root, "a")).await.unwrap();
    let first = broker.worker_pid(0).unwrap();
    let killed = std::process::Command::new("taskkill")
        .args(["/PID", &first.to_string(), "/F"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(killed.success());
    let reply = broker.start(identity(2), path(&root, "b")).await.unwrap();
    assert_eq!(names(&reply), ["b1"]);
    assert!(broker.worker_pid(0).is_some_and(|pid| pid != first));
    assert_eq!(broker.worker_counters(), (0, 2));
    broker.shutdown().await.unwrap();
}

#[tokio::test]
async fn late_cancel_of_the_old_identity_does_not_stop_the_new_listing() {
    let root = fixture();
    let broker = broker();
    let (a, b) = (identity(1), identity(2));
    broker.start(a.clone(), path(&root, "a")).await.unwrap();
    broker.start(b.clone(), path(&root, "b")).await.unwrap();
    let pid = broker.worker_pid(0).unwrap();
    broker.cancel(&a).await.unwrap();
    assert_eq!(names(&broker.read(b, Some(0)).await.unwrap()), ["b1"]);
    assert_eq!(broker.worker_pid(0), Some(pid));
    broker.shutdown().await.unwrap();
}

#[tokio::test]
async fn open_failure_does_not_park_the_worker() {
    let root = fixture();
    let broker = broker();
    broker.start(identity(1), path(&root, "a")).await.unwrap();
    assert_eq!(
        broker
            .start(identity(2), path(&root, "missing"))
            .await
            .unwrap_err()
            .code,
        FaultCode::NotFound
    );
    assert_eq!(broker.worker_pid(0), None);
    let reply = broker.start(identity(3), path(&root, "b")).await.unwrap();
    assert_eq!(names(&reply), ["b1"]);
    broker.shutdown().await.unwrap();
}

#[tokio::test]
async fn listing_cancelled_while_loading_is_not_parked() {
    let root = fixture();
    let big = root.path().join("big");
    fs::create_dir(&big).unwrap();
    for index in 0..600 {
        fs::write(big.join(format!("file-{index}")), b"fixture").unwrap();
    }
    let broker = broker();
    let a = identity(1);
    let first = broker.start(a.clone(), path(&root, "big")).await.unwrap();
    assert!(!first.batch.complete);
    broker.cancel(&a).await.unwrap();
    assert_eq!(broker.worker_pid(0), None);
    broker.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "timing report; run once with --ignored --nocapture"]
async fn reuse_latency_report() {
    let root = fixture();
    let broker = broker();
    let mut previous = identity(1);
    broker
        .start(previous.clone(), path(&root, "a"))
        .await
        .unwrap();
    let mut timings = Vec::new();
    for generation in 2..22 {
        // The frontend cancels the departing listing before it starts the next one.
        broker.cancel(&previous).await.unwrap();
        let next = identity(generation);
        let folder = if generation % 2 == 0 { "b" } else { "a" };
        let started = Instant::now();
        broker
            .start_view(
                next.clone(),
                path(&root, folder),
                ListingView::default(),
                false,
            )
            .await
            .unwrap();
        timings.push(started.elapsed());
        previous = next;
    }
    timings.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let (reused, spawned) = broker.worker_counters();
    eprintln!(
        "reuse_latency_report: n={} median_ms={:.2} min_ms={:.2} max_ms={:.2} reused={reused} spawned={spawned}",
        timings.len(),
        ms((timings[9] + timings[10]) / 2),
        ms(timings[0]),
        ms(timings[timings.len() - 1]),
    );
    broker.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancel_reaches_a_listing_that_still_waits_for_the_worker_before_it() {
    let root = fixture();
    let broker = broker();
    broker.start(identity(1), path(&root, "a")).await.unwrap();
    // The worker before it is busy, so the next start first waits for it to end.
    let _hold = broker.hold_worker(0).await.unwrap();
    let next = identity(2);
    let (started, cancelled) = tokio::join!(
        biased;
        broker.start(next.clone(), path(&root, "b")),
        broker.cancel(&next),
    );
    cancelled.unwrap();
    assert_eq!(started.unwrap_err().code, FaultCode::Cancelled);
    assert_eq!(broker.worker_pid(0), None);
    // The pane is free for the next listing.
    let reply = broker.start(identity(3), path(&root, "b")).await.unwrap();
    assert_eq!(names(&reply), ["b1"]);
    broker.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancel_of_another_listing_leaves_a_waiting_one_alone() {
    let root = fixture();
    let broker = broker();
    broker.start(identity(1), path(&root, "a")).await.unwrap();
    let _hold = broker.hold_worker(0).await.unwrap();
    let other = Identity {
        request_id: "other".into(),
        ..identity(2)
    };
    let (started, cancelled) = tokio::join!(
        biased;
        broker.start(identity(2), path(&root, "b")),
        broker.cancel(&other),
    );
    cancelled.unwrap();
    assert_eq!(names(&started.unwrap()), ["b1"]);
    broker.shutdown().await.unwrap();
}
