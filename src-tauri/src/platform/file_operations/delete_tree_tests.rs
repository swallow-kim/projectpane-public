//! D1: the delete engine. Every fixture lives in a `tempfile::tempdir()`, and
//! every path a test deletes is built from that folder's path. Recycle tests
//! run the engine with a stand-in for `recycle_batch` that deletes nothing;
//! only the `#[ignore]` test at the end recycles, and only the items it made
//! in its own fixture folder.
use super::{
    capture_source,
    copy_file2::HRESULT_SHARING_VIOLATION,
    copy_scheduler::CopySink,
    copy_scheduler_tests::{Recorded, replay},
    delete_tree::{
        DeleteMode, HR_CANCELLED, HR_CHANGED, HR_NOT_EMPTY, HR_NOT_SUPPORTED, MAX_ROOT_FAILURES,
        ROOT_BATCH, RecycleBatch, delete_roots, delete_roots_with,
    },
    execute::Apartment,
    recycle::in_recycle_bin,
    recycle_root::{Judgement, post_delete_judgement, recycle_batch, root_sink},
    stream_copy::E_FAIL,
};
use crate::domain::{
    EntryKind, Fault, FaultCode,
    operations::{ItemOutcome, ItemStatus, OperationSource},
};
use std::{
    cell::RefCell,
    fs::{self, File, OpenOptions},
    io,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Instant,
};
use windows::{
    Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName, TSF_DELETE_RECYCLE_IF_POSSIBLE},
    core::HSTRING,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
};

/// When a `DeleteSink` sets its cancel flag.
#[derive(Clone, Copy)]
enum CancelOn {
    /// On the first `removed` call.
    FirstRemoved,
    /// On the first `root_done` call.
    FirstRootDone,
}

/// A `CopySink` that records every call in order (the copy tests'
/// `Recorded`) and sums `removed`. It can set a cancel flag on its first
/// `removed` or `root_done`, and run a check when the intents arrive: an
/// error from the check is returned in place of recording them.
#[derive(Default)]
struct DeleteSink<'a> {
    records: Mutex<Vec<Recorded>>,
    removed: AtomicU64,
    cancel: Option<(CancelOn, &'a AtomicBool)>,
    on_intents: Option<Box<dyn Fn() -> Result<(), Fault> + Sync + 'a>>,
}

impl<'a> DeleteSink<'a> {
    fn cancel_on(on: CancelOn, cancel: &'a AtomicBool) -> Self {
        Self {
            cancel: Some((on, cancel)),
            ..Self::default()
        }
    }

    fn on_intents(check: impl Fn() -> Result<(), Fault> + Sync + 'a) -> Self {
        Self {
            on_intents: Some(Box::new(check)),
            ..Self::default()
        }
    }

    fn records(&self) -> Vec<Recorded> {
        self.records.lock().unwrap().clone()
    }

    fn removed(&self) -> u64 {
        self.removed.load(Ordering::Acquire)
    }

    fn set_cancel(&self, on: CancelOn) {
        if let Some((when, cancel)) = self.cancel
            && matches!(
                (when, on),
                (CancelOn::FirstRemoved, CancelOn::FirstRemoved)
                    | (CancelOn::FirstRootDone, CancelOn::FirstRootDone)
            )
        {
            cancel.store(true, Ordering::Release);
        }
    }
}

impl CopySink for DeleteSink<'_> {
    fn intents(&self, batch: &[(&str, &str)]) -> Result<(), Fault> {
        if let Some(check) = &self.on_intents {
            check()?;
        }
        let pairs = batch
            .iter()
            .map(|&(source, destination)| (source.to_owned(), destination.to_owned()))
            .collect();
        self.records.lock().unwrap().push(Recorded::Intents(pairs));
        Ok(())
    }

    fn outcome(&self, item: ItemOutcome) -> Result<(), Fault> {
        self.records.lock().unwrap().push(Recorded::Outcome(item));
        Ok(())
    }

    fn root_done(&self, index: u64) -> Result<(), Fault> {
        let mut records = self.records.lock().unwrap();
        let first = !records
            .iter()
            .any(|record| matches!(record, Recorded::RootDone(_)));
        records.push(Recorded::RootDone(index));
        drop(records);
        if first {
            self.set_cancel(CancelOn::FirstRootDone);
        }
        Ok(())
    }

    fn removed(&self, entries: u64) {
        if self.removed.fetch_add(entries, Ordering::AcqRel) == 0 {
            self.set_cancel(CancelOn::FirstRemoved);
        }
    }
}

