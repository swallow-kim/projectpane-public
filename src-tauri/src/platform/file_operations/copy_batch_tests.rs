//! D1 batching: one durable intent barrier covers a batch, and nothing in the
//! target changes before `on_intents` returns.
use super::{
    capture_source, copy_root,
    stream_copy::{E_ABORT, E_FAIL},
};
use crate::domain::{
    FaultCode,
    operations::{ItemOutcome, ItemStatus, OperationSource},
};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

/// A %TEMP% source folder `X` and an empty target folder.
struct Fixture {
    _root: tempfile::TempDir,
    x: OperationSource,
    target: OperationSource,
}
impl Fixture {
    fn new(files: &[String]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let x = root.path().join("X");
        let target = root.path().join("target");
        fs::create_dir(&x).unwrap();
        fs::create_dir(&target).unwrap();
        for name in files {
            fs::write(x.join(name), name.as_bytes()).unwrap();
        }
        Self {
            x: capture_source(x.to_str().unwrap()).unwrap(),
            target: capture_source(target.to_str().unwrap()).unwrap(),
            _root: root,
        }
    }
    /// A source child of `X`, spelled as the engine reports it.
    fn source(&self, leaf: &str) -> String {
        Path::new(&self.x.path)
            .join(leaf)
            .to_str()
            .unwrap()
            .to_owned()
    }
    /// The copy of a child of `X` in the target.
    fn copied(&self, leaf: &str) -> PathBuf {
        Path::new(&self.target.path).join("X").join(leaf)
    }
    /// Holds a source child open with no sharing, so opening it fails.
    fn lock(&self, leaf: &str) -> File {
        OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(self.source(leaf))
            .unwrap()
    }
}
fn names(leaves: &[&str]) -> Vec<String> {
    leaves.iter().map(|&leaf| leaf.to_owned()).collect()
}
fn numbered(count: usize) -> Vec<String> {
    (0..count).map(|n| format!("{n:03}.txt")).collect()
}
/// (source leaf, status, HRESULT) of each outcome, in order.
fn summary(outcomes: &[ItemOutcome]) -> Vec<(String, ItemStatus, i32)> {
    outcomes
        .iter()
        .map(|item| {
            let leaf = Path::new(&item.source).file_name().unwrap();
            (leaf.to_str().unwrap().to_owned(), item.status, item.hresult)
        })
        .collect()
}
fn expected(items: &[(&str, ItemStatus, i32)]) -> Vec<(String, ItemStatus, i32)> {
    items
        .iter()
        .map(|&(leaf, status, hresult)| (leaf.to_owned(), status, hresult))
        .collect()
}

#[test]
fn one_barrier_covers_a_batch_of_up_to_64_entries() {
    let f = Fixture::new(&numbered(130));
    let mut lengths = Vec::new();
    copy_root(
        &f.x,
        &f.target,
        None,
        false,
        &AtomicBool::new(false),
        |batch: &[(&str, &str)]| {
            lengths.push(batch.len());
            Ok(())
        },
        |_| Ok(()),
    )
    .unwrap();
    assert!(lengths.iter().all(|n| (1..=64).contains(n)), "{lengths:?}");
    // The root's create, 130 files, and the root's finalize.
    assert_eq!(lengths.iter().sum::<usize>(), 132);
    assert!(lengths.len() <= 8, "{lengths:?}");
}

#[test]
fn prepared_entries_change_nothing_before_on_intents_returns() {
    let files = numbered(70);
    let f = Fixture::new(&files);
    let mut named = HashSet::new();
    let mut existing = Vec::new();
    copy_root(
        &f.x,
        &f.target,
        None,
        false,
        &AtomicBool::new(false),
        |batch: &[(&str, &str)]| {
            for &(_, destination) in batch {
                // A folder's finalize intent repeats the destination its create
                // intent named in an earlier batch; that folder exists by design.
                if named.insert(destination.to_owned()) && fs::symlink_metadata(destination).is_ok()
                {
                    existing.push(destination.to_owned());
                }
            }
            Ok(())
        },
        |_| Ok(()),
    )
    .unwrap();
    assert!(existing.is_empty(), "{existing:?}");
    for name in &files {
        assert_eq!(fs::read(f.copied(name)).unwrap(), name.as_bytes());
    }
}

#[test]
fn entries_after_a_failure_in_a_batch_get_failed_e_abort_without_change() {
    let f = Fixture::new(&names(&["a.txt", "b.txt", "c.txt", "d.txt"]));
    let raced = f.source("b.txt");
    let racer = f.copied("b.txt");
    let mut outcomes = Vec::new();
    let result = copy_root(
        &f.x,
        &f.target,
        None,
        false,
        &AtomicBool::new(false),
        |batch: &[(&str, &str)]| {
            if batch.iter().any(|&(source, _)| source == raced) {
                fs::write(&racer, b"racer").unwrap();
            }
            Ok(())
        },
        |item| {
            outcomes.push(item);
            Ok(())
        },
    );
    assert_eq!(result.unwrap_err().code, FaultCode::DestinationExists);
    let seen = summary(&outcomes);
    assert_eq!(
        seen[..5],
        expected(&[
            ("X", ItemStatus::Changed, 0),
            ("a.txt", ItemStatus::Changed, 0),
            ("b.txt", ItemStatus::Failed, E_FAIL),
            ("c.txt", ItemStatus::Failed, E_ABORT),
            ("d.txt", ItemStatus::Failed, E_ABORT),
        ])[..]
    );
    // X's finalize shares the batch here and is aborted. A stopped job that
    // never finalizes (Task 6) reports nothing more.
    assert!(seen.len() <= 6, "{seen:?}");
    if let Some(last) = seen.get(5) {
        assert_eq!(last, &expected(&[("X", ItemStatus::Failed, E_ABORT)])[0]);
    }
    assert!(!f.copied("c.txt").exists());
    assert!(!f.copied("d.txt").exists());
    assert_eq!(fs::read(&racer).unwrap(), b"racer");
}

