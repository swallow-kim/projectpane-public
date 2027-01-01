use super::*;
use crate::platform::file_operations::{HR_CANCELLED, copy_root};
use std::{
    io::Write,
    os::windows::fs::OpenOptionsExt,
    time::{Duration, Instant},
};
pub(super) fn fixture() -> (tempfile::TempDir, Arc<CopyJobs>, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let target = temp.path().join("target");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    let jobs = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    (temp, jobs, source, target)
}
pub(super) fn wait(jobs: &CopyJobs, id: &str) -> Snapshot {
    let start = Instant::now();
    loop {
        let snapshot = jobs.snapshot(id).unwrap();
        if !snapshot.status.active() {
            return snapshot;
        }
        assert!(start.elapsed() < Duration::from_secs(180));
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn copy_1025_roots_with_bounded_capture_pages_and_reopen() {
    let (temp, jobs, source, target) = fixture();
    let mut paths = Vec::new();
    for n in 0..1025 {
        let path = source.join(format!("item-{n}.txt"));
        fs::write(&path, b"owned synthetic bytes").unwrap();
        paths.push(path.to_str().unwrap().to_owned());
    }
    let capture = jobs.begin_capture().unwrap();
    for chunk in paths.chunks(128) {
        jobs.append(&capture.id, chunk.to_vec()).unwrap();
    }
    assert_eq!(jobs.seal(&capture.id).unwrap().count, 1025);
    let started = jobs
        .begin(BeginJob {
            capture_id: capture.id.clone(),
            destination: target.to_str().unwrap().into(),
            project_id: None,
            conflict_policy: ConflictPolicy::Fail,
            name: None,
        })
        .unwrap();
    jobs.discard_capture(&capture.id).unwrap();
    let complete = wait(&jobs, &started.id);
    assert_eq!(
        complete.status,
        CopyStatus::Succeeded,
        "{:?}",
        complete.failure
    );
    assert_eq!(complete.counts.changed, 1025);
    let mut offset = 0;
    let mut count = 0;
    loop {
        let page = jobs
            .outcomes(&started.id, offset, 128, OutcomeFilter::All)
            .unwrap();
        assert!(page.items.len() <= 128);
        assert!(page.next_offset > offset || page.done);
        offset = page.next_offset;
        count += page.items.len();
        if page.done {
            break;
        }
    }
    assert_eq!(count, 1025);
    assert_eq!(
        fs::read(target.join("item-1024.txt")).unwrap(),
        b"owned synthetic bytes"
    );
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    assert_eq!(reopened.snapshot(&started.id).unwrap().counts.changed, 1025);
}
/// A folder job's records from several workers interleave; the reader accepts
/// them on reopen and agrees with the live snapshot.
#[test]
fn folder_job_with_workers_reopens_with_the_same_counts() {
    let (temp, jobs, source, target) = fixture();
    let tree = source.join("tree");
    for folder in 0..3 {
        let folder = tree.join(format!("sub-{folder}"));
        fs::create_dir_all(&folder).unwrap();
        for n in 0..40 {
            fs::write(folder.join(format!("{n}.txt")), b"owned synthetic bytes").unwrap();
        }
    }
    fs::write(source.join("loose.txt"), b"loose").unwrap();
    let capture = jobs.begin_capture().unwrap();
    let roots = [tree.clone(), source.join("loose.txt")];
    jobs.append(
        &capture.id,
        roots
            .iter()
            .map(|root| root.to_str().unwrap().to_owned())
            .collect(),
    )
    .unwrap();
    jobs.seal(&capture.id).unwrap();
    let started = jobs
        .begin(BeginJob {
            capture_id: capture.id.clone(),
            destination: target.to_str().unwrap().into(),
            project_id: None,
            conflict_policy: ConflictPolicy::Fail,
            name: None,
        })
        .unwrap();
    jobs.discard_capture(&capture.id).unwrap();
    let complete = wait(&jobs, &started.id);
    assert_eq!(
        complete.status,
        CopyStatus::Succeeded,
        "{:?}",
        complete.failure
    );
    // Four folders, each created and finalized, 120 files and one root file.
    assert_eq!(complete.counts.changed, 4 * 2 + 120 + 1);
    assert_eq!(complete.roots_completed, 2);
    assert_eq!(
        fs::read(target.join("tree").join("sub-2").join("39.txt")).unwrap(),
        b"owned synthetic bytes"
    );
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let replayed = reopened.snapshot(&started.id).unwrap();
    assert_eq!(replayed.status, CopyStatus::Succeeded);
    assert_eq!(replayed.counts.changed, complete.counts.changed);
    assert_eq!(replayed.roots_completed, 2);
}
#[test]
fn capture_lifecycle_releases_more_than_32_tokens() {
    let (_temp, jobs, source, _) = fixture();
    let path = source.join("one");
    fs::write(&path, b"test").unwrap();
    for _ in 0..40 {
        let capture = jobs.begin_capture().unwrap();
        jobs.append(&capture.id, vec![path.to_str().unwrap().into()])
            .unwrap();
        jobs.seal(&capture.id).unwrap();
        jobs.discard_capture(&capture.id).unwrap();
    }
}
/// Each of them is looked at on its disk, and that can take long.
#[test]
fn nothing_more_is_exported_once_nobody_wants_it() {
    let (_temp, jobs, source, _) = fixture();
    let make = |name: &str| {
        let path = source.join(name);
        fs::write(&path, b"test").unwrap();
        path.to_str().unwrap().into()
    };
    let capture = jobs.begin_capture().unwrap();
    let paths = ["one", "two", "three"].map(make);
    jobs.append(&capture.id, paths.into()).unwrap();
    jobs.seal(&capture.id).unwrap();

    let asked = std::cell::Cell::new(0);
    let export = |most| {
        asked.set(0);
        jobs.export_paths(&capture.id, || {
            asked.set(asked.get() + 1);
            match asked.get() > most {
                true => Err(Fault::new(FaultCode::Cancelled)),
                false => Ok(()),
            }
        })
    };

    assert_eq!(export(3).unwrap().len(), 3);
    assert_eq!(export(1), Err(Fault::new(FaultCode::Cancelled)));
    assert_eq!(asked.get(), 2);
}
#[test]
fn recovery_reports_unmatched_intent_without_replaying() {
    let (temp, jobs, source, target) = fixture();
    let path = source.join("one");
    fs::write(&path, b"test").unwrap();
    let id = "synthetic-interrupted".to_owned();
    let header = Header {
        schema: 1,
        id: id.clone(),
        capture: Capture {
            id: "synthetic-capture".into(),
            count: 1,
            sealed: true,
        },
        destination: Some(capture_source(target.to_str().unwrap()).unwrap()),
        project_id: None,
        conflict_policy: ConflictPolicy::Fail,
        name: None,
        delete: None,
    };
    let mut head = open_file(&jobs.directory.join(format!("{id}.header")), true).unwrap();
    write_record(&mut head, &header).unwrap();
    drop(head);
    let mut journal = open_file(&jobs.directory.join(format!("{id}.journal")), true).unwrap();
    write_record(
        &mut journal,
        &Event::Intent {
            source: path.to_str().unwrap().into(),
            destination: target.join("one").to_str().unwrap().into(),
        },
    )
    .unwrap();
    drop(journal);
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let snapshot = reopened.snapshot(&id).unwrap();
    assert_eq!(snapshot.status, CopyStatus::InterruptedUnknown);
    assert_eq!(snapshot.counts.unknown, 1);
    let page = reopened.outcomes(&id, 0, 128, OutcomeFilter::All).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].status, ItemStatus::Unknown);
    assert!(page.done);
    assert!(!target.join("one").exists());
}
#[test]
fn corrupt_terminal_page_fails_instead_of_looping() {
    let (_temp, jobs, _source, target) = fixture();
    let header = Header {
        schema: 1,
        id: "torn".into(),
        capture: Capture {
            id: "capture".into(),
            count: 1,
            sealed: true,
        },
        destination: Some(capture_source(target.to_str().unwrap()).unwrap()),
        project_id: None,
        conflict_policy: ConflictPolicy::Fail,
        name: None,
        delete: None,
    };
    let mut journal = open_file(&jobs.directory.join("torn.journal"), true).unwrap();
    journal.write_all(b"{\"event\":").unwrap();
    drop(journal);
    assert!(!recover(&jobs.directory, &header).unwrap().journal_saved);
    let page = read_page(&jobs.directory, "torn", 0, 128, true).unwrap();
    assert!(page.done && page.failure.is_some());
}
#[test]
fn no_mutation_after_closed_and_invalid_capture_chunks() {
    let (_temp, jobs, source, _) = fixture();
    let capture = jobs.begin_capture().unwrap();
    assert!(
        jobs.append(&capture.id, vec![source.to_str().unwrap().into(); 129])
            .is_err()
    );
    jobs.close(true).unwrap();
    assert!(
        jobs.append(&capture.id, vec![source.to_str().unwrap().into()])
            .is_err()
    );
    assert!(jobs.begin_capture().is_err());
    jobs.keep_open().unwrap();
    assert!(jobs.begin_capture().is_ok());
}
#[test]
fn result_pages_are_bounded_by_bytes_as_well_as_items() {
    let (_temp, jobs, _source, _target) = fixture();
    let mut file = open_file(&jobs.directory.join("large-results.journal"), true).unwrap();
    for n in 0..8 {
        write_record(
            &mut file,
            &Event::Outcome {
                item: ItemOutcome {
                    source: format!("C:\\{}-{n}", "s".repeat(30000)),
                    destination: Some(format!("D:\\{}-{n}", "d".repeat(30000))),
                    status: ItemStatus::Changed,
                    hresult: 0,
                },
            },
        )
        .unwrap();
    }
    drop(file);
    let mut count = 0;
    let mut offset = 0;
    loop {
        let page = read_page(&jobs.directory, "large-results", offset, 128, true).unwrap();
        assert!(serde_json::to_vec(&page).unwrap().len() < 256 * 1024);
        assert!(page.next_offset > offset || page.done);
        count += page.items.len();
        offset = page.next_offset;
        if page.done {
            break;
        }
    }
    assert_eq!(count, 8);
}
#[test]
fn persisted_header_rejects_trailing_data() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("header");
    fs::write(
        &path,
        b"{\"id\":\"test\",\"count\":1,\"sealed\":true}\n{}\n",
    )
    .unwrap();
    assert!(read_one::<Capture>(&path).is_err());
}