/// The records in a compact form: `intents <n>`, `<leaf name> <status>
/// <hresult in hex>`, or `done <index>`.
fn shape(records: &[Recorded]) -> Vec<String> {
    records
        .iter()
        .map(|record| match record {
            Recorded::Intents(pairs) => format!("intents {}", pairs.len()),
            Recorded::Outcome(item) => {
                format!(
                    "{} {:?} {:x}",
                    leaf(&item.source),
                    item.status,
                    item.hresult
                )
            }
            Recorded::RootDone(index) => format!("done {index}"),
        })
        .collect()
}

fn leaf(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
}

/// The outcomes recorded for the roots themselves, in order.
fn root_outcomes(records: &[Recorded]) -> Vec<ItemOutcome> {
    records
        .iter()
        .filter_map(|record| match record {
            Recorded::Outcome(item) if item.destination.is_some() => Some(item.clone()),
            _ => None,
        })
        .collect()
}

/// The size of each `intents` call, in order.
fn intent_calls(records: &[Recorded]) -> Vec<usize> {
    records
        .iter()
        .filter_map(|record| match record {
            Recorded::Intents(pairs) => Some(pairs.len()),
            _ => None,
        })
        .collect()
}

/// Checks the records against the journal reader's rules (the copy tests'
/// `replay`), and that every intent and root outcome names the root itself
/// on both sides. Returns the intents left without an outcome.
fn checked(records: &[Recorded], roots: &[OperationSource]) -> Vec<(String, String)> {
    for record in records {
        match record {
            Recorded::Intents(pairs) => assert!(pairs.iter().all(|(source, target)| {
                source == target && roots.iter().any(|root| &root.path == source)
            })),
            Recorded::Outcome(item) => {
                if let Some(destination) = &item.destination {
                    assert_eq!(destination, &item.source);
                } else {
                    assert_eq!(item.status, ItemStatus::Failed, "{item:?}");
                }
            }
            Recorded::RootDone(_) => {}
        }
    }
    let paths: Vec<String> = roots.iter().map(|root| root.path.clone()).collect();
    replay(records, &paths)
}

fn source(path: &Path) -> OperationSource {
    capture_source(path.to_str().unwrap()).unwrap()
}

/// Writes `path`, creating its folders.
fn write(path: &Path, bytes: &[u8]) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    path.to_owned()
}

fn gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

/// A junction `link` to `target`, as the `size_scan` tests make one.
fn junction(link: &Path, target: &Path) {
    let created = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(created.success());
}

fn is_junction(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

/// Holds `path` (a file or a folder) open with no sharing: until the handle
/// drops, no other open may read, write or delete it. Tests drop it before
/// their temporary folder.
fn lock(path: &Path) -> File {
    OpenOptions::new()
        .read(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .unwrap()
}

/// The files directly in `folder`.
fn count(folder: &Path) -> usize {
    fs::read_dir(folder).unwrap().count()
}

fn permanent(
    roots: &[OperationSource],
    cancel: &AtomicBool,
    sink: &dyn CopySink,
) -> Result<(), Fault> {
    delete_roots(
        &mut roots.iter().cloned().map(Ok),
        DeleteMode::Permanent,
        0,
        cancel,
        sink,
    )
}

/// A recycle request the Permanent tests must never make.
fn no_recycle(_: &[&OperationSource], _: usize, _: &AtomicBool) -> (Vec<Judgement>, i32) {
    panic!("Permanent never asks Windows to recycle")
}

/// Runs a Recycle delete of `roots` with `fake` in place of `recycle_batch`.
fn recycle_with(
    roots: &[OperationSource],
    fake: &mut RecycleBatch,
    cancel: &AtomicBool,
    sink: &dyn CopySink,
) -> Result<(), Fault> {
    delete_roots_with(
        &mut roots.iter().cloned().map(Ok),
        DeleteMode::Recycle,
        0,
        cancel,
        sink,
        fake,
        MAX_ROOT_FAILURES,
    )
}

/// A stand-in for `recycle_batch` that deletes nothing: each call records
/// the paths it was given in `calls` and returns the next of `replies`.
fn scripted<'a>(
    replies: Vec<(Vec<Judgement>, i32)>,
    calls: &'a RefCell<Vec<Vec<String>>>,
) -> impl FnMut(&[&OperationSource], usize, &AtomicBool) -> (Vec<Judgement>, i32) + 'a {
    let mut replies = replies.into_iter();
    move |batch: &[&OperationSource], _: usize, _: &AtomicBool| {
        calls
            .borrow_mut()
            .push(batch.iter().map(|root| root.path.clone()).collect());
        replies.next().expect("an unexpected recycle request")
    }
}

