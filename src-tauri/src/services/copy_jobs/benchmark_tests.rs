//! Explicit synthetic benchmark, never runs in the ordinary test suite.
use super::*;
use crate::platform::file_operations::{
    bench_fixture::{self as fixture_kit, Shape, SourceSet},
    phase_probe::{self, Phase},
};
use std::time::{Duration, Instant};

#[derive(Serialize)]
struct Measurement {
    run: usize,
    mode: &'static str,
    elapsed_ms: f64,
    journal_syncs: u64,
    files_verified: usize,
    outcome_records: u64,
    persisted_status: CopyStatus,
}

fn failure(error: impl std::fmt::Debug) -> String {
    format!("{error:?}")
}

fn payload(index: usize) -> Vec<u8> {
    format!("projectpane synthetic benchmark payload {index:06}\n")
        .repeat(4)
        .into_bytes()
}

fn completed(jobs: &CopyJobs, id: &str) -> Result<Snapshot, String> {
    let started = Instant::now();
    loop {
        let snapshot = jobs.snapshot(id).map_err(failure)?;
        if !snapshot.status.active() {
            return Ok(snapshot);
        }
        if started.elapsed() > Duration::from_secs(600) {
            let _ = jobs.cancel(id);
            return Err(format!(
                "benchmark timed out; cancellation requested for {id}"
            ));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn run_mode(
    fixture: &Path,
    source: &Path,
    count: usize,
    legacy: bool,
    run: usize,
) -> Result<Measurement, String> {
    let mode = if legacy { "legacy_sync" } else { "batched" };
    let target = fixture.join(format!("target-{run:02}-{mode}"));
    let data = fixture.join(format!("journal-{run:02}-{mode}"));
    fs::create_dir(&target).map_err(failure)?;
    let jobs = CopyJobs::open(&data, None).map_err(failure)?;
    jobs.legacy_sync.store(legacy, Ordering::Release);
    let capture = jobs.begin_capture().map_err(failure)?;
    jobs.append(
        &capture.id,
        vec![source.to_str().ok_or("source path is not UTF-8")?.into()],
    )
    .map_err(failure)?;
    jobs.seal(&capture.id).map_err(failure)?;
    let before_syncs = jobs.journal_syncs.load(Ordering::Acquire);
    let timer = Instant::now();
    let started = jobs
        .begin(BeginJob {
            capture_id: capture.id,
            destination: target.to_str().ok_or("target path is not UTF-8")?.into(),
            project_id: None,
            conflict_policy: ConflictPolicy::Fail,
            name: None,
        })
        .map_err(failure)?;
    let terminal = completed(&jobs, &started.id)?;
    let elapsed_ms = timer.elapsed().as_secs_f64() * 1000.0;
    let journal_syncs = jobs
        .journal_syncs
        .load(Ordering::Acquire)
        .checked_sub(before_syncs)
        .ok_or("journal sync counter regressed")?;
    if terminal.status != CopyStatus::Succeeded
        || !terminal.journal_saved
        || terminal.failure.is_some()
        || terminal.roots_total != 1
        || terminal.roots_completed != 1
        || terminal.counts.changed != count as u64 + 2
        || terminal.counts.failed != 0
        || terminal.counts.unknown != 0
        || terminal.counts.skipped != 0
    {
        return Err(format!("{mode}: invalid terminal snapshot {terminal:?}"));
    }

    // Verify outside the timer. Both runs use the exact same source directory.
    let copied = target.join("source");
    for index in 0..count {
        let name = format!("item-{index:06}.txt");
        let expected = payload(index);
        if fs::read(source.join(&name)).map_err(failure)? != expected {
            return Err(format!("{mode}: source changed: {name}"));
        }
        if fs::read(copied.join(&name)).map_err(failure)? != expected {
            return Err(format!("{mode}: copied bytes differ: {name}"));
        }
    }
    for directory in [source, copied.as_path()] {
        let entries = fs::read_dir(directory)
            .map_err(failure)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failure)?;
        if entries.len() != count {
            return Err(format!("{mode}: unexpected entry count at {directory:?}"));
        }
    }

    // The worker publishes its durable terminal state just before dropping its
    // Arc. Wait for that release, then prove a new service sees the same result.
    let release = Instant::now();
    while Arc::strong_count(&jobs) != 1 {
        if release.elapsed() > Duration::from_secs(5) {
            return Err(format!("{mode}: terminal worker did not release its lease"));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    drop(jobs);
    let reopened = CopyJobs::open(&data, None).map_err(failure)?;
    let persisted = reopened.snapshot(&started.id).map_err(failure)?;
    if persisted.status != terminal.status
        || persisted.counts != terminal.counts
        || persisted.outcome_count != terminal.outcome_count
        || !persisted.journal_saved
    {
        return Err(format!("{mode}: reopened snapshot differs: {persisted:?}"));
    }
    let mut offset = 0;
    let mut records = 0u64;
    loop {
        let page = reopened
            .outcomes(&started.id, offset, 128)
            .map_err(failure)?;
        if page.failure.is_some() || (!page.done && page.next_offset <= offset) {
            return Err(format!("{mode}: incomplete journal outcome page"));
        }
        records += page.items.len() as u64;
        offset = page.next_offset;
        if page.done {
            break;
        }
    }
    if records != terminal.outcome_count {
        return Err(format!("{mode}: durable outcome count differs"));
    }
    Ok(Measurement {
        run,
        mode,
        elapsed_ms,
        journal_syncs,
        files_verified: count,
        outcome_records: records,
        persisted_status: persisted.status,
    })
}

#[test]
#[ignore = "requires explicit PROJECTPANE_COPY_BENCH_ROOT synthetic storage base"]
fn journal_phase_fusion_benchmark() {
    let base = PathBuf::from(std::env::var_os("PROJECTPANE_COPY_BENCH_ROOT").expect(
        "set PROJECTPANE_COPY_BENCH_ROOT to an existing absolute target/journal storage base",
    ));
    let source_base = std::env::var_os("PROJECTPANE_COPY_BENCH_SOURCE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| base.clone());
    for path in [&base, &source_base] {
        assert!(
            path.is_absolute() && path.is_dir(),
            "benchmark bases must already exist and be absolute"
        );
    }
    let count = std::env::var("PROJECTPANE_COPY_BENCH_COUNT")
        .map(|value| {
            value
                .parse::<usize>()
                .expect("benchmark count must be an integer")
        })
        .unwrap_or(128)
        .clamp(1, 4096);
    let run_count = std::env::var("PROJECTPANE_COPY_BENCH_RUNS")
        .map(|value| {
            value
                .parse::<usize>()
                .expect("benchmark runs must be an integer")
        })
        .unwrap_or(6)
        .clamp(2, 6);
    let fixture = tempfile::Builder::new()
        .prefix("projectpane-journal-benchmark-target-")
        .tempdir_in(&base)
        .expect("create unique synthetic target/journal fixture");
    let source_fixture = tempfile::Builder::new()
        .prefix("projectpane-journal-benchmark-source-")
        .tempdir_in(&source_base)
        .expect("create unique synthetic source fixture");
    let result = (|| -> Result<serde_json::Value, String> {
        let source = source_fixture.path().join("source");
        fs::create_dir(&source).map_err(failure)?;
        for index in 0..count {
            fs::write(source.join(format!("item-{index:06}.txt")), payload(index))
                .map_err(failure)?;
        }
        let sequence = [true, false, false, true, true, false];
        let mut measurements = Vec::with_capacity(run_count);
        for (run, legacy) in sequence.into_iter().take(run_count).enumerate() {
            measurements.push(run_mode(fixture.path(), &source, count, legacy, run + 1)?);
        }
        let legacy: Vec<_> = measurements
            .iter()
            .filter(|m| m.mode == "legacy_sync")
            .collect();
        let batched: Vec<_> = measurements
            .iter()
            .filter(|m| m.mode == "batched")
            .collect();
        if batched
            .iter()
            .any(|b| legacy.iter().any(|l| b.journal_syncs >= l.journal_syncs))
        {
            return Err("expected fewer writer syncs for every batched run".into());
        }
        let legacy_ms: f64 = legacy.iter().map(|m| m.elapsed_ms).sum();
        let batched_ms: f64 = batched.iter().map(|m| m.elapsed_ms).sum();
        let legacy_syncs: u64 = legacy.iter().map(|m| m.journal_syncs).sum();
        let batched_syncs: u64 = batched.iter().map(|m| m.journal_syncs).sum();
        let legacy_mean = legacy_ms / legacy.len() as f64;
        let batched_mean = batched_ms / batched.len() as f64;
        let legacy_mean_syncs = legacy_syncs as f64 / legacy.len() as f64;
        let batched_mean_syncs = batched_syncs as f64 / batched.len() as f64;
        Ok(serde_json::json!({
            "schema": 2,
            "benchmark": "copy_job_journal_phase_fusion",
            "source_storage_base": source_base,
            "target_and_journal_storage_base": base,
            "files_per_run": count,
            "order": measurements.iter().map(|m| m.mode).collect::<Vec<_>>(),
            "same_source": true,
            "fresh_target_and_journal_per_run": true,
            "cold_cache_controlled": false,
            "cache_caveat": "same source reused; OS/storage caches are not flushed; alternating modes reduces but does not eliminate order effects",
            "timing_scope": "begin through durable terminal; capture setup and byte/recovery verification excluded",
            "sync_scope": "job log writer only",
            "measurements": measurements,
            "totals": {
                "legacy_sync": {"runs": legacy.len(), "elapsed_ms": legacy_ms, "mean_elapsed_ms": legacy_mean, "journal_syncs": legacy_syncs},
                "batched": {"runs": batched.len(), "elapsed_ms": batched_ms, "mean_elapsed_ms": batched_mean, "journal_syncs": batched_syncs}
            },
            "observed_mean_speedup": legacy_mean / batched_mean.max(0.000_001),
            "mean_sync_reduction_percent": 100.0 * (1.0 - batched_mean_syncs / legacy_mean_syncs),
        }))
    })();
    match result {
        Ok(report) => println!("{report}"),
        Err(error) => {
            let preserved_target = fixture.keep();
            let preserved_source = source_fixture.keep();
            panic!(
                "benchmark failed: {error}; preserved source fixture: {preserved_source:?}; preserved target/journal fixture: {preserved_target:?}"
            );
        }
    }
}

/// One measured P0 copy job.
#[derive(Serialize)]
struct P0Run {
    run: usize,
    elapsed_ms: f64,
    journal_syncs: u64,
    files_verified: usize,
    sha256: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    phases: Option<serde_json::Value>,
}

const P0_SEED: u64 = 0x5030_2026_1206_0600;

/// Groups the recorder's phases into the brief's (a)-(e) and keeps each
/// phase's own count and time.
fn p0_phases(totals: &[phase_probe::Total], elapsed_ms: f64) -> serde_json::Value {
    let ms = |phase: Phase| {
        totals
            .iter()
            .find(|total| total.phase == phase)
            .map_or(0.0, |total| total.nanos as f64 / 1e6)
    };
    let per_item = [
        Phase::Enumerate,
        Phase::CaptureChild,
        Phase::OpenSource,
        Phase::TargetProbe,
        Phase::InspectBasic,
        Phase::StreamCapture,
        Phase::CreateTarget,
        Phase::NamedStreamCopy,
        Phase::StreamVerify,
        Phase::ApplyBasic,
    ];
    let a = ms(Phase::IntentSync);
    let b = ms(Phase::ResultSync) + ms(Phase::FinishSync);
    let c = ms(Phase::DataCopy) + ms(Phase::TargetFlush);
    let d: f64 = per_item.iter().map(|&phase| ms(phase)).sum();
    let e = elapsed_ms - a - b - c - d;
    let percent = |value: f64| 100.0 * value / elapsed_ms.max(f64::MIN_POSITIVE);
    serde_json::json!({
        "groups_ms": {
            "a_intent_sync": a,
            "b_result_and_finish_sync": b,
            "c_data_copy_and_target_flush": c,
            "d_per_item_metadata": d,
            "e_rest": e,
        },
        "groups_percent": {
            "a_intent_sync": percent(a),
            "b_result_and_finish_sync": percent(b),
            "c_data_copy_and_target_flush": percent(c),
            "d_per_item_metadata": percent(d),
            "e_rest": percent(e),
        },
        "e_known_ms": {
            "journal_append": ms(Phase::JournalAppend),
            "publish": ms(Phase::Publish),
            "unattributed": e - ms(Phase::JournalAppend) - ms(Phase::Publish),
        },
        "phases": totals
            .iter()
            .map(|total| serde_json::json!({
                "phase": format!("{:?}", total.phase),
                "calls": total.calls,
                "ms": total.nanos as f64 / 1e6,
                "percent": percent(total.nanos as f64 / 1e6),
                "container": total.phase == Phase::EntryTotal,
            }))
            .collect::<Vec<_>>(),
    })
}

fn p0_settled(jobs: &CopyJobs, id: &str) -> Result<Snapshot, String> {
    let started = Instant::now();
    loop {
        let snapshot = jobs.snapshot(id).map_err(failure)?;
        if !snapshot.status.active() {
            return Ok(snapshot);
        }
        if started.elapsed() > Duration::from_secs(1800) {
            let _ = jobs.cancel(id);
            return Err(format!(
                "benchmark timed out; cancellation requested for {id}"
            ));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn p0_run(
    set: &SourceSet,
    target_base: &Path,
    journal_base: &Path,
    run: usize,
    phases: bool,
    batch: Option<(usize, Duration)>,
) -> Result<P0Run, String> {
    let target = target_base.join(format!("target-{run:02}"));
    let data = journal_base.join(format!("journal-{run:02}"));
    fs::create_dir(&target).map_err(failure)?;
    let jobs = CopyJobs::open(&data, None).map_err(failure)?;
    *jobs.intent_batch.lock().map_err(failure)? = batch;
    let capture = jobs.begin_capture().map_err(failure)?;
    jobs.append(
        &capture.id,
        vec![set.root.to_str().ok_or("source path is not UTF-8")?.into()],
    )
    .map_err(failure)?;
    jobs.seal(&capture.id).map_err(failure)?;
    let destination = target
        .to_str()
        .ok_or("target path is not UTF-8")?
        .to_owned();
    fixture_kit::settle();
    let session = phases.then(phase_probe::Session::start);
    let timer = Instant::now();
    let started = jobs
        .begin(BeginJob {
            capture_id: capture.id,
            destination,
            project_id: None,
            conflict_policy: ConflictPolicy::Fail,
            name: None,
        })
        .map_err(failure)?;
    let terminal = p0_settled(&jobs, &started.id)?;
    let elapsed_ms = timer.elapsed().as_secs_f64() * 1000.0;
    let totals = session.map(phase_probe::Session::finish);
    let folders = set.folders.len() as u64 + 1;
    if terminal.status != CopyStatus::Succeeded
        || !terminal.journal_saved
        || terminal.failure.is_some()
        || terminal.counts.changed != set.files.len() as u64 + 2 * folders
        || terminal.counts.failed != 0
        || terminal.counts.unknown != 0
        || terminal.counts.skipped != 0
    {
        return Err(format!("invalid terminal snapshot {terminal:?}"));
    }
    // Verify outside the timer: every target file against its source SHA-256.
    let files_verified = fixture_kit::verify_tree(set, &target.join("source"))?;
    let release = Instant::now();
    while Arc::strong_count(&jobs) != 1 {
        if release.elapsed() > Duration::from_secs(5) {
            return Err("terminal worker did not release its lease".into());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let journal_syncs = jobs.journal_syncs.load(Ordering::Acquire);
    drop(jobs);
    let reopened = CopyJobs::open(&data, None).map_err(failure)?;
    let persisted = reopened.snapshot(&started.id).map_err(failure)?;
    if persisted.status != terminal.status
        || persisted.counts != terminal.counts
        || persisted.outcome_count != terminal.outcome_count
        || !persisted.journal_saved
    {
        return Err(format!("reopened snapshot differs: {persisted:?}"));
    }
    Ok(P0Run {
        run,
        elapsed_ms,
        journal_syncs,
        files_verified,
        sha256: "PASS",
        phases: totals.map(|totals| p0_phases(&totals, elapsed_ms)),
    })
}

/// P0 baseline, phase split and batched-intent experiment for one set. Run by
/// hand, one invocation per set:
/// - `PROJECTPANE_COPY_BENCH_ROOT`: existing target base (fresh child per run)
/// - `PROJECTPANE_COPY_BENCH_SOURCE_ROOT`: existing source base (default: target base)
/// - `PROJECTPANE_COPY_BENCH_JOURNAL_ROOT`: local journal base (default: target base)
/// - `PROJECTPANE_COPY_BENCH_COUNT` (600), `_SIZE` bytes (4096), `_SHAPE` (`flat`/`tree`), `_RUNS` (3)
/// - `PROJECTPANE_COPY_BENCH_PHASES=1`: record the test-only phase split
/// - `PROJECTPANE_COPY_BENCH_INTENT_BATCH=<intents>:<ms>`: test-only batched intents
#[test]
#[ignore = "requires explicit PROJECTPANE_COPY_BENCH_ROOT synthetic storage base"]
fn copy_job_p0_benchmark() {
    let base = fixture_kit::env_base("PROJECTPANE_COPY_BENCH_ROOT")
        .expect("set PROJECTPANE_COPY_BENCH_ROOT to an existing absolute target base");
    let source_base =
        fixture_kit::env_base("PROJECTPANE_COPY_BENCH_SOURCE_ROOT").unwrap_or_else(|| base.clone());
    let journal_base = fixture_kit::env_base("PROJECTPANE_COPY_BENCH_JOURNAL_ROOT")
        .unwrap_or_else(|| base.clone());
    let count =
        fixture_kit::env_number("PROJECTPANE_COPY_BENCH_COUNT", 600).clamp(1, 4096) as usize;
    let size = fixture_kit::env_number("PROJECTPANE_COPY_BENCH_SIZE", 4096);
    let runs = fixture_kit::env_number("PROJECTPANE_COPY_BENCH_RUNS", 3).clamp(1, 9) as usize;
    let shape = Shape::from_env(
        std::env::var("PROJECTPANE_COPY_BENCH_SHAPE")
            .ok()
            .as_deref(),
    );
    let phases = std::env::var("PROJECTPANE_COPY_BENCH_PHASES").is_ok_and(|value| value == "1");
    let batch = std::env::var("PROJECTPANE_COPY_BENCH_INTENT_BATCH")
        .ok()
        .map(|value| {
            let (intents, ms) = value
                .split_once(':')
                .expect("PROJECTPANE_COPY_BENCH_INTENT_BATCH is <intents>:<ms>");
            (
                intents.parse::<usize>().expect("batch intents").max(1),
                Duration::from_millis(ms.parse().expect("batch milliseconds")),
            )
        });
    let target_fixture = tempfile::Builder::new()
        .prefix("pp-p0-target-")
        .tempdir_in(&base)
        .expect("create target fixture");
    let journal_fixture = tempfile::Builder::new()
        .prefix("pp-p0-journal-")
        .tempdir_in(&journal_base)
        .expect("create journal fixture");
    let source_fixture = tempfile::Builder::new()
        .prefix("pp-p0-source-")
        .tempdir_in(&source_base)
        .expect("create source fixture");
    let result = (|| -> Result<serde_json::Value, String> {
        let set = fixture_kit::create_source(source_fixture.path(), shape, count, size, P0_SEED)
            .map_err(failure)?;
        let mut measured = Vec::with_capacity(runs);
        for run in 1..=runs {
            measured.push(p0_run(
                &set,
                target_fixture.path(),
                journal_fixture.path(),
                run,
                phases,
                batch,
            )?);
        }
        let elapsed: Vec<f64> = measured.iter().map(|m| m.elapsed_ms).collect();
        let median_ms = fixture_kit::median(&elapsed);
        Ok(serde_json::json!({
            "schema": 1,
            "benchmark": "copy_job_p0",
            "shape": shape.name(),
            "files": count,
            "folders_below_root": set.folders.len(),
            "file_bytes": size,
            "total_bytes": set.bytes,
            "source_base": fixture_kit::redact(&source_base),
            "target_base": fixture_kit::redact(&base),
            "journal_base": fixture_kit::redact(&journal_base),
            "phases_recorded": phases,
            "settle_ms_before_each_run": fixture_kit::env_number("PROJECTPANE_COPY_BENCH_SETTLE_MS", 0),
            "intent_batch": batch.map(|(intents, interval)| serde_json::json!({
                "intents": intents,
                "interval_ms": interval.as_millis() as u64,
            })),
            "timing_scope": "begin through durable terminal snapshot; fixture creation, SHA-256 verification and journal reopen excluded",
            "cache_caveat": "source written and hashed just before the runs, so it is in the OS cache; target and journal are fresh per run",
            "runs": measured,
            "median_elapsed_ms": median_ms,
            "median_ms_per_file": median_ms / count as f64,
            "all_sha256_pass": true,
        }))
    })();
    match result {
        Ok(report) => println!("P0-JSON {report}"),
        Err(error) => {
            let target = target_fixture.keep();
            let journal = journal_fixture.keep();
            let source = source_fixture.keep();
            panic!(
                "P0 benchmark failed: {error}; preserved fixtures: {source:?}, {target:?}, {journal:?}"
            );
        }
    }
}