#[test]
fn torn_header_is_diagnostic_not_a_global_copy_blocker() {
    let (temp, jobs, _, _) = fixture();
    fs::write(jobs.directory.join("torn-header.header"), b"{").unwrap();
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let diagnostic = reopened.snapshot("torn-header").unwrap();
    assert_eq!(diagnostic.status, CopyStatus::InterruptedUnknown);
    assert!(!diagnostic.journal_saved);
    assert!(diagnostic.failure.is_some());
    assert!(reopened.begin_capture().is_ok());
}
#[test]
fn torn_outcome_preserves_valid_prefix_and_pending_unknown() {
    let (_temp, jobs, _, _) = fixture();
    let mut file = open_file(&jobs.directory.join("partial.journal"), true).unwrap();
    write_record(
        &mut file,
        &Event::Outcome {
            item: ItemOutcome {
                source: "C:\\a".into(),
                destination: Some("D:\\a".into()),
                status: ItemStatus::Changed,
                hresult: 0,
            },
        },
    )
    .unwrap();
    write_record(
        &mut file,
        &Event::Intent {
            source: "C:\\b".into(),
            destination: "D:\\b".into(),
        },
    )
    .unwrap();
    file.write_all(b"{bad").unwrap();
    drop(file);
    let page = read_page(&jobs.directory, "partial", 0, 128, true).unwrap();
    assert!(page.done && page.failure.is_some());
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].status, ItemStatus::Changed);
    assert_eq!(page.items[1].status, ItemStatus::Unknown);
    // The item limit lands exactly on the rejected record: still a failure.
    let page = read_page(&jobs.directory, "partial", 0, 2, true).unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.done && page.failure.is_some());
}
#[test]
fn resolved_long_paths_are_spooled_in_byte_bounded_chunks() {
    let (_temp, jobs, mut source, _) = fixture();
    for n in 0..14 {
        source = source.join(format!("{n}-{}", "long-folder-".repeat(5)));
    }
    fs::create_dir_all(&source).unwrap();
    let mut paths = Vec::new();
    for n in 0..128 {
        let path = source.join(format!("file-{n}.txt"));
        fs::write(&path, b"synthetic").unwrap();
        paths.push(path.to_str().unwrap().to_owned());
    }
    assert!(paths.iter().map(String::len).sum::<usize>() > 65536);
    let capture = jobs.begin_capture().unwrap();
    assert_eq!(jobs.append_bounded(&capture.id, paths).unwrap().count, 128);
    jobs.discard_capture(&capture.id).unwrap();
}
#[test]
fn active_pages_exclude_staged_outcomes_and_failure_prefix_keeps_unknown() {
    let (_temp, jobs, _source, target) = fixture();
    let id = "watermark";
    let header = Header {
        schema: 1,
        id: id.into(),
        capture: Capture {
            id: "capture".into(),
            count: 2,
            sealed: true,
        },
        destination: Some(capture_source(target.to_str().unwrap()).unwrap()),
        project_id: None,
        conflict_policy: ConflictPolicy::Fail,
        name: None,
        delete: None,
    };
    let mut file = open_file(&jobs.directory.join("watermark.journal"), true).unwrap();
    let mut log = writer::JobLog::new(&mut file, false).unwrap();
    log.intent("source-a", "target-a").unwrap();
    let first = log.durable_end();
    log.result(&Event::Outcome {
        item: ItemOutcome {
            source: "source-a".into(),
            destination: Some("target-a".into()),
            status: ItemStatus::Changed,
            hresult: 0,
        },
    })
    .unwrap();
    let page = read_page_until(
        &jobs.directory,
        id,
        0,
        128,
        None,
        Some(first),
        OutcomeFilter::All,
    )
    .unwrap();
    assert!(page.items.is_empty() && !page.done);
    assert_eq!(page.next_offset, first);
    log.intent("source-b", "target-b").unwrap();
    let committed = log.durable_end();
    log.result(&Event::Outcome {
        item: ItemOutcome {
            source: "source-b".into(),
            destination: Some("target-b".into()),
            status: ItemStatus::Changed,
            hresult: 0,
        },
    })
    .unwrap();
    let active = read_page_until(
        &jobs.directory,
        id,
        0,
        128,
        None,
        Some(committed),
        OutcomeFilter::All,
    )
    .unwrap();
    assert_eq!(active.items.len(), 1);
    assert_eq!(active.items[0].source, "source-a");
    let evidence = replay(&jobs.directory, &header, Some(committed)).unwrap().1;
    let terminal = read_page_until(
        &jobs.directory,
        id,
        0,
        128,
        Some(&evidence),
        Some(committed),
        OutcomeFilter::All,
    )
    .unwrap();
    assert!(terminal.done);
    assert_eq!(terminal.items.len(), 2);
    assert_eq!(terminal.items[1].status, ItemStatus::Unknown);
    let recovered = recover_until(&jobs.directory, &header, Some(committed)).unwrap();
    assert_eq!(recovered.counts.changed, 1);
    assert_eq!(recovered.counts.unknown, 1);
    assert_eq!(recovered.roots_completed, 0);
}
#[test]
fn finished_cannot_claim_success_for_failed_or_incomplete_evidence() {
    let (_temp, jobs, _source, target) = fixture();
    let header = Header {
        schema: 1,
        id: "contradiction".into(),
        capture: Capture {
            id: "capture".into(),
            count: 1,
            sealed: true,
        },
        destination: Some(capture_source(target.to_str().unwrap()).unwrap()),
        project_id: None,
        conflict_policy: ConflictPolicy::Fail,
        name: None,
        delete: None,
    };
    let mut file = open_file(&jobs.directory.join("contradiction.journal"), true).unwrap();
    write_record(
        &mut file,
        &Event::Outcome {
            item: ItemOutcome {
                source: "source".into(),
                destination: None,
                status: ItemStatus::Failed,
                hresult: i32::MIN,
            },
        },
    )
    .unwrap();
    write_record(&mut file, &Event::RootDone).unwrap();
    let mut claimed = initial(&header);
    claimed.status = CopyStatus::Succeeded;
    claimed.counts.failed = 1;
    claimed.outcome_count = 1;
    claimed.roots_completed = 1;
    write_record(&mut file, &Event::Finished { snapshot: claimed }).unwrap();
    drop(file);
    let recovered = recover(&jobs.directory, &header).unwrap();
    assert_eq!(recovered.status, CopyStatus::InterruptedUnknown);
    assert!(!recovered.journal_saved);
    assert_eq!(recovered.counts.failed, 1);
}