const CHANGED: Judgement = Some((ItemStatus::Changed, 0));

/// Loose files `names` in `temp`, captured in order.
fn loose(temp: &Path, names: &[&str]) -> (Vec<PathBuf>, Vec<OperationSource>) {
    let paths: Vec<PathBuf> = names
        .iter()
        .map(|name| write(&temp.join(name), name.as_bytes()))
        .collect();
    let roots = paths.iter().map(|path| source(path)).collect();
    (paths, roots)
}

#[test]
fn permanent_removes_a_nested_tree() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    for file in ["1.txt", "a/2.txt", "a/3.txt", "a/b/4.txt", "a/b/c/5.txt"] {
        write(&root.join(file), file.as_bytes());
    }
    let roots = [source(&root)];
    let sink = DeleteSink::default();

    permanent(&roots, &AtomicBool::new(false), &sink).unwrap();

    assert!(gone(&root));
    let records = sink.records();
    assert_eq!(shape(&records), ["intents 1", "root Changed 0", "done 0"]);
    assert!(checked(&records, &roots).is_empty());
    // Five files, the folders a, b and c, and the root.
    assert_eq!(sink.removed(), 9);
}

#[test]
fn permanent_removes_a_junction_without_touching_its_target() {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("target");
    let keep = write(&target.join("keep.txt"), b"keep");
    let root = temp.path().join("root");
    write(&root.join("own.txt"), b"own");
    junction(&root.join("link"), &target);
    let roots = [source(&root)];
    let sink = DeleteSink::default();

    permanent(&roots, &AtomicBool::new(false), &sink).unwrap();

    assert!(gone(&root));
    assert_eq!(fs::read(&keep).unwrap(), b"keep");
    assert_eq!(count(&target), 1);
    assert_eq!(
        shape(&sink.records()),
        ["intents 1", "root Changed 0", "done 0"]
    );
}

#[test]
fn permanent_removes_read_only_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    for file in ["top.txt", "nested/inner.txt"] {
        let path = write(&root.join(file), b"read only");
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
    }
    let roots = [source(&root)];
    let sink = DeleteSink::default();

    permanent(&roots, &AtomicBool::new(false), &sink).unwrap();

    assert!(gone(&root));
    assert_eq!(
        shape(&sink.records()),
        ["intents 1", "root Changed 0", "done 0"]
    );
}

#[test]
fn permanent_reports_a_locked_file_and_keeps_its_parents() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    let locked = write(&root.join("a").join("locked.txt"), b"locked");
    let loose = write(&root.join("b.txt"), b"loose");
    let roots = [source(&root)];
    let sink = DeleteSink::default();
    let held = lock(&locked);

    let result = permanent(&roots, &AtomicBool::new(false), &sink);

    drop(held);
    result.unwrap();
    assert!(gone(&loose));
    assert!(root.join("a").is_dir());
    assert_eq!(fs::read(&locked).unwrap(), b"locked");
    let records = sink.records();
    assert_eq!(
        shape(&records),
        [
            "intents 1",
            "locked.txt Failed 80070020",
            "root Failed 80070091",
            "done 0"
        ]
    );
    let Recorded::Outcome(item) = &records[1] else {
        panic!("{records:?}");
    };
    assert_eq!(item.source, locked.to_str().unwrap());
    assert_eq!(item.destination, None);
    assert_eq!(item.hresult, HRESULT_SHARING_VIOLATION);
    assert_eq!(root_outcomes(&records)[0].hresult, HR_NOT_EMPTY);
    assert!(checked(&records, &roots).is_empty());
}

#[test]
fn permanent_stops_a_root_at_the_failure_limit() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    let files: Vec<PathBuf> = ["1.txt", "2.txt", "3.txt"]
        .iter()
        .map(|name| write(&root.join(name), name.as_bytes()))
        .collect();
    let roots = [source(&root)];
    let sink = DeleteSink::default();
    let held: Vec<File> = files.iter().map(|file| lock(file)).collect();

    let result = delete_roots_with(
        &mut roots.iter().cloned().map(Ok),
        DeleteMode::Permanent,
        0,
        &AtomicBool::new(false),
        &sink,
        &mut no_recycle,
        2,
    );

    drop(held);
    result.unwrap();
    assert!(files.iter().all(|file| file.is_file()));
    let records = sink.records();
    assert_eq!(
        shape(&records),
        [
            "intents 1",
            "1.txt Failed 80070020",
            "2.txt Failed 80070020",
            "root Failed 80070091",
            "done 0"
        ]
    );
    assert!(checked(&records, &roots).is_empty());
}

