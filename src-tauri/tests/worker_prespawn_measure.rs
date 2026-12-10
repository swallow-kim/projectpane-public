#![cfg(windows)]
//! Measurement, run by hand on a release build, behind the decision in
//! docs/architecture.md ("Read worker pre-spawn"):
//!
//! ```text
//! cargo test --release --locked --test worker_prespawn_measure -- --ignored --nocapture
//! ```
//!
//! It times a pane's first listing when the pane has no worker yet (the worker
//! is started for it) and when a worker is already waiting (what a pre-spawned
//! worker would give), and reads the memory of a waiting idle worker.

use projectpane_core::{domain::Identity, services::Broker};
use std::{
    process::Command,
    time::{Duration, Instant},
};

const ROUNDS: usize = 30;
const FILES: usize = 200;

fn identity(generation: u64) -> Identity {
    Identity {
        pane: 0,
        tab_id: "tab".into(),
        request_id: format!("request-{generation}"),
        generation,
    }
}

fn broker() -> Broker {
    Broker::with_park_grace(
        env!("CARGO_BIN_EXE_projectpane-read-worker").into(),
        Duration::from_secs(8),
        Duration::from_secs(60),
    )
}

fn summary(label: &str, mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    let median = samples[samples.len() / 2];
    let p90 = samples[samples.len() * 9 / 10];
    println!(
        "{label}: median {median:.2} ms, p90 {p90:.2} ms, min {:.2} ms, max {:.2} ms ({} rounds)",
        samples[0],
        samples[samples.len() - 1],
        samples.len()
    );
    median
}

/// (working set, private bytes) of `pid`, in bytes.
fn memory(pid: u32) -> (u64, u64) {
    let output = Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            &format!(
                "$p = Get-Process -Id {pid}; \"$($p.WorkingSet64) $($p.PrivateMemorySize64)\""
            ),
        ])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let mut values = text
        .split_whitespace()
        .map(|value| value.parse::<u64>().unwrap());
    (values.next().unwrap(), values.next().unwrap())
}

#[tokio::test]
#[ignore = "measurement; run by hand on a release build"]
async fn first_listing_with_and_without_a_waiting_worker() {
    let root = tempfile::tempdir().unwrap();
    for folder in ["a", "b"] {
        std::fs::create_dir(root.path().join(folder)).unwrap();
        for index in 0..FILES {
            std::fs::write(
                root.path().join(folder).join(format!("file-{index}.txt")),
                b"x",
            )
            .unwrap();
        }
    }
    let a = root.path().join("a").to_string_lossy().into_owned();
    let b = root.path().join("b").to_string_lossy().into_owned();
    // Warm the file cache and the executable image once.
    let warm = broker();
    warm.start(identity(1), a.clone()).await.unwrap();
    warm.shutdown().await.unwrap();

    let mut cold = Vec::new();
    let mut waiting = Vec::new();
    let mut idle = Vec::new();
    for round in 0..ROUNDS {
        // No worker yet: the first listing starts one.
        let fresh = broker();
        let started = Instant::now();
        fresh.start(identity(1), a.clone()).await.unwrap();
        cold.push(started.elapsed().as_secs_f64() * 1000.0);
        fresh.shutdown().await.unwrap();

        // A worker already waits for the pane: the listing goes to it.
        let ready = broker();
        let first = identity(1);
        ready.start(first.clone(), a.clone()).await.unwrap();
        ready.cancel(&first).await.unwrap();
        let pid = ready.worker_pid(0).unwrap();
        if round % 10 == 0 {
            // Let the idle worker settle before reading its memory.
            tokio::time::sleep(Duration::from_millis(500)).await;
            idle.push(memory(pid));
        }
        let started = Instant::now();
        ready.start(identity(2), b.clone()).await.unwrap();
        waiting.push(started.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(
            ready.worker_pid(0),
            Some(pid),
            "the waiting worker served it"
        );
        ready.shutdown().await.unwrap();
    }
    let cold = summary("first listing, worker started for it", cold);
    let waiting = summary("first listing, worker already waiting", waiting);
    println!("difference of medians: {:.2} ms", cold - waiting);
    for (working_set, private) in idle {
        println!(
            "idle waiting worker: working set {:.1} MB, private {:.1} MB",
            working_set as f64 / 1_048_576.0,
            private as f64 / 1_048_576.0
        );
    }
}
