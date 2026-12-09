use super::*;
use crate::domain::FullReason;
use crate::platform::worker::{Listing, changes::Recheck};
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    time::{Duration, Instant},
};

/// What one or more `take` calls held: the names, and whether any of them
/// reported an overflow or limit instead of names.
#[derive(Default)]
struct Taken {
    names: HashSet<OsString>,
    overflow: bool,
}

impl Taken {
    fn add(&mut self, pending: PendingChanges) {
        // An empty listing asks again about every pending name and keeps
        // nothing, which reads the set without reaching into it.
        let names = &mut self.names;
        let outcome = Listing::default().apply_changes(pending, true, &mut |name| {
            names.insert(name.to_owned());
            Recheck::Absent
        });
        match outcome.full_reason {
            None => {}
            Some(FullReason::Overflow | FullReason::PendingLimit) => self.overflow = true,
            Some(other) => panic!("unexpected full reason {other:?}"),
        }
    }
}

fn wait_for_names(tracker: &ChangeTracker, count: usize, limit: Duration) -> Taken {
    let deadline = Instant::now() + limit;
    let mut taken = Taken::default();
    loop {
        taken.add(tracker.take());
        if taken.overflow || taken.names.len() >= count || Instant::now() >= deadline {
            return taken;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn overflow_after_take_is_reported_by_the_next_take() {
    let shared = Shared::default();
    shared.pending.lock().unwrap().record(OsStr::new("a.txt"));
    let first = shared.take();
    assert_eq!(first.len(), 1);
    assert!(shared.take().is_empty());
    shared.pending.lock().unwrap().mark_overflow();
    let mut next = Taken::default();
    next.add(shared.take());
    assert!(next.overflow);
    assert!(next.names.is_empty());
    assert!(shared.take().is_empty());
}

#[test]
fn a_thread_that_panics_marks_the_tracker_failed() {
    let shared = Arc::new(Shared::default());
    let thread_shared = Arc::clone(&shared);
    let joined = std::thread::spawn(move || {
        let _exit = FailUnlessClean {
            shared: &thread_shared,
            clean: false,
        };
        panic!("change tracker test panic");
    })
    .join();
    assert!(joined.is_err());
    assert!(shared.failed.load(Ordering::Acquire));
}

#[test]
fn only_a_clean_exit_leaves_the_tracker_healthy() {
    let shared = Shared::default();
    drop(FailUnlessClean {
        shared: &shared,
        clean: true,
    });
    assert!(!shared.failed.load(Ordering::Acquire));
    drop(FailUnlessClean {
        shared: &shared,
        clean: false,
    });
    assert!(shared.failed.load(Ordering::Acquire));
}

#[test]
#[ignore = "uses ReadDirectoryChangesW on a real folder"]
fn a_panic_with_a_read_pending_finishes_the_read_and_marks_failed() {
    let dir = tempfile::tempdir().unwrap();
    let tracker = ChangeTracker::start(dir.path()).unwrap();
    tracker
        .shared
        .panic_after_rearm
        .store(true, Ordering::Release);
    std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !tracker.failed() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(tracker.failed());
    // The read re-armed before the panic was waited out by `Watch::drop`;
    // more changes and the tracker's own drop must stay harmless.
    std::fs::write(dir.path().join("b.txt"), b"x").unwrap();
    let started = Instant::now();
    drop(tracker);
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
#[ignore = "uses ReadDirectoryChangesW on a real folder"]
fn records_create_rename_and_delete_in_a_temp_folder() {
    let dir = tempfile::tempdir().unwrap();
    let tracker = ChangeTracker::start(dir.path()).unwrap();
    std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
    std::fs::rename(dir.path().join("a.txt"), dir.path().join("b.txt")).unwrap();
    std::fs::write(dir.path().join("c.txt"), b"x").unwrap();
    std::fs::remove_file(dir.path().join("c.txt")).unwrap();
    let taken = wait_for_names(&tracker, 3, Duration::from_secs(2));
    assert!(!taken.overflow);
    assert!(
        ["a.txt", "b.txt", "c.txt"]
            .iter()
            .all(|name| taken.names.contains(OsStr::new(name))),
        "{:?}",
        taken.names
    );
    assert!(!tracker.failed());
}

#[test]
#[ignore = "uses ReadDirectoryChangesW on a real folder"]
fn changes_made_right_after_start_returns_are_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let tracker = ChangeTracker::start(dir.path()).unwrap();
    for index in 0..1_000 {
        std::fs::write(dir.path().join(format!("f{index:04}.txt")), b"").unwrap();
    }
    let taken = wait_for_names(&tracker, 1_000, Duration::from_secs(5));
    eprintln!("names: {}, overflow: {}", taken.names.len(), taken.overflow);
    if !taken.overflow {
        assert_eq!(taken.names.len(), 1_000);
        assert!((0..1_000).all(|index| {
            taken
                .names
                .contains(OsStr::new(&format!("f{index:04}.txt")))
        }));
    }
    assert!(!tracker.failed());
}

#[test]
#[ignore = "uses ReadDirectoryChangesW on a real folder"]
fn root_matches_until_the_folder_is_renamed() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("w");
    std::fs::create_dir(&root).unwrap();
    let tracker = ChangeTracker::start(&root).unwrap();
    assert!(tracker.root_matches(&root));
    std::fs::rename(&root, parent.path().join("w2")).unwrap();
    assert!(!tracker.root_matches(&root));
    assert!(tracker.root_matches(&parent.path().join("w2")));
    // A new folder under the old name is a different folder.
    std::fs::create_dir(&root).unwrap();
    assert!(!tracker.root_matches(&root));
}

#[test]
#[ignore = "uses ReadDirectoryChangesW on a real folder"]
fn dropping_the_tracker_joins_its_thread_within_one_second() {
    let dir = tempfile::tempdir().unwrap();
    let tracker = ChangeTracker::start(dir.path()).unwrap();
    std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
    let started = Instant::now();
    drop(tracker);
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
#[ignore = "uses ReadDirectoryChangesW on a real folder"]
fn start_fails_for_a_missing_folder() {
    let dir = tempfile::tempdir().unwrap();
    assert!(ChangeTracker::start(&dir.path().join("missing")).is_err());
}

// --- The read worker: `Open` starts tracking, `Sync` applies the names. ---

use crate::domain::{BATCH_SIZE, ListingView, Request, SyncOutcome, WorkerResponse};

fn open_tracked(root: &Path) -> Listing {
    let mut listing = Listing::default();
    listing
        .handle(Request::Open {
            path: root.to_str().unwrap().into(),
            view: ListingView::default(),
            track_changes: true,
        })
        .unwrap();
    listing
}

fn finish(listing: &mut Listing) {
    while listing.iterator.is_some() {
        listing.handle(Request::Advance).unwrap();
    }
}

fn sync(listing: &mut Listing) -> SyncOutcome {
    match listing.respond(Request::Sync).unwrap() {
        WorkerResponse::Synced(outcome) => outcome,
        other => panic!("unexpected response {other:?}"),
    }
}

fn visible(listing: &Listing) -> Vec<String> {
    listing
        .visible
        .iter()
        .map(|index| listing.entries[*index].name.to_string_lossy().into_owned())
        .collect()
}

fn settle() {
    std::thread::sleep(Duration::from_millis(200));
}

#[test]
#[ignore = "uses ReadDirectoryChangesW on a real folder"]
fn a_file_created_after_open_is_applied_by_sync() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
    let mut listing = open_tracked(dir.path());
    finish(&mut listing);
    assert!(listing.tracker.is_some());
    let before = listing.revision.max(1);
    std::fs::write(dir.path().join("b.txt"), b"yy").unwrap();
    settle();
    let outcome = sync(&mut listing);
    assert_eq!((outcome.applied, outcome.full_reason), (1, None));
    assert_eq!(outcome.revision, before + 1);
    assert_eq!(visible(&listing), ["a.txt", "b.txt"]);
}

#[test]
#[ignore = "uses ReadDirectoryChangesW on a real folder"]
fn a_file_created_during_enumeration_is_applied_after_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    for index in 0..=BATCH_SIZE {
        std::fs::write(dir.path().join(format!("f{index:04}.txt")), b"").unwrap();
    }
    let mut listing = open_tracked(dir.path());
    assert!(listing.iterator.is_some());
    // Sorts before every listed name, so the running enumeration has
    // already passed its place and only the tracker can report it.
    std::fs::write(dir.path().join("a-new.txt"), b"x").unwrap();
    settle();
    let outcome = sync(&mut listing);
    assert_eq!((outcome.applied, outcome.full_reason), (0, None));
    finish(&mut listing);
    assert!(!visible(&listing).contains(&"a-new.txt".to_owned()));
    let outcome = sync(&mut listing);
    assert_eq!((outcome.applied, outcome.full_reason), (1, None));
    assert_eq!(visible(&listing)[0], "a-new.txt");
    assert_eq!(outcome.total, BATCH_SIZE + 2);
}

#[test]
#[ignore = "uses ReadDirectoryChangesW on a real folder"]
fn renaming_the_watched_folder_requires_full() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("w");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("a.txt"), b"x").unwrap();
    let mut listing = open_tracked(&root);
    finish(&mut listing);
    let renamed = parent.path().join("w2");
    std::fs::rename(&root, &renamed).unwrap();
    std::fs::write(renamed.join("b.txt"), b"x").unwrap();
    settle();
    let before = listing.revision.max(1);
    let outcome = sync(&mut listing);
    assert_eq!(outcome.full_reason, Some(FullReason::RootChanged));
    assert_eq!((outcome.applied, outcome.revision), (0, before));
    assert_eq!(visible(&listing), ["a.txt"]);
}