#[test]
fn permanent_refuses_a_replaced_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    write(&root.join("old.txt"), b"old");
    let roots = [source(&root)];
    fs::remove_dir_all(&root).unwrap();
    let replacement = write(&root.join("new.txt"), b"new");
    let sink = DeleteSink::default();

    permanent(&roots, &AtomicBool::new(false), &sink).unwrap();

    assert_eq!(fs::read(&replacement).unwrap(), b"new");
    let records = sink.records();
    assert_eq!(
        shape(&records),
        ["intents 1", "root Failed 800703ee", "done 0"]
    );
    assert_eq!(root_outcomes(&records)[0].hresult, HR_CHANGED);
}

#[test]
fn permanent_skips_a_missing_root() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, roots) = loose(temp.path(), &["gone.txt"]);
    fs::remove_file(&paths[0]).unwrap();
    let sink = DeleteSink::default();

    permanent(&roots, &AtomicBool::new(false), &sink).unwrap();

    assert_eq!(
        shape(&sink.records()),
        ["intents 1", "gone.txt Skipped 0", "done 0"]
    );
}

#[test]
fn cancel_before_a_root_removes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, roots) = loose(temp.path(), &["a.txt", "b.txt"]);
    let sink = DeleteSink::default();

    let result = permanent(&roots, &AtomicBool::new(true), &sink);

    assert_eq!(result.unwrap_err().code, FaultCode::Cancelled);
    assert!(sink.records().is_empty());
    assert!(paths.iter().all(|path| path.is_file()));
}

#[test]
fn cancel_inside_a_root_writes_its_outcome() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    for n in 0..600 {
        write(&root.join(format!("{n:03}.txt")), b"x");
    }
    let roots = [source(&root)];
    let cancel = AtomicBool::new(false);
    let sink = DeleteSink::cancel_on(CancelOn::FirstRemoved, &cancel);

    let result = permanent(&roots, &cancel, &sink);

    assert_eq!(result.unwrap_err().code, FaultCode::Cancelled);
    let records = sink.records();
    assert_eq!(shape(&records), ["intents 1", "root Unknown 800704c7"]);
    assert_eq!(root_outcomes(&records)[0].hresult, HR_CANCELLED);
    let left = count(&root);
    assert!(left >= 1);
    assert_eq!(left as u64 + sink.removed(), 600);
}

#[test]
fn permanent_writes_one_intent_batch_per_window() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, roots) = loose(temp.path(), &["a.txt", "b.txt", "c.txt"]);
    let sink = DeleteSink::default();

    permanent(&roots, &AtomicBool::new(false), &sink).unwrap();

    assert!(paths.iter().all(|path| gone(path)));
    let records = sink.records();
    assert_eq!(
        shape(&records),
        [
            "intents 3",
            "a.txt Changed 0",
            "done 0",
            "b.txt Changed 0",
            "done 1",
            "c.txt Changed 0",
            "done 2"
        ]
    );
    assert!(checked(&records, &roots).is_empty());

    let names: Vec<String> = (0..=ROOT_BATCH).map(|n| format!("{n:03}.bin")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (paths, roots) = loose(temp.path(), &names);
    let sink = DeleteSink::default();

    permanent(&roots, &AtomicBool::new(false), &sink).unwrap();

    assert!(paths.iter().all(|path| gone(path)));
    let records = sink.records();
    assert_eq!(intent_calls(&records), [ROOT_BATCH, 1]);
    assert_eq!(root_outcomes(&records).len(), ROOT_BATCH + 1);
    assert!(checked(&records, &roots).is_empty());
}

