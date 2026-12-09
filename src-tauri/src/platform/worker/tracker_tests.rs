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
fn changes_made_before_start_returns_are_not_lost() {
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