#[test]
fn cancel_after_the_barrier_aborts_every_unstarted_entry() {
    let files = numbered(5);
    let f = Fixture::new(&files);
    let cancel = AtomicBool::new(false);
    let mut outcomes = Vec::new();
    let result = copy_root(
        &f.x,
        &f.target,
        None,
        false,
        &cancel,
        |batch: &[(&str, &str)]| {
            if batch.iter().any(|&(source, _)| Path::new(source).is_file()) {
                cancel.store(true, Ordering::Release);
            }
            Ok(())
        },
        |item| {
            outcomes.push(item);
            Ok(())
        },
    );
    assert_eq!(result.unwrap_err().code, FaultCode::Cancelled);
    let file_outcomes: Vec<_> = summary(&outcomes)
        .into_iter()
        .filter(|(leaf, ..)| leaf != "X")
        .collect();
    let aborted: Vec<_> = files
        .iter()
        .map(|name| (name.clone(), ItemStatus::Failed, E_ABORT))
        .collect();
    assert_eq!(file_outcomes, aborted);
    for name in &files {
        assert!(!f.copied(name).exists());
    }
}

#[test]
fn preparation_failure_discards_the_open_batch_without_records() {
    let f = Fixture::new(&names(&["a.txt", "b.txt"]));
    let _lock = f.lock("b.txt");
    let mut named = Vec::new();
    let mut outcomes = Vec::new();
    let result = copy_root(
        &f.x,
        &f.target,
        None,
        false,
        &AtomicBool::new(false),
        |batch: &[(&str, &str)]| {
            named.extend(batch.iter().map(|&(source, _)| source.to_owned()));
            Ok(())
        },
        |item| {
            outcomes.push(item);
            Ok(())
        },
    );
    assert!(result.is_err());
    assert_eq!(
        summary(&outcomes),
        expected(&[
            ("X", ItemStatus::Changed, 0),
            ("b.txt", ItemStatus::Failed, E_FAIL),
        ])
    );
    assert_eq!(
        outcomes[1].destination.as_deref(),
        f.copied("b.txt").to_str()
    );
    assert!(!named.contains(&f.source("a.txt")), "{named:?}");
    assert!(!f.copied("a.txt").exists());
}

#[test]
fn discarded_batch_releases_source_pins() {
    let f = Fixture::new(&names(&["a.txt", "b.txt"]));
    let _lock = f.lock("b.txt");
    let failed = f.source("b.txt");
    let sibling = f.source("a.txt");
    let mut sibling_writable = None;
    let result = copy_root(
        &f.x,
        &f.target,
        None,
        false,
        &AtomicBool::new(false),
        |_: &[(&str, &str)]| Ok(()),
        |item| {
            // Checked while the failure is reported: after `copy_root` returns,
            // every handle is gone anyway.
            if item.source == failed && item.status == ItemStatus::Failed {
                sibling_writable = Some(OpenOptions::new().write(true).open(&sibling).is_ok());
            }
            Ok(())
        },
    );
    assert!(result.is_err());
    assert_eq!(sibling_writable, Some(true));
}

#[test]
fn skip_items_keep_listing_order_without_intents() {
    let f = Fixture::new(&names(&["a.txt", "b.txt", "c.txt"]));
    let root = f.x.path.clone();
    let occupied = f.copied("b.txt");
    let mut occupied_written = false;
    let mut named = Vec::new();
    let mut outcomes = Vec::new();
    copy_root(
        &f.x,
        &f.target,
        None,
        true,
        &AtomicBool::new(false),
        |batch: &[(&str, &str)]| {
            named.extend(batch.iter().map(|&(source, _)| source.to_owned()));
            Ok(())
        },
        |item| {
            // `target\X` was just created; occupy one child name inside it.
            if item.source == root && item.status == ItemStatus::Changed && !occupied_written {
                fs::write(&occupied, b"occupied").unwrap();
                occupied_written = true;
            }
            outcomes.push(item);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(
        summary(&outcomes),
        expected(&[
            ("X", ItemStatus::Changed, 0),
            ("a.txt", ItemStatus::Changed, 0),
            ("b.txt", ItemStatus::Skipped, 0),
            ("c.txt", ItemStatus::Changed, 0),
            ("X", ItemStatus::Changed, 0),
        ])
    );
    assert!(!named.contains(&f.source("b.txt")), "{named:?}");
    assert_eq!(fs::read(&occupied).unwrap(), b"occupied");
}