#[test]
fn permanent_cancel_between_roots_skips_the_rest_of_the_window() {
    let temp = tempfile::tempdir().unwrap();
    let (paths, roots) = loose(temp.path(), &["a.txt", "b.txt", "c.txt"]);
    let cancel = AtomicBool::new(false);
    let sink = DeleteSink::cancel_on(CancelOn::FirstRootDone, &cancel);

    let result = permanent(&roots, &cancel, &sink);

    assert_eq!(result.unwrap_err().code, FaultCode::Cancelled);
    assert!(gone(&paths[0]));
    assert!(paths[1].is_file() && paths[2].is_file());
    let records = sink.records();
    assert_eq!(
        shape(&records),
        [
            "intents 3",
            "a.txt Changed 0",
            "done 0",
            "b.txt Skipped 800704c7",
            "c.txt Skipped 800704c7"
        ]
    );
    assert!(checked(&records, &roots).is_empty());
}

#[test]
fn the_intent_is_written_before_anything_is_removed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    let files: Vec<PathBuf> = ["1.txt", "a/2.txt", "a/b/3.txt"]
        .iter()
        .map(|file| write(&root.join(file), file.as_bytes()))
        .collect();
    let roots = [source(&root)];
    let seen = AtomicBool::new(false);
    let sink = DeleteSink::on_intents(|| {
        assert!(files.iter().all(|file| file.is_file()));
        seen.store(true, Ordering::Release);
        Ok(())
    });

    permanent(&roots, &AtomicBool::new(false), &sink).unwrap();

    assert!(seen.load(Ordering::Acquire));
    assert!(gone(&root));

    let root = temp.path().join("kept");
    let files: Vec<PathBuf> = ["1.txt", "a/2.txt"]
        .iter()
        .map(|file| write(&root.join(file), file.as_bytes()))
        .collect();
    let roots = [source(&root)];
    let sink = DeleteSink::on_intents(|| Err(Fault::new(FaultCode::Busy)));

    let result = permanent(&roots, &AtomicBool::new(false), &sink);

    assert_eq!(result.unwrap_err(), Fault::new(FaultCode::Busy));
    assert!(files.iter().all(|file| file.is_file()));
    assert!(sink.records().is_empty());
    assert_eq!(sink.removed(), 0);
}

#[test]
fn recycle_refuses_unsupported_roots_without_calling_windows() {
    let temp = tempfile::tempdir().unwrap();
    // A root in a drive's Recycle Bin, spelled as `recycle_tests` spells one.
    // It is refused by its path alone, before anything is opened.
    let mut in_bin = source(&write(&temp.path().join("owned.txt"), b"owned"));
    in_bin.path = format!("{}$Recycle.Bin\\owned-fixture", &in_bin.path[..3]);
    assert!(in_recycle_bin(&in_bin.path));
    let target = temp.path().join("target");
    let keep = write(&target.join("keep.txt"), b"keep");
    let linked = temp.path().join("linked");
    let own = write(&linked.join("own.txt"), b"own");
    junction(&linked.join("link"), &target);
    let roots = [in_bin, source(&linked)];
    let calls = RefCell::default();
    let mut fake = scripted(vec![], &calls);
    let sink = DeleteSink::default();

    recycle_with(&roots, &mut fake, &AtomicBool::new(false), &sink).unwrap();

    assert!(calls.borrow().is_empty());
    let records = sink.records();
    assert_eq!(
        shape(&records),
        [
            "intents 2",
            "owned-fixture Failed 80070032",
            "done 0",
            "linked Failed 80070032",
            "done 1"
        ]
    );
    assert!(
        root_outcomes(&records)
            .iter()
            .all(|item| item.hresult == HR_NOT_SUPPORTED)
    );
    assert_eq!(fs::read(&own).unwrap(), b"own");
    assert!(is_junction(&linked.join("link")));
    assert_eq!(fs::read(&keep).unwrap(), b"keep");
}

#[test]
fn recycle_fails_a_root_whose_scan_could_not_finish() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    write(&root.join("sub").join("inner.txt"), b"inner");
    write(&root.join("top.txt"), b"top");
    let roots = [source(&root)];
    let calls = RefCell::default();
    let mut fake = scripted(vec![], &calls);
    let sink = DeleteSink::default();
    let held = lock(&root.join("sub"));

    let result = recycle_with(&roots, &mut fake, &AtomicBool::new(false), &sink);

    drop(held);
    result.unwrap();
    assert!(calls.borrow().is_empty());
    assert_eq!(
        shape(&sink.records()),
        ["intents 1", "root Failed 80070020", "done 0"]
    );
    assert!(root.join("sub").join("inner.txt").is_file());
}