#[test]
fn unsafe_numeric_header_is_isolated_before_listing() {
    let (temp, jobs, _, target) = fixture();
    let header = Header {
        schema: 1,
        id: "bad-count".into(),
        capture: Capture {
            id: "capture".into(),
            count: 9_007_199_254_740_992,
            sealed: true,
        },
        destination: Some(capture_source(target.to_str().unwrap()).unwrap()),
        project_id: None,
        conflict_policy: ConflictPolicy::Fail,
        name: None,
        delete: None,
    };
    publish_header(&jobs.directory, &header).unwrap();
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let value = reopened.snapshot("bad-count").unwrap();
    assert_eq!(value.roots_total, 0);
    assert_eq!(value.status, CopyStatus::InterruptedUnknown);
    assert!(!value.journal_saved);
    assert!(reopened.begin_capture().is_ok());
}
fn schema_2_header(id: &str, capture: &str, count: u64, target: &Path) -> Header {
    Header {
        schema: 2,
        id: id.into(),
        capture: Capture {
            id: capture.into(),
            count,
            sealed: true,
        },
        destination: Some(capture_source(target.to_str().unwrap()).unwrap()),
        project_id: None,
        conflict_policy: ConflictPolicy::Fail,
        name: None,
        delete: None,
    }
}
/// An intent destination built exactly as `copy_root` builds a root target.
fn destination(header: &Header, leaf: &str) -> String {
    Path::new(&header.destination.as_ref().unwrap().path)
        .join(leaf)
        .to_str()
        .unwrap()
        .to_owned()
}
fn write_job(directory: &Path, header: &Header, events: &[Event]) {
    let mut head = open_file(&directory.join(format!("{}.header", header.id)), true).unwrap();
    write_record(&mut head, header).unwrap();
    let mut journal = open_file(&directory.join(format!("{}.journal", header.id)), true).unwrap();
    for event in events {
        write_record(&mut journal, event).unwrap();
    }
}
fn intent(source: &str, destination: &str) -> Event {
    Event::Intent {
        source: source.into(),
        destination: destination.into(),
    }
}
fn outcome(source: &str, destination: Option<&str>, status: ItemStatus) -> Event {
    Event::Outcome {
        item: ItemOutcome {
            source: source.into(),
            destination: destination.map(Into::into),
            status,
            hresult: 0,
        },
    }
}
fn statuses(items: &[ItemOutcome]) -> Vec<(ItemStatus, Option<&str>)> {
    items
        .iter()
        .map(|item| (item.status, item.destination.as_deref()))
        .collect()
}
#[test]
fn several_pending_intents_recover_as_unknown_in_intent_order() {
    let (temp, jobs, source, target) = fixture();
    let header = schema_2_header("several", "capture", 1, &target);
    let [a, b, c] = ["a", "b", "c"].map(|leaf| destination(&header, leaf));
    let [sa, sb, sc] = ["a", "b", "c"].map(|leaf| source.join(leaf).to_str().unwrap().to_owned());
    write_job(
        &jobs.directory,
        &header,
        &[
            intent(&sa, &a),
            intent(&sb, &b),
            intent(&sc, &c),
            outcome(&sb, Some(&b), ItemStatus::Changed),
        ],
    );
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let snapshot = reopened.snapshot("several").unwrap();
    assert_eq!(snapshot.status, CopyStatus::InterruptedUnknown);
    assert_eq!(
        snapshot.counts,
        Counts {
            changed: 1,
            unknown: 2,
            ..Counts::default()
        }
    );
    assert_eq!(snapshot.outcome_count, 3);
    assert!(snapshot.journal_saved);
    let page = reopened
        .outcomes("several", 0, 128, OutcomeFilter::All)
        .unwrap();
    assert_eq!(
        statuses(&page.items),
        [
            (ItemStatus::Unknown, Some(a.as_str())),
            (ItemStatus::Unknown, Some(c.as_str())),
            (ItemStatus::Changed, Some(b.as_str())),
        ]
    );
    assert!(page.done && page.failure.is_none());
    for path in [&a, &b, &c] {
        assert!(!Path::new(path).exists());
    }
}
#[test]
fn outcome_for_an_unknown_pair_is_rejected() {
    let (temp, jobs, source, target) = fixture();
    let header = schema_2_header("unpaired", "capture", 1, &target);
    let a = destination(&header, "a");
    let x = destination(&header, "x");
    let sa = source.join("a").to_str().unwrap().to_owned();
    let sx = source.join("x").to_str().unwrap().to_owned();
    write_job(
        &jobs.directory,
        &header,
        &[intent(&sa, &a), outcome(&sx, Some(&x), ItemStatus::Changed)],
    );
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let snapshot = reopened.snapshot("unpaired").unwrap();
    assert!(!snapshot.journal_saved);
    assert_eq!(snapshot.counts.unknown, 1);
    let page = reopened
        .outcomes("unpaired", 0, 128, OutcomeFilter::All)
        .unwrap();
    assert_eq!(
        statuses(&page.items),
        [(ItemStatus::Unknown, Some(a.as_str()))]
    );
    assert!(page.done && page.failure.is_some());
    let page = reopened
        .outcomes("unpaired", 0, 1, OutcomeFilter::All)
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(page.done && page.failure.is_some());
}
#[test]
fn intent_less_skip_and_failure_are_accepted_while_others_are_pending() {
    let (temp, jobs, source, target) = fixture();
    let header = schema_2_header("intent-less", "capture", 1, &target);
    let a = destination(&header, "a");
    let x = destination(&header, "x");
    let [sa, sx, sy] = ["a", "x", "y"].map(|leaf| source.join(leaf).to_str().unwrap().to_owned());
    write_job(
        &jobs.directory,
        &header,
        &[
            intent(&sa, &a),
            outcome(&sx, Some(&x), ItemStatus::Skipped),
            outcome(&sy, None, ItemStatus::Failed),
            outcome(&sa, Some(&a), ItemStatus::Changed),
        ],
    );
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let snapshot = reopened.snapshot("intent-less").unwrap();
    assert!(snapshot.journal_saved);
    assert_eq!(
        snapshot.counts,
        Counts {
            changed: 1,
            skipped: 1,
            failed: 1,
            unknown: 0,
        }
    );
}
/// Under skip-existing a name collision at create records `Skipped` for an
/// intent that is already durable; the reader pairs it like any outcome, so
/// the root's RootDone that follows is accepted.
#[test]
fn a_skipped_outcome_resolves_its_pending_intent() {
    let (temp, jobs, source, target) = fixture();
    let header = schema_2_header("skipped-at-create", "capture", 1, &target);
    let a = destination(&header, "a");
    let sa = source.join("a").to_str().unwrap().to_owned();
    write_job(
        &jobs.directory,
        &header,
        &[
            intent(&sa, &a),
            outcome(&sa, Some(&a), ItemStatus::Skipped),
            Event::RootDone,
        ],
    );
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let snapshot = reopened.snapshot("skipped-at-create").unwrap();
    assert!(snapshot.journal_saved);
    assert_eq!(snapshot.roots_completed, 1);
    assert_eq!(
        snapshot.counts,
        Counts {
            skipped: 1,
            ..Counts::default()
        }
    );
}
#[test]
fn duplicate_pending_destination_is_corrupt() {
    let (temp, jobs, source, target) = fixture();
    let header = schema_2_header("duplicate", "capture", 1, &target);
    let shared = destination(&header, "T");
    let [s1, s2] = ["s1", "s2"].map(|leaf| source.join(leaf).to_str().unwrap().to_owned());
    write_job(
        &jobs.directory,
        &header,
        &[intent(&s1, &shared), intent(&s2, &shared)],
    );
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let snapshot = reopened.snapshot("duplicate").unwrap();
    assert!(!snapshot.journal_saved);
    assert_eq!(snapshot.counts.unknown, 1);
}
#[test]
fn root_done_with_a_pending_intent_of_that_root_is_corrupt() {
    let (temp, jobs, source, target) = fixture();
    let roots = ["r0", "r1"].map(|leaf| {
        let path = source.join(leaf);
        fs::write(&path, b"root").unwrap();
        path.to_str().unwrap().to_owned()
    });
    let capture = jobs.begin_capture().unwrap();
    jobs.append(&capture.id, roots.to_vec()).unwrap();
    assert_eq!(jobs.seal(&capture.id).unwrap().count, 2);
    let other_root = schema_2_header("other-root", &capture.id, 2, &target);
    let [t0, t1] = ["r0", "r1"].map(|leaf| destination(&other_root, leaf));
    write_job(
        &jobs.directory,
        &other_root,
        &[
            intent(&roots[1], &t1),
            intent(&roots[0], &t0),
            outcome(&roots[0], Some(&t0), ItemStatus::Changed),
            Event::RootDone,
        ],
    );
    let same_root = schema_2_header("same-root", &capture.id, 2, &target);
    write_job(
        &jobs.directory,
        &same_root,
        &[intent(&roots[0], &t0), Event::RootDone],
    );
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let accepted = reopened.snapshot("other-root").unwrap();
    assert!(accepted.journal_saved);
    assert_eq!(accepted.roots_completed, 1);
    assert_eq!(accepted.counts.unknown, 1);
    assert!(!reopened.snapshot("same-root").unwrap().journal_saved);
}
#[test]
fn schema_1_journals_still_read() {
    let (temp, jobs, source, target) = fixture();
    let mut header = schema_2_header("legacy", "capture", 1, &target);
    header.schema = 1;
    let a = destination(&header, "a");
    let sa = source.join("a").to_str().unwrap().to_owned();
    let mut head = open_file(&jobs.directory.join("legacy.header"), true).unwrap();
    write_record(&mut head, &header).unwrap();
    drop(head);
    let mut file = open_file(&jobs.directory.join("legacy.journal"), true).unwrap();
    let mut log = writer::JobLog::new(&mut file, false).unwrap();
    log.intent(&sa, &a).unwrap();
    log.result(&outcome(&sa, Some(&a), ItemStatus::Changed))
        .unwrap();
    log.result(&Event::RootDone).unwrap();
    let mut finished = initial(&header);
    finished.status = CopyStatus::Succeeded;
    finished.counts.changed = 1;
    finished.outcome_count = 1;
    finished.roots_completed = 1;
    log.finish(&finished).unwrap();
    drop(file);
    let mut future = header.clone();
    future.schema = 3;
    future.id = "future".into();
    let mut head = open_file(&jobs.directory.join("future.header"), true).unwrap();
    write_record(&mut head, &future).unwrap();
    drop(head);
    fs::copy(
        jobs.directory.join("legacy.journal"),
        jobs.directory.join("future.journal"),
    )
    .unwrap();
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let snapshot = reopened.snapshot("legacy").unwrap();
    assert_eq!(snapshot.status, CopyStatus::Succeeded);
    assert!(snapshot.journal_saved);
    let page = reopened
        .outcomes("legacy", 0, 128, OutcomeFilter::All)
        .unwrap();
    assert_eq!(
        statuses(&page.items),
        [(ItemStatus::Changed, Some(a.as_str()))]
    );
    assert!(page.done);
    let damaged = reopened.snapshot("future").unwrap();
    assert!(!damaged.journal_saved);
    assert!(damaged.failure.is_some());
    let page = reopened
        .outcomes("future", 0, 128, OutcomeFilter::All)
        .unwrap();
    assert_eq!(
        statuses(&page.items),
        [(ItemStatus::Changed, Some(a.as_str()))]
    );
    assert!(page.done && page.failure.is_none());
}
#[test]
fn new_jobs_write_header_schema_2() {
    let (_temp, jobs, source, target) = fixture();
    let path = source.join("one");
    fs::write(&path, b"one file").unwrap();
    let capture = jobs.begin_capture().unwrap();
    jobs.append(&capture.id, vec![path.to_str().unwrap().into()])
        .unwrap();
    jobs.seal(&capture.id).unwrap();
    let started = jobs
        .begin(BeginJob {
            capture_id: capture.id.clone(),
            destination: target.to_str().unwrap().into(),
            project_id: None,
            conflict_policy: ConflictPolicy::Fail,
            name: None,
        })
        .unwrap();
    wait(&jobs, &started.id);
    let header: Header = read_one(&jobs.directory.join(format!("{}.header", started.id))).unwrap();
    assert_eq!(header.schema, 2);
}
#[test]
fn active_pages_never_move_back_with_several_pending() {
    let (_temp, jobs, _source, _target) = fixture();
    let id = "never-back";
    let mut file = open_file(&jobs.directory.join(format!("{id}.journal")), true).unwrap();
    let mut log = writer::JobLog::new(&mut file, true).unwrap();
    log.intent("source-a", "target-a").unwrap();
    log.intent("source-b", "target-b").unwrap();
    log.result(&outcome("source-b", Some("target-b"), ItemStatus::Changed))
        .unwrap();
    log.intent("source-c", "target-c").unwrap();
    let durable = log.durable_end();
    let page = read_page_until(
        &jobs.directory,
        id,
        0,
        128,
        None,
        Some(durable),
        OutcomeFilter::All,
    )
    .unwrap();
    assert_eq!(
        statuses(&page.items),
        [(ItemStatus::Changed, Some("target-b"))]
    );
    assert_eq!(page.next_offset, durable);
    assert!(!page.done);
    log.result(&outcome("source-a", Some("target-a"), ItemStatus::Changed))
        .unwrap();
    let later = read_page_until(
        &jobs.directory,
        id,
        page.next_offset,
        128,
        None,
        Some(log.durable_end()),
        OutcomeFilter::All,
    )
    .unwrap();
    assert_eq!(
        statuses(&later.items),
        [(ItemStatus::Changed, Some("target-a"))]
    );
    assert!(later.next_offset > page.next_offset);
}
#[test]
fn terminal_pages_show_each_unknown_once_across_page_boundaries() {
    let (temp, jobs, source, target) = fixture();
    let header = schema_2_header("boundaries", "capture", 1, &target);
    let [a, b, c] = ["a", "b", "c"].map(|leaf| destination(&header, leaf));
    let [sa, sb, sc] = ["a", "b", "c"].map(|leaf| source.join(leaf).to_str().unwrap().to_owned());
    write_job(
        &jobs.directory,
        &header,
        &[
            intent(&sa, &a),
            intent(&sb, &b),
            outcome(&sb, Some(&b), ItemStatus::Changed),
            intent(&sc, &c),
        ],
    );
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let mut offset = 0;
    let mut seen = Vec::new();
    loop {
        let page = reopened
            .outcomes("boundaries", offset, 1, OutcomeFilter::All)
            .unwrap();
        assert!(page.next_offset > offset);
        offset = page.next_offset;
        seen.extend(
            page.items
                .iter()
                .map(|item| (item.status, item.destination.clone())),
        );
        if page.done {
            break;
        }
    }
    assert_eq!(
        seen,
        [
            (ItemStatus::Unknown, Some(a)),
            (ItemStatus::Changed, Some(b)),
            (ItemStatus::Unknown, Some(c)),
        ]
    );
}
#[test]
fn filtered_pages_advance_by_bytes_and_never_stall() {
    let (_temp, jobs, _source, _target) = fixture();
    let id = "filtered";
    let path = jobs.directory.join(format!("{id}.journal"));
    let mut file = open_file(&path, true).unwrap();
    for n in 0..150 {
        let source = format!("C:\\{}-{n}", "s".repeat(30000));
        let destination = format!("D:\\{}-{n}", "d".repeat(30000));
        write_record(
            &mut file,
            &outcome(&source, Some(&destination), ItemStatus::Changed),
        )
        .unwrap();
    }
    write_record(
        &mut file,
        &outcome("C:\\failed", Some("D:\\failed"), ItemStatus::Failed),
    )
    .unwrap();
    drop(file);
    assert!(fs::metadata(&path).unwrap().len() > FILTER_SCAN_BYTES);
    let evidence = journal_evidence(&jobs.directory, id, None).unwrap();
    let mut offset = 0;
    let mut pages = Vec::new();
    let mut items = Vec::new();
    loop {
        let page = read_page_until(
            &jobs.directory,
            id,
            offset,
            128,
            Some(&evidence),
            None,
            OutcomeFilter::Problems,
        )
        .unwrap();
        assert!(page.next_offset > offset);
        assert!(page.failure.is_none());
        offset = page.next_offset;
        pages.push((page.items.len(), page.done));
        items.extend(page.items);
        if page.done {
            break;
        }
    }
    assert_eq!(pages[0], (0, false));
    assert_eq!(statuses(&items), [(ItemStatus::Failed, Some("D:\\failed"))]);
    assert!(pages.len() <= 3);
}
#[test]
fn problem_filter_keeps_unknowns_from_unresolved_intents() {
    let (temp, jobs, source, target) = fixture();
    let header = schema_2_header("problems", "capture", 1, &target);
    let [a, b, c] = ["a", "b", "c"].map(|leaf| destination(&header, leaf));
    let [sa, sb, sc] = ["a", "b", "c"].map(|leaf| source.join(leaf).to_str().unwrap().to_owned());
    write_job(
        &jobs.directory,
        &header,
        &[
            // Accepted: nothing is pending yet.
            outcome(&sb, Some(&b), ItemStatus::Changed),
            intent(&sa, &a),
            // An intent-less failure, accepted while `a` is pending.
            outcome(&sc, Some(&c), ItemStatus::Failed),
        ],
    );
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let all = reopened
        .outcomes("problems", 0, 128, OutcomeFilter::All)
        .unwrap();
    assert_eq!(all.items.len(), 3);
    let page = reopened
        .outcomes("problems", 0, 128, OutcomeFilter::Problems)
        .unwrap();
    assert_eq!(
        statuses(&page.items),
        [
            (ItemStatus::Unknown, Some(a.as_str())),
            (ItemStatus::Failed, Some(c.as_str())),
        ]
    );
    assert!(page.done && page.failure.is_none());
}
#[test]
fn intents_beyond_the_pending_limit_are_corrupt() {
    let (_temp, jobs, _source, _target) = fixture();
    let mut bytes = Vec::new();
    let mut last = 0;
    for n in 0..=MAX_PENDING_INTENTS {
        last = bytes.len() as u64;
        bytes
            .extend(record_bytes(&intent(&format!("source-{n}"), &format!("target-{n}"))).unwrap());
    }
    fs::write(jobs.directory.join("crowded.journal"), &bytes).unwrap();
    let evidence = journal_evidence(&jobs.directory, "crowded", None).unwrap();
    assert_eq!(evidence.corrupt_at, Some(last));
    assert_eq!(evidence.unresolved.len(), MAX_PENDING_INTENTS);
    assert!(evidence.unresolved.is_sorted());
}
#[test]
fn no_target_changes_before_the_intent_batch_is_durable() {
    let temp = tempfile::tempdir().unwrap();
    let x = temp.path().join("X");
    let target = temp.path().join("target");
    fs::create_dir(&x).unwrap();
    fs::create_dir(&target).unwrap();
    let files = ["a.txt", "b.txt", "c.txt"];
    for name in files {
        fs::write(x.join(name), name).unwrap();
    }
    let x = capture_source(x.to_str().unwrap()).unwrap();
    let destination = capture_source(target.to_str().unwrap()).unwrap();
    // The first barrier (the root folder's intent) syncs; the second, which
    // covers the three files, fails.
    let log = Mutex::new(
        writer::JobLog::new(
            writer::fake::Fake {
                fail_sync: Some(2),
                ..Default::default()
            },
            false,
        )
        .unwrap(),
    );
    let mut outcomes = Vec::new();
    let result = copy_root(
        &x,
        &destination,
        None,
        false,
        &AtomicBool::new(false),
        |batch: &[(&str, &str)]| {
            let mut log = log.lock().unwrap();
            let through = log.intents(batch)?;
            log.barrier(through)?;
            Ok(())
        },
        |item| {
            outcomes.push(item);
            Ok(())
        },
    );
    assert!(result.is_err());
    let copied = Path::new(&destination.path).join("X");
    assert_eq!(
        statuses(&outcomes),
        [(ItemStatus::Changed, copied.to_str())]
    );
    for name in files {
        assert!(!copied.join(name).exists());
    }
    let log = log.into_inner().unwrap();
    let synced: Vec<serde_json::Value> = log
        .io()
        .synced
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    for item in outcomes
        .iter()
        .filter(|item| item.status == ItemStatus::Changed)
    {
        let destination = item.destination.as_deref().unwrap();
        assert!(
            synced
                .iter()
                .any(|record| record["event"] == "intent" && record["destination"] == destination),
            "{destination} has no durable intent"
        );
    }
}
#[test]
fn job_snapshots_report_copied_and_found_bytes() {
    /// The copy's return stops the scan, so the test lets the scan finish
    /// first to see a complete total.
    fn await_scan(jobs: &CopyJobs, id: &str) {
        let progress = jobs.lock().unwrap().jobs[id].progress.clone();
        let start = Instant::now();
        while !progress.scan_complete.load(Ordering::Acquire)
            && start.elapsed() < Duration::from_secs(60)
        {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let (temp, jobs, source, target) = fixture();
    *jobs.after_copy.lock().unwrap() = Some(await_scan);
    let tree = source.join("tree");
    fs::create_dir_all(tree.join("sub")).unwrap();
    fs::write(tree.join("1000.bin"), vec![1; 1000]).unwrap();
    fs::write(tree.join("sub").join("2000.bin"), vec![2; 2000]).unwrap();
    let loose = source.join("3000.bin");
    fs::write(&loose, vec![3; 3000]).unwrap();
    let capture = jobs.begin_capture().unwrap();
    jobs.append(
        &capture.id,
        [&tree, &loose]
            .map(|root| root.to_str().unwrap().to_owned())
            .to_vec(),
    )
    .unwrap();
    jobs.seal(&capture.id).unwrap();
    let started = jobs
        .begin(BeginJob {
            capture_id: capture.id.clone(),
            destination: target.to_str().unwrap().into(),
            project_id: None,
            conflict_policy: ConflictPolicy::Fail,
            name: None,
        })
        .unwrap();
    assert_eq!(
        (
            started.bytes_copied,
            started.bytes_found,
            started.scan_complete
        ),
        (0, 0, false)
    );
    jobs.discard_capture(&capture.id).unwrap();
    let complete = wait(&jobs, &started.id);
    assert_eq!(
        complete.status,
        CopyStatus::Succeeded,
        "{:?}",
        complete.failure
    );
    assert_eq!(
        (
            complete.bytes_copied,
            complete.bytes_found,
            complete.scan_complete
        ),
        (6000, 6000, true)
    );
    // The Finished record carries them.
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let replayed = reopened.snapshot(&started.id).unwrap();
    assert!(replayed.journal_saved);
    assert_eq!(
        (
            replayed.bytes_copied,
            replayed.bytes_found,
            replayed.scan_complete
        ),
        (6000, 6000, true)
    );
}
#[test]
fn view_overlays_byte_progress_only_while_active() {
    let (_temp, _jobs, _source, target) = fixture();
    let header = schema_2_header("overlay", "capture", 1, &target);
    let job = Job {
        snapshot: initial(&header),
        durable_end: None,
        evidence: None,
        cancel: Arc::new(AtomicBool::new(false)),
        progress: Arc::new(ByteProgress {
            copied: 5.into(),
            found: 10.into(),
            scan_complete: true.into(),
            ..ByteProgress::default()
        }),
    };
    let running = view(&job);
    assert_eq!(
        (
            running.bytes_copied,
            running.bytes_found,
            running.scan_complete
        ),
        (5, 10, true)
    );
    let mut finished = job;
    finished.snapshot.status = CopyStatus::Succeeded;
    finished.snapshot.bytes_copied = 7;
    let done = view(&finished);
    assert_eq!(
        (done.bytes_copied, done.bytes_found, done.scan_complete),
        (7, 0, false)
    );
}
#[test]
fn finished_equality_ignores_byte_fields() {
    let (temp, jobs, source, target) = fixture();
    let header = schema_2_header("bytes", "capture", 1, &target);
    let a = destination(&header, "a");
    let sa = source.join("a").to_str().unwrap().to_owned();
    let mut finished = initial(&header);
    finished.status = CopyStatus::Succeeded;
    finished.counts.changed = 1;
    finished.outcome_count = 1;
    finished.roots_completed = 1;
    finished.bytes_copied = 123;
    finished.bytes_found = 456;
    finished.scan_complete = true;
    write_job(
        &jobs.directory,
        &header,
        &[
            intent(&sa, &a),
            outcome(&sa, Some(&a), ItemStatus::Changed),
            Event::RootDone,
            Event::Finished {
                snapshot: finished.clone(),
            },
        ],
    );
    let recovered = recover(&jobs.directory, &header).unwrap();
    assert_eq!(recovered.status, CopyStatus::Succeeded);
    assert!(recovered.journal_saved);
    assert_eq!(
        (
            recovered.bytes_copied,
            recovered.bytes_found,
            recovered.scan_complete
        ),
        (123, 456, true)
    );
    // A schema-1 Finished written before the byte fields existed.
    let mut legacy = schema_2_header("legacy-bytes", "capture", 1, &target);
    legacy.schema = 1;
    let mut old = serde_json::to_value(Event::Finished {
        snapshot: Snapshot {
            id: legacy.id.clone(),
            ..finished
        },
    })
    .unwrap();
    for key in ["bytesCopied", "bytesFound", "scanComplete"] {
        assert!(
            old["snapshot"]
                .as_object_mut()
                .unwrap()
                .remove(key)
                .is_some()
        );
    }
    let mut head = open_file(&jobs.directory.join("legacy-bytes.header"), true).unwrap();
    write_record(&mut head, &legacy).unwrap();
    let mut journal = open_file(&jobs.directory.join("legacy-bytes.journal"), true).unwrap();
    for event in [
        intent(&sa, &a),
        outcome(&sa, Some(&a), ItemStatus::Changed),
        Event::RootDone,
    ] {
        write_record(&mut journal, &event).unwrap();
    }
    write_record(&mut journal, &old).unwrap();
    drop((head, journal));
    let recovered = recover(&jobs.directory, &legacy).unwrap();
    assert_eq!(recovered.status, CopyStatus::Succeeded);
    assert!(recovered.journal_saved);
    assert_eq!(
        (
            recovered.bytes_copied,
            recovered.bytes_found,
            recovered.scan_complete
        ),
        (0, 0, false)
    );
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    assert_eq!(reopened.snapshot("bytes").unwrap().bytes_copied, 123);
    assert_eq!(reopened.snapshot("legacy-bytes").unwrap().bytes_copied, 0);
}
#[test]
fn snapshot_json_uses_camel_case_byte_fields() {
    let (_temp, _jobs, _source, target) = fixture();
    let mut snapshot = initial(&schema_2_header("json", "capture", 1, &target));
    snapshot.bytes_copied = 1;
    snapshot.bytes_found = 2;
    snapshot.scan_complete = true;
    let value = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(value["bytesCopied"], 1);
    assert_eq!(value["bytesFound"], 2);
    assert_eq!(value["scanComplete"], true);
    for key in ["bytes_copied", "bytes_found", "scan_complete"] {
        assert!(value.get(key).is_none(), "{key}");
    }
}
/// W1 appends an intent batch and releases the log. W2's intents and barrier
/// cover it, then W3 appends an outcome that no checkpoint covers yet. W1's
/// barrier then finds its batch durable, so W1 must not publish W3's count.
#[test]
fn covered_intent_barrier_publishes_no_undurable_counts() {
    fn other_workers(sink: &JobSink<'_>) {
        sink.intents(&[("src/b", "dst/b")]).unwrap();
        sink.outcome(ItemOutcome {
            source: "src/b".into(),
            destination: Some("dst/b".into()),
            status: ItemStatus::Changed,
            hresult: 0,
        })
        .unwrap();
    }
    let (temp, jobs, _, _) = fixture();
    let path = temp.path().join("interleaved.journal");
    let mut file = open_file(&path, true).unwrap();
    let sink = JobSink {
        jobs: &jobs,
        log: Mutex::new(writer::JobLog::new(&mut file, false).unwrap()),
        snapshot: Mutex::new(Snapshot {
            id: "interleaved".into(),
            project_id: None,
            status: CopyStatus::Running,
            counts: Counts::default(),
            roots_total: 2,
            roots_completed: 0,
            outcome_count: 0,
            journal_saved: true,
            failure: None,
            bytes_copied: 0,
            bytes_found: 0,
            scan_complete: false,
            kind: JobKind::Copy,
            entries_removed: 0,
        }),
        progress: &ByteProgress::default(),
        between: Mutex::new(Some(other_workers as fn(&JobSink<'_>))),
    };
    sink.intents(&[("src/a", "dst/a")]).unwrap();
    assert!(
        sink.between.lock().unwrap().is_none(),
        "W2 and W3 never ran"
    );
    assert_eq!(sink.snapshot.lock().unwrap().outcome_count, 1);
    drop(sink);
    drop(file);
    let bytes = fs::read(&path).unwrap();
    let published = jobs.published.lock().unwrap().clone();
    assert!(!published.is_empty(), "W2's barrier published nothing");
    for (outcomes, durable_end) in published {
        let durable = bytes[..durable_end as usize]
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .filter(|line| {
                matches!(
                    serde_json::from_slice::<Event>(line).unwrap(),
                    Event::Outcome { .. }
                )
            })
            .count() as u64;
        assert!(
            outcomes <= durable,
            "published {outcomes} outcomes with {durable} durable through byte {durable_end}"
        );
    }
}
/// Waits until the job is no longer active, for at most `limit`.
fn wait_within(jobs: &CopyJobs, id: &str, limit: Duration) -> Snapshot {
    let start = Instant::now();
    loop {
        let snapshot = jobs.snapshot(id).unwrap();
        if !snapshot.status.active() {
            return snapshot;
        }
        assert!(
            start.elapsed() < limit,
            "still {:?} after {limit:?}",
            snapshot.status
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
/// Polls `stop` as a long walk would, for up to a minute; true once stopped.
fn hold_scan(stop: &AtomicBool) -> bool {
    let start = Instant::now();
    while !stop.load(Ordering::Acquire) {
        if start.elapsed() > Duration::from_secs(60) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}
fn cancel_job(jobs: &CopyJobs, id: &str) {
    jobs.cancel(id).unwrap();
}
/// Captures `roots` and begins a job into `target`.
fn begin_job(jobs: &Arc<CopyJobs>, roots: &[&Path], target: &Path, skip: bool) -> Snapshot {
    let capture = jobs.begin_capture().unwrap();
    jobs.append(
        &capture.id,
        roots
            .iter()
            .map(|root| root.to_str().unwrap().to_owned())
            .collect(),
    )
    .unwrap();
    jobs.seal(&capture.id).unwrap();
    let started = jobs
        .begin(BeginJob {
            capture_id: capture.id.clone(),
            destination: target.to_str().unwrap().into(),
            project_id: None,
            conflict_policy: if skip {
                ConflictPolicy::Skip
            } else {
                ConflictPolicy::Fail
            },
            name: None,
        })
        .unwrap();
    jobs.discard_capture(&capture.id).unwrap();
    started
}
/// A tree of 20 folders of 10 files of 100 bytes each.
fn tree_of_files(root: &Path) {
    for folder in 0..20 {
        let folder = root.join(format!("sub-{folder}"));
        fs::create_dir_all(&folder).unwrap();
        for n in 0..10 {
            fs::write(folder.join(format!("{n}.bin")), [7; 100]).unwrap();
        }
    }
}
/// Under Skip, an occupied folder root is skipped without being entered, so
/// the copy returns Ok at once while the size scan still walks the source.
/// A cancel then stops the scan: the job ends with the copy's own state and
/// an incomplete scan instead of waiting for the walk.
#[test]
fn cancel_after_a_skipped_copy_stops_the_size_scan() {
    fn gate(index: usize, stop: &AtomicBool) {
        if index == 0 {
            hold_scan(stop);
        }
    }
    let (_temp, jobs, source, target) = fixture();
    let tree = source.join("tree");
    tree_of_files(&tree);
    fs::create_dir(target.join("tree")).unwrap();
    *jobs.scan_gate.lock().unwrap() = Some(gate);
    *jobs.after_copy.lock().unwrap() = Some(cancel_job);

    let started = begin_job(&jobs, &[&tree], &target, true);

    let complete = wait_within(&jobs, &started.id, Duration::from_secs(5));
    assert_eq!(
        complete.status,
        CopyStatus::Succeeded,
        "{:?}",
        complete.failure
    );
    assert_eq!(complete.counts.skipped, 1);
    assert_eq!(
        (
            complete.bytes_copied,
            complete.bytes_found,
            complete.scan_complete
        ),
        (0, 0, false)
    );
}
/// Under Skip, an occupied folder root is skipped without being entered, so
/// the copy returns Ok at once while the size scan would still walk the
/// source. The copy's return stops the scan: the job finishes, and a new job
/// can begin, without waiting for the walk. The Finished snapshot keeps what
/// the scan found by then.
#[test]
fn a_skipped_copy_finishes_without_waiting_for_the_size_scan() {
    fn gate(index: usize, stop: &AtomicBool) {
        if index == 0 {
            hold_scan(stop);
        }
    }
    let (_temp, jobs, source, target) = fixture();
    let tree = source.join("tree");
    tree_of_files(&tree);
    fs::create_dir(target.join("tree")).unwrap();
    *jobs.scan_gate.lock().unwrap() = Some(gate);

    let started = begin_job(&jobs, &[&tree], &target, true);

    let complete = wait_within(&jobs, &started.id, Duration::from_secs(5));
    assert_eq!(
        complete.status,
        CopyStatus::Succeeded,
        "{:?}",
        complete.failure
    );
    assert_eq!(complete.counts.skipped, 1);
    assert_eq!(
        (
            complete.bytes_copied,
            complete.bytes_found,
            complete.scan_complete
        ),
        (0, 0, false)
    );
    let next = begin_job(&jobs, &[&tree], &target, true);
    assert_eq!(
        wait_within(&jobs, &next.id, Duration::from_secs(5)).status,
        CopyStatus::Succeeded
    );
}
/// A cancelled job's Finished snapshot carries the byte progress, and the
/// cancel stops the size scan instead of waiting for it.
#[test]
fn cancelled_job_finishes_with_byte_progress_and_a_stopped_scan() {
    static REACHED: AtomicBool = AtomicBool::new(false);
    /// The scan sums the first root, then holds before the second.
    fn gate(index: usize, stop: &AtomicBool) {
        if index == 1 {
            REACHED.store(true, Ordering::Release);
            hold_scan(stop);
        }
    }
    fn cancel_once_scanned(jobs: &CopyJobs, id: &str) {
        let start = Instant::now();
        while !REACHED.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(5));
        }
        jobs.cancel(id).unwrap();
    }
    let (temp, jobs, source, target) = fixture();
    let loose = source.join("3000.bin");
    fs::write(&loose, vec![3; 3000]).unwrap();
    let tree = source.join("tree");
    tree_of_files(&tree);
    *jobs.scan_gate.lock().unwrap() = Some(gate);
    *jobs.before_copy.lock().unwrap() = Some(cancel_once_scanned);

    let started = begin_job(&jobs, &[&loose, &tree], &target, false);

    let complete = wait_within(&jobs, &started.id, Duration::from_secs(5));
    assert_eq!(complete.status, CopyStatus::Cancelled);
    let copied = jobs.lock().unwrap().jobs[&started.id]
        .progress
        .copied
        .load(Ordering::Acquire);
    assert_eq!(
        (
            complete.bytes_copied,
            complete.bytes_found,
            complete.scan_complete
        ),
        (copied, 3000, false)
    );
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let replayed = reopened.snapshot(&started.id).unwrap();
    assert!(replayed.journal_saved);
    assert_eq!(replayed.status, CopyStatus::Cancelled);
    assert_eq!(
        (
            replayed.bytes_copied,
            replayed.bytes_found,
            replayed.scan_complete
        ),
        (copied, 3000, false)
    );
}
/// A copy that panics stops the size scan, so the job thread does not wait
/// for the whole walk before it unwinds.
#[test]
fn copy_panic_stops_the_size_scan() {
    static REACHED: AtomicBool = AtomicBool::new(false);
    static STOPPED: AtomicBool = AtomicBool::new(false);
    fn gate(index: usize, stop: &AtomicBool) {
        if index == 0 {
            REACHED.store(true, Ordering::Release);
            if hold_scan(stop) {
                STOPPED.store(true, Ordering::Release);
            }
        }
    }
    /// Panics once the scan is walking, so the gate sees the stop.
    fn panic_in_copy(_: &CopyJobs, _: &str) {
        let start = Instant::now();
        while !REACHED.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the copy panics");
    }
    let (_temp, jobs, source, target) = fixture();
    let tree = source.join("tree");
    tree_of_files(&tree);
    *jobs.scan_gate.lock().unwrap() = Some(gate);
    *jobs.before_copy.lock().unwrap() = Some(panic_in_copy);

    begin_job(&jobs, &[&tree], &target, false);

    let start = Instant::now();
    while !STOPPED.load(Ordering::Acquire) {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "the scan was not stopped"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
/// Characterization test: pins the bytes 1.6.x writes for a copy job, so the
/// delete job's additions cannot change them. It pins three records:
///
/// - the `.header` record of a schema-2 copy job (`Header`);
/// - a succeeded copy `Snapshot`, as the IPC answer and the journal carry it;
/// - the journal's `Finished` line that wraps that snapshot.
///
/// The expected strings were captured from the code before the delete job
/// existed. If this test fails, the copy job's journal format changed.
#[test]
fn copy_header_and_finished_snapshot_bytes_are_unchanged() {
    let header = Header {
        schema: 2,
        id: "pinned-job".into(),
        capture: Capture {
            id: "pinned-capture".into(),
            count: 3,
            sealed: true,
        },
        destination: Some(OperationSource {
            path: r"C:\pinned\target".into(),
            kind: EntryKind::Folder,
            volume: 0x1234_5678,
            file_index: 0x0001_0000_0000_002A,
        }),
        project_id: Some("pinned-project".into()),
        conflict_policy: ConflictPolicy::Skip,
        name: None,
        delete: None,
    };
    let snapshot = Snapshot {
        id: "pinned-job".into(),
        project_id: Some("pinned-project".into()),
        status: CopyStatus::Succeeded,
        counts: Counts {
            changed: 3,
            ..Counts::default()
        },
        roots_total: 3,
        roots_completed: 3,
        outcome_count: 3,
        journal_saved: true,
        failure: None,
        bytes_copied: 300,
        bytes_found: 300,
        scan_complete: true,
        kind: JobKind::Copy,
        entries_removed: 0,
    };
    let finished = record_bytes(&Event::Finished {
        snapshot: snapshot.clone(),
    })
    .unwrap();
    assert_eq!(
        serde_json::to_string(&header).unwrap(),
        r#"{"schema":2,"id":"pinned-job","capture":{"id":"pinned-capture","count":3,"sealed":true},"destination":{"path":"C:\\pinned\\target","kind":"folder","volume":305419896,"fileIndex":281474976710698},"projectId":"pinned-project","conflictPolicy":"skip","name":null}"#
    );
    assert_eq!(
        serde_json::to_string(&snapshot).unwrap(),
        r#"{"id":"pinned-job","projectId":"pinned-project","status":"succeeded","counts":{"changed":3,"skipped":0,"failed":0,"unknown":0},"rootsTotal":3,"rootsCompleted":3,"outcomeCount":3,"journalSaved":true,"bytesCopied":300,"bytesFound":300,"scanComplete":true}"#
    );
    assert_eq!(
        String::from_utf8(finished).unwrap(),
        concat!(
            r#"{"event":"finished","snapshot":{"id":"pinned-job","projectId":"pinned-project","status":"succeeded","counts":{"changed":3,"skipped":0,"failed":0,"unknown":0},"rootsTotal":3,"rootsCompleted":3,"outcomeCount":3,"journalSaved":true,"bytesCopied":300,"bytesFound":300,"scanComplete":true}}"#,
            "\n"
        )
    );
}
/// A delete job's header, built as `begin_delete` builds one.
fn delete_header(id: &str, capture: &str, count: u64, mode: DeleteMode) -> Header {
    Header {
        schema: 3,
        id: id.into(),
        capture: Capture {
            id: capture.into(),
            count,
            sealed: true,
        },
        destination: None,
        project_id: None,
        conflict_policy: ConflictPolicy::Fail,
        name: None,
        delete: Some(mode),
    }
}
/// Captures `paths`, `CHUNK_ITEMS` at a time, and seals the capture.
pub(super) fn sealed_capture(jobs: &CopyJobs, paths: &[String]) -> Capture {
    let capture = jobs.begin_capture().unwrap();
    for chunk in paths.chunks(CHUNK_ITEMS) {
        jobs.append(&capture.id, chunk.to_vec()).unwrap();
    }
    jobs.seal(&capture.id).unwrap()
}
fn delete_request(capture: &Capture, mode: DeleteMode) -> BeginDelete {
    BeginDelete {
        capture_id: capture.id.clone(),
        mode,
        project_id: None,
    }
}
/// Captures `paths` and begins a delete job of them.
fn begin_delete_of(jobs: &Arc<CopyJobs>, paths: &[String], mode: DeleteMode) -> Snapshot {
    let capture = sealed_capture(jobs, paths);
    let started = jobs
        .begin_delete(delete_request(&capture, mode), 0)
        .unwrap();
    jobs.discard_capture(&capture.id).unwrap();
    started
}
/// Writes `count` files named `item-NNNN.txt` into `folder`.
fn numbered_files(folder: &Path, count: usize) -> Vec<String> {
    (0..count)
        .map(|n| {
            let path = folder.join(format!("item-{n:04}.txt"));
            fs::write(&path, b"owned synthetic bytes").unwrap();
            path.to_str().unwrap().to_owned()
        })
        .collect()
}
/// Permanently deletes `count` new files in `folder` as one job, to its end.
fn delete_files(jobs: &Arc<CopyJobs>, folder: &Path, count: usize) -> Snapshot {
    let paths = numbered_files(folder, count);
    let started = begin_delete_of(jobs, &paths, DeleteMode::Permanent);
    assert_eq!(started.kind, JobKind::Delete);
    wait(jobs, &started.id)
}
/// Every outcome of a finished job, read page by page.
pub(super) fn all_outcomes(jobs: &CopyJobs, id: &str, filter: OutcomeFilter) -> Vec<ItemOutcome> {
    let mut offset = 0;
    let mut items = Vec::new();
    loop {
        let page = jobs.outcomes(id, offset, 128, filter).unwrap();
        assert!(page.failure.is_none(), "{:?}", page.failure);
        assert!(page.items.len() <= 128);
        assert!(page.next_offset > offset || page.done);
        offset = page.next_offset;
        items.extend(page.items);
        if page.done {
            return items;
        }
    }
}
pub(super) fn leaf(path: &str) -> &str {
    Path::new(path).file_name().unwrap().to_str().unwrap()
}
/// Journal and header files in the service's folder.
fn job_files(jobs: &CopyJobs) -> Vec<String> {
    fs::read_dir(&jobs.directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".journal") || name.ends_with(".header"))
        .collect()
}
#[test]
fn delete_job_removes_more_roots_than_the_old_limits() {
    let (_temp, jobs, source, _) = fixture();
    let complete = delete_files(&jobs, &source, 1500);
    assert_eq!(
        complete.status,
        CopyStatus::Succeeded,
        "{:?}",
        complete.failure
    );
    assert_eq!(complete.kind, JobKind::Delete);
    assert_eq!(complete.counts.changed, 1500);
    assert_eq!(complete.roots_completed, 1500);
    assert_eq!(complete.entries_removed, 1500);
    assert_eq!(fs::read_dir(&source).unwrap().count(), 0);
}
#[test]
fn delete_job_outcomes_are_paged() {
    let (_temp, jobs, source, _) = fixture();
    let complete = delete_files(&jobs, &source, 1500);
    assert_eq!(complete.status, CopyStatus::Succeeded);
    let items = all_outcomes(&jobs, &complete.id, OutcomeFilter::All);
    assert_eq!(items.len(), 1500);
    for (n, item) in items.iter().enumerate() {
        assert_eq!(item.status, ItemStatus::Changed);
        assert_eq!(leaf(&item.source), format!("item-{n:04}.txt"));
        assert_eq!(item.destination.as_deref(), Some(item.source.as_str()));
    }
}
#[test]
fn delete_job_is_the_same_after_reopen() {
    let (temp, jobs, source, _) = fixture();
    let complete = delete_files(&jobs, &source, 1500);
    assert_eq!(complete.status, CopyStatus::Succeeded);
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let replayed = reopened.snapshot(&complete.id).unwrap();
    assert!(replayed.journal_saved);
    assert_eq!(
        (
            replayed.kind,
            replayed.status,
            replayed.counts,
            replayed.roots_total,
            replayed.roots_completed,
            replayed.outcome_count,
            replayed.entries_removed,
        ),
        (
            complete.kind,
            complete.status,
            complete.counts,
            complete.roots_total,
            complete.roots_completed,
            complete.outcome_count,
            complete.entries_removed,
        )
    );
}
#[test]
fn interrupted_delete_job_is_unknown_after_reopen() {
    let (temp, jobs, source, _) = fixture();
    let path = source.join("one.txt");
    fs::write(&path, b"kept").unwrap();
    let root = capture_source(path.to_str().unwrap()).unwrap();
    let header = delete_header("interrupted-delete", "capture", 1, DeleteMode::Permanent);
    write_job(&jobs.directory, &header, &[intent(&root.path, &root.path)]);
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let snapshot = reopened.snapshot("interrupted-delete").unwrap();
    assert_eq!(snapshot.kind, JobKind::Delete);
    assert_eq!(snapshot.status, CopyStatus::InterruptedUnknown);
    assert_eq!(snapshot.counts.unknown, 1);
    assert!(snapshot.journal_saved);
    let page = reopened
        .outcomes("interrupted-delete", 0, 128, OutcomeFilter::All)
        .unwrap();
    assert_eq!(
        statuses(&page.items),
        [(ItemStatus::Unknown, Some(root.path.as_str()))]
    );
    // Nothing is replayed.
    assert_eq!(fs::read(&path).unwrap(), b"kept");
}
#[test]
fn a_delete_job_is_busy_while_a_copy_runs() {
    static HELD: AtomicBool = AtomicBool::new(false);
    static RELEASE: AtomicBool = AtomicBool::new(false);
    /// Holds the job before its engine until the test releases it.
    fn hold(_: &CopyJobs, _: &str) {
        HELD.store(true, Ordering::Release);
        let start = Instant::now();
        while !RELEASE.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn await_held() {
        let start = Instant::now();
        while !HELD.load(Ordering::Acquire) {
            assert!(start.elapsed() < Duration::from_secs(60), "never held");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let (_temp, jobs, source, target) = fixture();
    let copied = source.join("copied.txt");
    fs::write(&copied, b"copied").unwrap();
    let doomed = source.join("doomed.txt");
    fs::write(&doomed, b"doomed").unwrap();
    let doomed_capture = sealed_capture(&jobs, &[doomed.to_str().unwrap().to_owned()]);

    // A copy held before its engine: a delete is refused.
    *jobs.before_copy.lock().unwrap() = Some(hold);
    let copy = begin_job(&jobs, &[&copied], &target, false);
    await_held();
    let refused = jobs.begin_delete(delete_request(&doomed_capture, DeleteMode::Permanent), 0);
    assert_eq!(refused.unwrap_err().code, FaultCode::Busy);
    assert!(doomed.exists());
    RELEASE.store(true, Ordering::Release);
    assert_eq!(wait(&jobs, &copy.id).status, CopyStatus::Succeeded);

    // A delete held before its engine: a copy is refused.
    HELD.store(false, Ordering::Release);
    RELEASE.store(false, Ordering::Release);
    *jobs.before_copy.lock().unwrap() = Some(hold);
    let delete = jobs
        .begin_delete(delete_request(&doomed_capture, DeleteMode::Permanent), 0)
        .unwrap();
    await_held();
    let second = target.join("second");
    fs::create_dir(&second).unwrap();
    let copy_capture = sealed_capture(&jobs, &[copied.to_str().unwrap().to_owned()]);
    let refused = jobs.begin(BeginJob {
        capture_id: copy_capture.id.clone(),
        destination: second.to_str().unwrap().into(),
        project_id: None,
        conflict_policy: ConflictPolicy::Fail,
        name: None,
    });
    assert_eq!(refused.unwrap_err().code, FaultCode::Busy);
    assert!(!second.join("copied.txt").exists());
    assert!(doomed.exists());
    RELEASE.store(true, Ordering::Release);
    assert_eq!(wait(&jobs, &delete.id).status, CopyStatus::Succeeded);
    assert!(!doomed.exists());
}
/// The job is cancelled from its sink once the first root is done: that root
/// is gone, and every other root of the window stays, recorded as skipped by
/// the cancel.
#[test]
fn cancelled_delete_job_keeps_the_rest() {
    let (temp, jobs, source, _) = fixture();
    let paths = numbered_files(&source, 10);
    *jobs.after_root_done.lock().unwrap() = Some(cancel_job);
    let started = begin_delete_of(&jobs, &paths, DeleteMode::Permanent);
    let complete = wait(&jobs, &started.id);
    assert_eq!(complete.status, CopyStatus::Cancelled);
    assert_eq!(complete.roots_completed, 1);
    assert_eq!(complete.entries_removed, 1);
    assert_eq!(
        complete.counts,
        Counts {
            changed: 1,
            skipped: 9,
            ..Counts::default()
        }
    );
    let kept: Vec<bool> = paths.iter().map(|path| Path::new(path).exists()).collect();
    assert_eq!(kept, [[false].as_slice(), &[true; 9]].concat());
    let items = all_outcomes(&jobs, &started.id, OutcomeFilter::All);
    assert_eq!(items.len(), 10);
    assert_eq!(leaf(&items[0].source), "item-0000.txt");
    assert_eq!(
        (items[0].status, items[0].hresult),
        (ItemStatus::Changed, 0)
    );
    for (n, item) in items.iter().enumerate().skip(1) {
        assert_eq!(leaf(&item.source), format!("item-{n:04}.txt"));
        assert_eq!(
            (item.status, item.hresult),
            (ItemStatus::Skipped, HR_CANCELLED)
        );
    }
    // The cancelled journal replays to the same state.
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let replayed = reopened.snapshot(&started.id).unwrap();
    assert!(replayed.journal_saved);
    assert_eq!(
        (replayed.status, replayed.roots_completed, replayed.counts),
        (CopyStatus::Cancelled, 1, complete.counts)
    );
}
#[test]
fn delete_job_reports_failed_items() {
    let (temp, jobs, source, _) = fixture();
    let root = source.join("root");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("free.txt"), b"free").unwrap();
    let locked_path = root.join("locked.txt");
    fs::write(&locked_path, b"locked").unwrap();
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&locked_path)
        .unwrap();
    let started = begin_delete_of(
        &jobs,
        &[root.to_str().unwrap().to_owned()],
        DeleteMode::Permanent,
    );
    let complete = wait(&jobs, &started.id);
    drop(locked);
    assert_eq!(complete.status, CopyStatus::Failed);
    assert_eq!(complete.counts.failed, 2);
    assert_eq!(complete.entries_removed, 1);
    let problems = all_outcomes(&jobs, &started.id, OutcomeFilter::Problems);
    let failed: Vec<(&str, ItemStatus, bool)> = problems
        .iter()
        .map(|item| (leaf(&item.source), item.status, item.destination.is_some()))
        .collect();
    assert_eq!(
        failed,
        [
            ("locked.txt", ItemStatus::Failed, false),
            ("root", ItemStatus::Failed, true),
        ]
    );
    assert!(locked_path.exists());
    assert!(!root.join("free.txt").exists());
    // The failed journal replays to the same state.
    drop(jobs);
    let reopened = CopyJobs::open(&temp.path().join("data"), None).unwrap();
    let replayed = reopened.snapshot(&started.id).unwrap();
    assert!(replayed.journal_saved);
    assert_eq!(
        (
            replayed.status,
            replayed.roots_completed,
            replayed.counts,
            replayed.entries_removed
        ),
        (CopyStatus::Failed, 1, complete.counts, 1)
    );
}
#[test]
fn describe_capture_counts_kinds_and_samples() {
    let (_temp, jobs, source, _) = fixture();
    let mut paths = Vec::new();
    for n in 0..2 {
        let folder = source.join(format!("folder-{n}"));
        fs::create_dir(&folder).unwrap();
        paths.push(folder.to_str().unwrap().to_owned());
    }
    for n in 0..20 {
        let file = source.join(format!("file-{n:02}.txt"));
        fs::write(&file, b"file").unwrap();
        paths.push(file.to_str().unwrap().to_owned());
    }
    let capture = jobs.begin_capture().unwrap();
    jobs.append(&capture.id, paths.clone()).unwrap();
    assert_eq!(
        jobs.describe_capture(&capture.id).unwrap_err().code,
        FaultCode::StaleRequest
    );
    assert_eq!(
        jobs.describe_capture("no-such-capture").unwrap_err().code,
        FaultCode::StaleRequest
    );
    jobs.seal(&capture.id).unwrap();
    // The summary reads the capture only, not the items.
    fs::remove_file(&paths[21]).unwrap();
    let summary = jobs.describe_capture(&capture.id).unwrap();
    assert_eq!((summary.count, summary.folders, summary.files), (22, 2, 20));
    assert_eq!(summary.sample.len(), 16);
    assert_eq!(SUMMARY_SAMPLE, 16);
    let names: Vec<&str> = summary.sample.iter().map(|path| leaf(path)).collect();
    let expected: Vec<String> = paths[..16]
        .iter()
        .map(|path| leaf(path).to_owned())
        .collect();
    assert_eq!(names, expected);
    assert_eq!(
        summary.fixed_local,
        is_fixed_local(source.to_str().unwrap())
    );
}
#[test]
fn header_schema_and_delete_fields_must_agree() {
    let (_temp, _jobs, _source, target) = fixture();
    let copy = schema_2_header("agree", "capture", 1, &target);
    assert!(valid_header(&copy, "agree"));
    // Schema 3 with a destination.
    let mut three = copy.clone();
    three.schema = 3;
    assert!(!valid_header(&three, "agree"));
    three.delete = Some(DeleteMode::Permanent);
    assert!(!valid_header(&three, "agree"));
    // Schema 2 with a delete.
    let mut two = copy.clone();
    two.delete = Some(DeleteMode::Recycle);
    assert!(!valid_header(&two, "agree"));
    // Schema 3 with a delete and no destination.
    let delete = delete_header("agree", "capture", 1, DeleteMode::Recycle);
    assert!(valid_header(&delete, "agree"));
    let mut named = delete.clone();
    named.name = Some("renamed.txt".into());
    assert!(!valid_header(&named, "agree"));
    let mut bare = delete.clone();
    bare.delete = None;
    assert!(!valid_header(&bare, "agree"));
    let mut old = delete.clone();
    old.schema = 2;
    assert!(!valid_header(&old, "agree"));
    // The header decides the job's kind.
    assert_eq!(copy.kind(), JobKind::Copy);
    assert_eq!(delete.kind(), JobKind::Recycle);
    assert_eq!(
        delete_header("agree", "capture", 1, DeleteMode::Permanent).kind(),
        JobKind::Delete
    );
}
/// A Finished record whose kind is not the header's is rejected.
#[test]
fn finished_kind_must_match_the_header() {
    let (_temp, jobs, source, _) = fixture();
    let path = source.join("one.txt");
    fs::write(&path, b"one").unwrap();
    let root = capture_source(path.to_str().unwrap()).unwrap();
    for (id, kind, saved) in [
        ("kind-delete", JobKind::Delete, true),
        ("kind-copy", JobKind::Copy, false),
        ("kind-recycle", JobKind::Recycle, false),
    ] {
        let header = delete_header(id, "capture", 1, DeleteMode::Permanent);
        let mut finished = initial(&header);
        finished.status = CopyStatus::Succeeded;
        finished.counts.changed = 1;
        finished.outcome_count = 1;
        finished.roots_completed = 1;
        finished.entries_removed = 1;
        finished.kind = kind;
        write_job(
            &jobs.directory,
            &header,
            &[
                intent(&root.path, &root.path),
                outcome(&root.path, Some(&root.path), ItemStatus::Changed),
                Event::RootDone,
                Event::Finished { snapshot: finished },
            ],
        );
        let recovered = recover(&jobs.directory, &header).unwrap();
        assert_eq!(recovered.journal_saved, saved, "{id}");
        assert_eq!(recovered.kind, JobKind::Delete, "{id}");
        let status = if saved {
            CopyStatus::Succeeded
        } else {
            CopyStatus::InterruptedUnknown
        };
        assert_eq!(recovered.status, status, "{id}");
    }
}
#[test]
fn begin_delete_refuses_duplicate_or_scattered_roots() {
    let (_temp, jobs, source, target) = fixture();
    let twice = source.join("twice.txt");
    fs::write(&twice, b"twice").unwrap();
    let here = source.join("here.txt");
    fs::write(&here, b"here").unwrap();
    let there = target.join("there.txt");
    fs::write(&there, b"there").unwrap();
    // The same file appended twice.
    let duplicate = sealed_capture(
        &jobs,
        &[
            twice.to_str().unwrap().to_owned(),
            twice.to_str().unwrap().to_owned(),
        ],
    );
    assert_eq!(duplicate.count, 2);
    let refused = jobs.begin_delete(delete_request(&duplicate, DeleteMode::Permanent), 0);
    assert_eq!(refused.unwrap_err().code, FaultCode::InvalidRequest);
    // Two files from different folders.
    let scattered = sealed_capture(
        &jobs,
        &[
            here.to_str().unwrap().to_owned(),
            there.to_str().unwrap().to_owned(),
        ],
    );
    let refused = jobs.begin_delete(delete_request(&scattered, DeleteMode::Permanent), 0);
    assert_eq!(refused.unwrap_err().code, FaultCode::InvalidRequest);
    for (path, bytes) in [
        (&twice, b"twice".as_slice()),
        (&here, b"here"),
        (&there, b"there"),
    ] {
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    assert_eq!(job_files(&jobs), Vec::<String>::new());
    assert!(jobs.list().unwrap().is_empty());
}