#[test]
#[ignore = "uses ReadDirectoryChangesW on a real folder"]
fn a_case_only_rename_leaves_one_row() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
    let mut listing = open_tracked(dir.path());
    finish(&mut listing);
    std::fs::rename(dir.path().join("a.txt"), dir.path().join("A.txt")).unwrap();
    settle();
    let outcome = sync(&mut listing);
    assert_eq!(outcome.full_reason, None);
    assert_eq!(visible(&listing), ["A.txt"]);
    assert_eq!(outcome.total, 1);
}

#[test]
#[ignore = "uses ReadDirectoryChangesW on a real folder"]
fn a_changed_file_gets_the_row_a_fresh_read_gives() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
    std::fs::write(dir.path().join("b.txt"), b"yy").unwrap();
    std::fs::create_dir(dir.path().join("folder")).unwrap();
    let mut listing = open_tracked(dir.path());
    finish(&mut listing);
    std::thread::sleep(Duration::from_millis(50));
    std::fs::write(dir.path().join("a.txt"), vec![1u8; 4_097]).unwrap();
    std::fs::write(dir.path().join("c.txt"), b"zzz").unwrap();
    std::fs::remove_file(dir.path().join("b.txt")).unwrap();
    settle();
    let outcome = sync(&mut listing);
    assert_eq!((outcome.applied, outcome.full_reason), (3, None));
    let mut fresh = open_tracked(dir.path());
    finish(&mut fresh);
    let rows = |listing: &Listing| {
        listing
            .batch(0, BATCH_SIZE)
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| {
                (
                    entry.name,
                    entry.size_bytes,
                    entry.modified_at_ms,
                    entry.kind,
                )
            })
            .collect::<Vec<_>>()
    };
    let synced = rows(&listing);
    assert_eq!(synced, rows(&fresh));
    assert_eq!(synced.len(), 3);
    let a = synced.iter().find(|row| row.0 == "a.txt").unwrap();
    assert_eq!(a.1, Some(4_097));
}