#[test]
fn recycle_window_continues_after_one_root_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let (_, roots) = loose(temp.path(), &["a.txt", "b.txt", "c.txt"]);
    let calls = RefCell::default();
    let mut fake = scripted(
        vec![
            (
                vec![Some((ItemStatus::Failed, HR_NOT_SUPPORTED)), None, None],
                E_FAIL,
            ),
            (vec![CHANGED, CHANGED], 0),
        ],
        &calls,
    );
    let sink = DeleteSink::default();

    recycle_with(&roots, &mut fake, &AtomicBool::new(false), &sink).unwrap();

    let paths: Vec<String> = roots.iter().map(|root| root.path.clone()).collect();
    assert_eq!(*calls.borrow(), [paths.clone(), paths[1..].to_vec()]);
    let records = sink.records();
    assert_eq!(
        shape(&records),
        [
            "intents 3",
            "a.txt Failed 80070032",
            "done 0",
            "b.txt Changed 0",
            "done 1",
            "c.txt Changed 0",
            "done 2"
        ]
    );
    assert!(checked(&records, &roots).is_empty());
}

#[test]
fn recycle_window_writes_outcomes_in_capture_order() {
    let temp = tempfile::tempdir().unwrap();
    let (_, roots) = loose(temp.path(), &["a.txt", "b.txt", "c.txt"]);
    let calls = RefCell::default();
    let mut fake = scripted(
        vec![(vec![CHANGED, None, CHANGED], E_FAIL), (vec![CHANGED], 0)],
        &calls,
    );
    let sink = DeleteSink::default();

    recycle_with(&roots, &mut fake, &AtomicBool::new(false), &sink).unwrap();

    assert_eq!(calls.borrow().len(), 2);
    assert_eq!(calls.borrow()[1], [roots[1].path.clone()]);
    let records = sink.records();
    assert_eq!(
        shape(&records),
        [
            "intents 3",
            "a.txt Changed 0",
            "done 0",
            "b.txt Changed 0",
            "done 1",
            "c.txt Changed 0",
            "done 2"
        ]
    );
    assert!(checked(&records, &roots).is_empty());
}

#[test]
fn recycle_window_fails_every_root_when_nothing_was_judged() {
    let temp = tempfile::tempdir().unwrap();
    let (_, roots) = loose(temp.path(), &["a.txt", "b.txt"]);
    let calls = RefCell::default();
    let mut fake = scripted(vec![(vec![None, None], E_FAIL)], &calls);
    let sink = DeleteSink::default();

    recycle_with(&roots, &mut fake, &AtomicBool::new(false), &sink).unwrap();

    assert_eq!(calls.borrow().len(), 1);
    assert_eq!(
        shape(&sink.records()),
        [
            "intents 2",
            "a.txt Failed 80004005",
            "done 0",
            "b.txt Failed 80004005",
            "done 1"
        ]
    );
}

#[test]
fn recycle_cancel_skips_the_unjudged_roots() {
    let temp = tempfile::tempdir().unwrap();
    let (_, roots) = loose(temp.path(), &["a.txt", "b.txt", "c.txt"]);
    let mut calls = 0;
    let mut fake = |_: &[&OperationSource], _: usize, cancel: &AtomicBool| {
        calls += 1;
        cancel.store(true, Ordering::Release);
        (vec![CHANGED, None, None], 0)
    };
    let sink = DeleteSink::default();

    let result = recycle_with(&roots, &mut fake, &AtomicBool::new(false), &sink);

    assert_eq!(result.unwrap_err().code, FaultCode::Cancelled);
    assert_eq!(calls, 1);
    let records = sink.records();
    assert_eq!(
        shape(&records),
        [
            "intents 3",
            "a.txt Changed 0",
            "done 0",
            "b.txt Skipped 800704c7",
            "c.txt Skipped 800704c7"
        ]
    );
    assert!(checked(&records, &roots).is_empty());
}

fn shell(path: &Path) -> IShellItem {
    // SAFETY: COM category 8: tests hold an initialized STA and a live UTF-16
    // path for this synchronous call; the returned interface stays on this thread.
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None) }.unwrap()
}

#[test]
fn root_sink_refuses_children_missing_recycle_flag_and_changed_roots() {
    let _apartment = Apartment::initialize().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let plain = write(&temp.path().join("plain.txt"), b"plain");
    let folder = temp.path().join("folder");
    let child = write(&folder.join("child.txt"), b"child");
    let changed = write(&temp.path().join("changed.txt"), b"original");
    let later = write(&temp.path().join("later.txt"), b"later");
    let roots: Vec<OperationSource> = [&plain, &folder, &changed, &later]
        .into_iter()
        .map(|path| source(path))
        .collect();
    fs::rename(&changed, temp.path().join("held.txt")).unwrap();
    fs::write(&changed, b"replacement").unwrap();
    let batch: Vec<&OperationSource> = roots.iter().collect();
    let (sink, state) = root_sink(&batch);
    let cancel = AtomicBool::new(false);
    let flag = TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32;

    state.with_cancel(&cancel, || {
        // SAFETY: COM category 8: the sink and the items are live interfaces
        // on this STA. These direct callbacks delete nothing.
        unsafe {
            assert!(sink.PreDeleteItem(0, &shell(&plain)).is_err());
            assert!(sink.PreDeleteItem(flag, &shell(&child)).is_err());
            assert!(sink.PreDeleteItem(flag, &shell(&changed)).is_err());
            cancel.store(true, Ordering::Release);
            assert!(sink.PreDeleteItem(flag, &shell(&later)).is_err());
            cancel.store(false, Ordering::Release);
            assert!(sink.PreDeleteItem(flag, &shell(&later)).is_ok());
        }
    });

    assert_eq!(
        state.judgements(),
        [
            Some((ItemStatus::Failed, HR_NOT_SUPPORTED)),
            Some((ItemStatus::Failed, HR_NOT_SUPPORTED)),
            Some((ItemStatus::Failed, HR_CHANGED)),
            None
        ]
    );
    assert_eq!(fs::read(&plain).unwrap(), b"plain");
    assert_eq!(fs::read(&child).unwrap(), b"child");
    assert_eq!(fs::read(&changed).unwrap(), b"replacement");
    assert_eq!(fs::read(&later).unwrap(), b"later");
}

#[test]
fn root_sink_confirms_a_recycled_folder_by_identity() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    write(&root.join("inner.txt"), b"inner");
    let captured = source(&root);
    // A `$Recycle.Bin`-shaped folder inside the temporary folder. A drive's
    // real bin is `X:\$Recycle.Bin`, so this one is declared the bin here.
    let bin = temp.path().join("$Recycle.Bin");
    let user = bin.join("S-1-5-21-0");
    fs::create_dir_all(&user).unwrap();
    let bin = source(&bin).path;
    let in_bin = |path: &str| Path::new(path).starts_with(&bin);
    let moved = user.join("$RD1TEST");
    fs::rename(&root, &moved).unwrap();
    let moved = moved.to_str().unwrap();

    assert_eq!(
        post_delete_judgement(&captured, 0, Some(moved), &in_bin),
        (ItemStatus::Changed, 0)
    );
    // Only a drive's own bin counts when Windows reports the new location.
    assert_eq!(
        post_delete_judgement(&captured, 0, Some(moved), &in_recycle_bin),
        (ItemStatus::Unknown, 0)
    );
    assert_eq!(
        post_delete_judgement(&captured, E_FAIL, Some(moved), &in_bin),
        (ItemStatus::Failed, E_FAIL)
    );
    let other = write(&user.join("$RD1OTHER.txt"), b"other");
    assert_eq!(
        post_delete_judgement(&captured, 0, other.to_str(), &in_bin),
        (ItemStatus::Unknown, 0)
    );
    assert_eq!(
        post_delete_judgement(&captured, 0, None, &in_bin),
        (ItemStatus::Unknown, 0)
    );
    fs::create_dir(&root).unwrap();
    assert_eq!(
        post_delete_judgement(&captured, 0, Some(moved), &in_bin),
        (ItemStatus::Unknown, 0)
    );
    assert_eq!(
        fs::read(Path::new(moved).join("inner.txt")).unwrap(),
        b"inner"
    );
}

/// Recycles a 3,000-file folder and 100 loose files through Windows in one
/// call, more than the old limits (about 60 files, 2,047 items in a folder).
/// `PROJECTPANE_DELETE_FIXTURE` must name a new, empty folder under %TEMP%;
/// only items this test creates there are recycled, and `sentinel.txt` stays.
/// It also hands Windows one root that `PreDeleteItem` refuses, ahead of two
/// more, and records whether Windows went on with them. The recycled items
/// stay in the Recycle Bin; `delete-result.json` in the fixture lists them.
#[test]
#[ignore = "requires fresh PROJECTPANE_DELETE_FIXTURE; recycles only its owned items"]
fn real_recycle_moves_more_than_the_old_limits() {
    let fixture = PathBuf::from(
        std::env::var_os("PROJECTPANE_DELETE_FIXTURE").expect("explicit owned fixture"),
    );
    assert!(fixture.is_absolute());
    assert!(
        !fixture
            .components()
            .any(|part| part == Component::ParentDir)
    );
    let folder = source(&fixture);
    assert_eq!(folder.kind, EntryKind::Folder);
    let temp = source(&std::env::temp_dir()).path.to_lowercase();
    let under = folder.path.to_lowercase();
    assert!(
        Path::new(&under).starts_with(&temp) && under.len() > temp.len(),
        "the fixture must be a folder under %TEMP%"
    );
    assert_eq!(count(&fixture), 0, "the fixture folder must be empty");
    let fixture = PathBuf::from(&folder.path);

    let bulk = fixture.join("bulk");
    for n in 0..3000 {
        write(
            &bulk.join(format!("item-{n:04}.txt")),
            n.to_string().as_bytes(),
        );
    }
    let files: Vec<PathBuf> = (0..100)
        .map(|n| write(&fixture.join(format!("loose-{n:03}.txt")), b"loose"))
        .collect();
    let sentinel = write(&fixture.join("sentinel.txt"), b"untouched");
    let roots: Vec<OperationSource> = std::iter::once(&bulk)
        .chain(&files)
        .map(|path| source(path))
        .collect();
    let sink = DeleteSink::default();
    let started = Instant::now();

    let result = delete_roots(
        &mut roots.iter().cloned().map(Ok),
        DeleteMode::Recycle,
        0,
        &AtomicBool::new(false),
        &sink,
    );

    let elapsed = started.elapsed();
    let records = sink.records();
    let outcomes = root_outcomes(&records);
    let mut report = serde_json::json!({
        "elapsedMs": elapsed.as_millis() as u64,
        "result": format!("{result:?}"),
        "intentCalls": intent_calls(&records),
        "outcomes": outcomes.len(),
        "changed": outcomes.iter().filter(|item| item.status == ItemStatus::Changed).count(),
        "nonChanged": outcomes
            .iter()
            .filter(|item| item.status != ItemStatus::Changed)
            .map(|item| format!("{} {:?} {:x}", item.source, item.status, item.hresult))
            .collect::<Vec<_>>(),
        "recycledNames": roots.iter().map(|root| leaf(&root.path).to_owned()).collect::<Vec<_>>(),
    });
    let save = |report: &serde_json::Value| {
        fs::write(
            fixture.join("delete-result.json"),
            serde_json::to_vec_pretty(report).unwrap(),
        )
        .unwrap();
    };
    save(&report);
    result.unwrap();
    assert_eq!(outcomes.len(), 101);
    assert!(
        outcomes
            .iter()
            .all(|item| (item.status, item.hresult) == (ItemStatus::Changed, 0)),
        "{outcomes:?}"
    );
    assert!(checked(&records, &roots).is_empty());
    assert!(gone(&bulk) && files.iter().all(|file| gone(file)));
    assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");

    // A root replaced after its capture is refused by `PreDeleteItem`; the two
    // roots behind it show whether Windows went on with the request.
    let refused = write(&fixture.join("probe-replaced.txt"), b"original");
    let probes = [
        source(&refused),
        source(&write(&fixture.join("probe-after-1.txt"), b"after")),
        source(&write(&fixture.join("probe-after-2.txt"), b"after")),
    ];
    fs::rename(&refused, fixture.join("probe-held.txt")).unwrap();
    fs::write(&refused, b"replacement").unwrap();
    let apartment = Apartment::initialize().unwrap();
    let batch: Vec<&OperationSource> = probes.iter().collect();
    let (judged, hresult) = recycle_batch(&batch, 0, &AtomicBool::new(false));
    drop(apartment);
    report["probe"] = serde_json::json!({
        "judgements": judged.iter().map(|judgement| format!("{judgement:x?}")).collect::<Vec<_>>(),
        "performHresult": format!("{hresult:x}"),
        "afterRefusal": if judged[1..].iter().all(Option::is_some) { "continued" } else { "stopped" },
        "probeAfterRecycled": probes[1..].iter().map(|probe| gone(Path::new(&probe.path))).collect::<Vec<_>>(),
    });
    save(&report);
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    assert_eq!(judged[0], Some((ItemStatus::Failed, HR_CHANGED)));
    assert_eq!(fs::read(&refused).unwrap(), b"replacement");
    assert_eq!(
        fs::read(fixture.join("probe-held.txt")).unwrap(),
        b"original"
    );
    assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
}
