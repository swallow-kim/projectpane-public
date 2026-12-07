//! D3: the parallel scheduler. Workers share one durable intent barrier per
//! batch, a folder's metadata is applied only after all of its children, the
//! first failure stops new intents, and roots finish in capture order.
use super::{
    capture_source,
    copy_file2::{COPYFILE2_MIN_BYTES, HRESULT_FILE_EXISTS},
    copy_scheduler::{CopySink, EnginePlan, RunStats, copy_roots_with, detect_plan},
    stream_copy::{E_ABORT, E_FAIL, apply_basic, read_basic},
    volume_profile::{VolumeKey, VolumeKind, VolumeProfile},
};
use crate::domain::{
    Fault, FaultCode,
    operations::{ItemOutcome, ItemStatus, OperationSource},
};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, ThreadId},
    time::Duration,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_WRITE_ATTRIBUTES,
};

/// One `CopySink` call, in the order the scheduler made it.
#[derive(Clone, Debug)]
pub(super) enum Recorded {
    Intents(Vec<(String, String)>),
    Outcome(ItemOutcome),
    RootDone(u64),
}

/// A `CopySink` that records every call in one log and sums the copied bytes.
/// It can set a cancel flag right after it records a given number of
/// outcomes, or on the first copied bytes.
#[derive(Default)]
pub(super) struct RecordingSink<'a> {
    log: Mutex<Log>,
    cancel: Option<(CancelAt, &'a AtomicBool)>,
    bytes: AtomicU64,
}

/// When a `RecordingSink` sets its cancel flag.
#[derive(Clone, Copy)]
enum CancelAt {
    /// Once it records this many outcomes.
    Outcomes(usize),
    /// On the first `copied` call.
    FirstCopied,
}

#[derive(Default)]
struct Log {
    records: Vec<Recorded>,
    outcomes: usize,
}

impl<'a> RecordingSink<'a> {
    /// Sets `cancel` once the `outcomes`-th outcome is recorded.
    pub fn cancel_after(outcomes: usize, cancel: &'a AtomicBool) -> Self {
        Self {
            cancel: Some((CancelAt::Outcomes(outcomes), cancel)),
            ..Self::default()
        }
    }

    /// Sets `cancel` on the first `copied` call.
    pub fn cancel_on_copied(cancel: &'a AtomicBool) -> Self {
        Self {
            cancel: Some((CancelAt::FirstCopied, cancel)),
            ..Self::default()
        }
    }

    /// Every call so far, in order.
    pub fn records(&self) -> Vec<Recorded> {
        self.log.lock().unwrap().records.clone()
    }

    /// The bytes `copied` reported so far.
    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Acquire)
    }
}

impl CopySink for RecordingSink<'_> {
    fn intents(&self, batch: &[(&str, &str)]) -> Result<(), Fault> {
        let pairs = batch
            .iter()
            .map(|&(source, destination)| (source.to_owned(), destination.to_owned()))
            .collect();
        self.log
            .lock()
            .unwrap()
            .records
            .push(Recorded::Intents(pairs));
        Ok(())
    }

    fn outcome(&self, item: ItemOutcome) -> Result<(), Fault> {
        let mut log = self.log.lock().unwrap();
        log.records.push(Recorded::Outcome(item));
        log.outcomes += 1;
        if let Some((CancelAt::Outcomes(after), cancel)) = self.cancel
            && log.outcomes == after
        {
            cancel.store(true, Ordering::Release);
        }
        Ok(())
    }

    fn root_done(&self, index: u64) -> Result<(), Fault> {
        self.log
            .lock()
            .unwrap()
            .records
            .push(Recorded::RootDone(index));
        Ok(())
    }

    fn copied(&self, bytes: u64) {
        let before = self.bytes.fetch_add(bytes, Ordering::AcqRel);
        if let Some((CancelAt::FirstCopied, cancel)) = self.cancel
            && before == 0
        {
            cancel.store(true, Ordering::Release);
        }
    }
}

/// Replays a sink log under the journal reader's rules and panics where the
/// reader would reject a record:
/// - an intent whose destination is already pending;
/// - an outcome that matches no pending intent, unless it is `Skipped` or
///   `Failed`, or nothing is pending (so no intent-less `Changed`/`Unknown`
///   while other intents are pending);
/// - a `RootDone` out of capture order, or while an intent at or inside that
///   root's target (`roots[index]`) is pending.
///
/// Returns the intents still pending at the end, which recovery would report
/// as unknown.
pub(super) fn replay(records: &[Recorded], roots: &[String]) -> Vec<(String, String)> {
    // Pending intents by destination, as the reader keys them.
    let mut pending: HashMap<String, String> = HashMap::new();
    let mut next_root = 0u64;
    for (at, record) in records.iter().enumerate() {
        match record {
            Recorded::Intents(pairs) => {
                for (source, destination) in pairs {
                    let earlier = pending.insert(destination.clone(), source.clone());
                    assert!(
                        earlier.is_none(),
                        "record {at}: {destination} is already pending"
                    );
                }
            }
            Recorded::Outcome(item) => {
                let paired = item
                    .destination
                    .as_ref()
                    .filter(|destination| pending.get(*destination) == Some(&item.source))
                    .cloned();
                match paired {
                    Some(destination) => {
                        pending.remove(&destination);
                    }
                    None => assert!(
                        matches!(item.status, ItemStatus::Skipped | ItemStatus::Failed)
                            || pending.is_empty(),
                        "record {at}: intent-less {:?} for {} while {} intents are pending",
                        item.status,
                        item.source,
                        pending.len()
                    ),
                }
            }
            Recorded::RootDone(index) => {
                assert_eq!(*index, next_root, "record {at}: RootDone out of order");
                let root = &roots[*index as usize];
                let inside = format!("{root}\\");
                assert!(
                    !pending
                        .keys()
                        .any(|destination| destination == root || destination.starts_with(&inside)),
                    "record {at}: RootDone({index}) while an intent of {root} is pending"
                );
                next_root += 1;
            }
        }
    }
    pending
        .into_iter()
        .map(|(destination, source)| (source, destination))
        .collect()
}

/// The default planner: every root on one volume key, `workers` workers.
fn plan(workers: usize) -> impl Fn(&OperationSource) -> (Option<VolumeKey>, EnginePlan) + Sync {
    move |_: &OperationSource| {
        (
            Some(VolumeKey::new("test", 0)),
            EnginePlan {
                workers,
                source: None,
                destination: None,
            },
        )
    }
}

/// A %TEMP% folder with an empty `target` folder.
struct Fixture {
    temp: tempfile::TempDir,
    target: OperationSource,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("target");
        fs::create_dir(&target).unwrap();
        Self {
            target: capture_source(target.to_str().unwrap()).unwrap(),
            temp,
        }
    }
    fn path(&self, relative: &str) -> PathBuf {
        self.temp.path().join(relative)
    }
    /// Writes a source file, creating its folders.
    fn write(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }
    fn source(&self, relative: &str) -> OperationSource {
        capture_source(self.path(relative).to_str().unwrap()).unwrap()
    }
    /// Where a source item lands in the target, spelled as the engine names it.
    fn copied(&self, relative: &str) -> String {
        text(&Path::new(&self.target.path).join(relative))
    }
    /// Copies `roots` in capture order with the default planner.
    fn copy(
        &self,
        roots: &[OperationSource],
        workers: usize,
        cancel: &AtomicBool,
        sink: &dyn CopySink,
    ) -> (Result<(), Fault>, RunStats) {
        copy_roots_with(
            &mut roots.iter().cloned().map(Ok::<_, Fault>),
            &self.target,
            None,
            false,
            cancel,
            sink,
            &plan(workers),
        )
    }
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

fn outcomes(records: &[Recorded]) -> Vec<(usize, &ItemOutcome)> {
    records
        .iter()
        .enumerate()
        .filter_map(|(at, record)| match record {
            Recorded::Outcome(item) => Some((at, item)),
            _ => None,
        })
        .collect()
}

fn intents(records: &[Recorded]) -> Vec<(usize, &Vec<(String, String)>)> {
    records
        .iter()
        .enumerate()
        .filter_map(|(at, record)| match record {
            Recorded::Intents(pairs) => Some((at, pairs)),
            _ => None,
        })
        .collect()
}

fn root_done(records: &[Recorded]) -> Vec<(usize, u64)> {
    records
        .iter()
        .enumerate()
        .filter_map(|(at, record)| match record {
            Recorded::RootDone(index) => Some((at, *index)),
            _ => None,
        })
        .collect()
}

#[test]
fn folder_attributes_are_applied_only_after_all_children() {
    // 2001-01-01 00:00 UTC as a FILETIME.
    const LAST_WRITE: i64 = 126_227_808_000_000_000;
    let f = Fixture::new();
    for n in 0..200 {
        f.write(&format!("X\\{n:03}.txt"), b"child");
    }
    let folder = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(f.path("X"))
        .unwrap();
    let mut basic = read_basic(&folder).unwrap();
    basic.LastWriteTime = LAST_WRITE;
    apply_basic(&folder, &basic).unwrap();
    drop(folder);
    let x = f.source("X");
    let sink = RecordingSink::default();
    let (result, _) = f.copy(std::slice::from_ref(&x), 8, &AtomicBool::new(false), &sink);
    result.unwrap();
    let records = sink.records();
    let copied = f.copied("X");
    assert!(replay(&records, std::slice::from_ref(&copied)).is_empty());
    // Creating a child after the finalize would move the target's time.
    assert_eq!(
        fs::metadata(&copied).unwrap().last_write_time(),
        LAST_WRITE as u64
    );
    assert_eq!(
        fs::metadata(f.path("X")).unwrap().last_write_time(),
        LAST_WRITE as u64
    );
    let naming_x: Vec<usize> = intents(&records)
        .into_iter()
        .filter(|(_, pairs)| pairs.iter().any(|(_, destination)| *destination == copied))
        .map(|(at, _)| at)
        .collect();
    assert_eq!(naming_x.len(), 2, "X's create and finalize intents");
    let inside = format!("{}\\", x.path);
    let children: Vec<usize> = outcomes(&records)
        .into_iter()
        .filter(|(_, item)| item.source.starts_with(&inside))
        .map(|(at, _)| at)
        .collect();
    assert_eq!(children.len(), 200);
    assert!(
        children.iter().all(|&at| at < naming_x[1]),
        "X's finalize intent precedes a child's outcome"
    );
}

#[test]
fn first_failure_stops_new_intents_across_workers() {
    let f = Fixture::new();
    for folder in 0..4 {
        for n in 0..50 {
            f.write(&format!("X\\s{folder}\\{n:02}.txt"), b"bytes");
        }
    }
    let locked = f.path("X\\s2\\25.txt");
    let _lock = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&locked)
        .unwrap();
    let sink = RecordingSink::default();
    let (result, _) = f.copy(&[f.source("X")], 4, &AtomicBool::new(false), &sink);
    assert!(result.is_err());
    let records = sink.records();
    // Every intent pair has exactly one later outcome.
    assert!(replay(&records, &[f.copied("X")]).is_empty());
    let (k, failed) = outcomes(&records)
        .into_iter()
        .find(|(_, item)| {
            matches!(item.status, ItemStatus::Failed | ItemStatus::Unknown)
                && item.hresult != E_ABORT
        })
        .expect("a failing outcome");
    assert_eq!(failed.source, text(&locked));
    assert_eq!(failed.status, ItemStatus::Failed);
    assert_eq!(failed.hresult, E_FAIL);
    assert!(
        records[k + 1..]
            .iter()
            .all(|record| !matches!(record, Recorded::Intents(_))),
        "an intent was written after the first failure"
    );
    for (_, item) in outcomes(&records[k + 1..]) {
        assert!(
            item.status == ItemStatus::Changed
                || (item.status == ItemStatus::Failed && item.hresult == E_ABORT),
            "{item:?}"
        );
    }
    // A stopped job never finalizes: a folder's finalize is its second
    // `Changed` outcome for the same pair, and none follows the stop.
    let mut changed = HashSet::new();
    for (at, item) in outcomes(&records) {
        if item.status == ItemStatus::Changed {
            let first = changed.insert((item.source.clone(), item.destination.clone()));
            assert!(first || at < k, "{} finalized after the stop", item.source);
        }
    }
    assert!(root_done(&records).is_empty());
    assert!(!Path::new(&f.copied("X\\s2\\25.txt")).exists());
}

#[test]
fn cancellation_with_workers_records_every_intent_and_changes_nothing_unrecorded() {
    let f = Fixture::new();
    for n in 0..300u32 {
        let mut bytes = vec![(n % 251) as u8; 256 * 1024];
        bytes[..4].copy_from_slice(&n.to_le_bytes());
        f.write(&format!("X\\{n:03}.bin"), &bytes);
    }
    let cancel = AtomicBool::new(false);
    let sink = RecordingSink::cancel_after(30, &cancel);
    let (result, _) = f.copy(&[f.source("X")], 8, &cancel, &sink);
    assert_eq!(result.unwrap_err().code, FaultCode::Cancelled);
    let records = sink.records();
    // Every intent has exactly one outcome.
    assert!(replay(&records, &[f.copied("X")]).is_empty());
    let inside = format!("{}\\", f.copied("X"));
    let files: HashMap<String, &ItemOutcome> = outcomes(&records)
        .into_iter()
        .filter_map(|(_, item)| {
            let destination = item.destination.clone()?;
            destination
                .starts_with(&inside)
                .then_some((destination, item))
        })
        .collect();
    for entry in fs::read_dir(f.copied("X")).unwrap() {
        let path = text(&entry.unwrap().path());
        let item = files
            .get(&path)
            .unwrap_or_else(|| panic!("{path} has no outcome"));
        assert!(
            matches!(item.status, ItemStatus::Changed | ItemStatus::Unknown),
            "{item:?}"
        );
    }
    let mut changed = 0;
    for (destination, item) in &files {
        match item.status {
            ItemStatus::Changed => {
                changed += 1;
                assert_eq!(
                    fs::read(destination).unwrap(),
                    fs::read(&item.source).unwrap()
                );
            }
            ItemStatus::Failed => {
                assert_eq!(item.hresult, E_ABORT, "{item:?}");
                assert!(!Path::new(destination).exists(), "{destination}");
            }
            ItemStatus::Unknown => assert_eq!(item.hresult, E_ABORT, "{item:?}"),
            ItemStatus::Skipped => panic!("{item:?}"),
        }
    }
    assert!(changed < 300, "the cancel stopped nothing");
}

#[test]
fn open_folders_stay_bounded_with_workers() {
    fn tree(folder: &Path, level: usize) -> usize {
        fs::create_dir(folder).unwrap();
        for n in 0..2 {
            fs::write(folder.join(format!("f{n}.txt")), b"leaf").unwrap();
        }
        let mut folders = 1;
        if level < 4 {
            for n in 0..4 {
                folders += tree(&folder.join(format!("d{n}")), level + 1);
            }
        }
        folders
    }
    let f = Fixture::new();
    assert_eq!(tree(&f.path("X"), 0), 341);
    let sink = RecordingSink::default();
    let (result, stats) = f.copy(&[f.source("X")], 4, &AtomicBool::new(false), &sink);
    result.unwrap();
    let records = sink.records();
    assert!(replay(&records, &[f.copied("X")]).is_empty());
    assert!(stats.max_live_folders <= 4 * (4 + 2), "{stats:?}");
    let changed = outcomes(&records)
        .iter()
        .filter(|(_, item)| item.status == ItemStatus::Changed)
        .count();
    // Each folder's create and finalize, and 682 files.
    assert_eq!(changed, 2 * 341 + 682);
    assert_eq!(
        fs::read(f.copied("X\\d3\\d3\\d3\\d3\\f1.txt")).unwrap(),
        b"leaf"
    );
}

#[test]
fn unconfirmed_window_is_bounded_by_64_per_worker() {
    let f = Fixture::new();
    for n in 0..1000 {
        f.write(&format!("X\\{n:04}.txt"), b"flat");
    }
    let sink = RecordingSink::default();
    let (result, stats) = f.copy(&[f.source("X")], 2, &AtomicBool::new(false), &sink);
    result.unwrap();
    assert!(replay(&sink.records(), &[f.copied("X")]).is_empty());
    assert!(stats.max_unconfirmed > 0);
    assert!(stats.max_unconfirmed <= 128, "{stats:?}");
}

#[test]
fn root_done_follows_capture_order() {
    let f = Fixture::new();
    let roots: Vec<OperationSource> = (0..10)
        .map(|n| {
            let size = if n == 0 { 16 * 1024 * 1024 } else { 1024 };
            f.write(&format!("src\\r{n}.bin"), &vec![n as u8; size]);
            f.source(&format!("src\\r{n}.bin"))
        })
        .collect();
    let targets: Vec<String> = (0..10).map(|n| f.copied(&format!("r{n}.bin"))).collect();
    let sink = RecordingSink::default();
    let (result, _) = f.copy(&roots, 8, &AtomicBool::new(false), &sink);
    result.unwrap();
    let records = sink.records();
    assert!(replay(&records, &targets).is_empty());
    let done = root_done(&records);
    assert_eq!(
        done.iter().map(|&(_, index)| index).collect::<Vec<_>>(),
        (0..10).collect::<Vec<_>>()
    );
    for (at, index) in done {
        let copied = outcomes(&records)
            .into_iter()
            .find(|(_, item)| item.destination.as_ref() == Some(&targets[index as usize]))
            .map(|(copied, _)| copied)
            .unwrap();
        assert!(copied < at, "RootDone({index}) precedes its outcome");
    }
}

#[test]
fn same_leaf_roots_never_share_a_pending_destination() {
    let f = Fixture::new();
    f.write("src1\\dup.txt", b"one");
    f.write("src2\\dup.txt", b"two");
    let roots = [f.source("src1\\dup.txt"), f.source("src2\\dup.txt")];
    let target = f.copied("dup.txt");
    let sink = RecordingSink::default();
    let (result, _) = f.copy(&roots, 8, &AtomicBool::new(false), &sink);
    assert_eq!(result.unwrap_err().code, FaultCode::DestinationExists);
    let records = sink.records();
    // `replay` fails on two pending intents with the same destination.
    assert!(replay(&records, &[target.clone(), target.clone()]).is_empty());
    let reported: Vec<(String, ItemStatus, i32)> = outcomes(&records)
        .into_iter()
        .map(|(_, item)| (item.source.clone(), item.status, item.hresult))
        .collect();
    assert_eq!(
        reported,
        [
            (roots[0].path.clone(), ItemStatus::Changed, 0),
            (roots[1].path.clone(), ItemStatus::Failed, E_FAIL),
        ]
    );
    // The failure is intent-less.
    assert!(
        intents(&records)
            .iter()
            .all(|(_, pairs)| pairs.iter().all(|(source, _)| *source != roots[1].path))
    );
    assert_eq!(fs::read(&target).unwrap(), b"one");
}

/// Holds root 0's folder create at its outcome, so root 1's RootDone waits
/// behind it. Root 1's outcome removes its target, as an external delete
/// would, so a root 2 with the same target finds no occupied target. An
/// intent batch naming root 2 is held until RootDone(1) is written. The waits
/// are bounded so a scheduler that orders things differently finishes.
struct DeferredRootDone<'s> {
    inner: &'s RecordingSink<'s>,
    folder: String,
    first: String,
    second: String,
    target: String,
    seen: Mutex<Seen>,
    changed: Condvar,
}

#[derive(Default)]
struct Seen {
    folder_held: bool,
    second_intent: bool,
    first_done: bool,
}

impl DeferredRootDone<'_> {
    fn wait_for(&self, until: impl Fn(&Seen) -> bool, limit: Duration) {
        let seen = self.seen.lock().unwrap();
        drop(
            self.changed
                .wait_timeout_while(seen, limit, |seen| !until(seen))
                .unwrap(),
        );
    }
}

impl CopySink for DeferredRootDone<'_> {
    fn intents(&self, batch: &[(&str, &str)]) -> Result<(), Fault> {
        self.inner.intents(batch)?;
        if batch.contains(&(self.second.as_str(), self.target.as_str())) {
            self.seen.lock().unwrap().second_intent = true;
            self.changed.notify_all();
            self.wait_for(|seen| seen.first_done, Duration::from_secs(30));
        }
        Ok(())
    }
    fn outcome(&self, item: ItemOutcome) -> Result<(), Fault> {
        if item.source == self.folder
            && item.status == ItemStatus::Changed
            && !std::mem::replace(&mut self.seen.lock().unwrap().folder_held, true)
        {
            // A scheduler that blocks root 2 never writes its intent here.
            self.wait_for(|seen| seen.second_intent, Duration::from_secs(3));
        }
        if item.source == self.first && item.status == ItemStatus::Changed {
            fs::remove_file(&self.target).unwrap();
        }
        self.inner.outcome(item)
    }
    fn root_done(&self, index: u64) -> Result<(), Fault> {
        self.inner.root_done(index)?;
        if index == 1 {
            self.seen.lock().unwrap().first_done = true;
            self.changed.notify_all();
        }
        Ok(())
    }
}

/// A done root keeps blocking a later root with the same target until its
/// RootDone is written. Otherwise, after that target is deleted externally,
/// the later root's intent can still be pending at the earlier RootDone, and
/// the reader rejects a healthy journal.
#[test]
fn a_done_root_blocks_a_same_target_root_until_its_root_done() {
    let f = Fixture::new();
    f.write("Y\\inside.txt", b"inside");
    f.write("a\\f.txt", b"one");
    f.write("b\\f.txt", b"two");
    let roots = [f.source("Y"), f.source("a\\f.txt"), f.source("b\\f.txt")];
    let target = f.copied("f.txt");
    let recording = RecordingSink::default();
    let sink = DeferredRootDone {
        inner: &recording,
        folder: roots[0].path.clone(),
        first: roots[1].path.clone(),
        second: roots[2].path.clone(),
        target: target.clone(),
        seen: Mutex::default(),
        changed: Condvar::new(),
    };
    let (result, _) = f.copy(&roots, 2, &AtomicBool::new(false), &sink);
    result.unwrap();
    let records = recording.records();
    assert!(replay(&records, &[f.copied("Y"), target.clone(), target.clone()]).is_empty());
    assert_eq!(fs::read(&target).unwrap(), b"two");
    assert_eq!(
        root_done(&records)
            .iter()
            .map(|&(_, index)| index)
            .collect::<Vec<_>>(),
        [0, 1, 2]
    );
}

#[test]
fn many_file_roots_share_intent_batches() {
    let recording = RecordingSink::default();
    many_file_roots_in_few_batches(1, &recording, &recording);
}

/// With more workers, a free worker fills a whole new batch while earlier
/// roots are still in flight, instead of flushing a batch of one root each
/// time a root completes.
#[test]
fn many_file_roots_share_intent_batches_with_workers() {
    let recording = RecordingSink::default();
    let sink = SlowFirstBatch {
        inner: &recording,
        batches: Mutex::new(0),
        written: Condvar::new(),
        timed_out: AtomicBool::new(false),
    };
    many_file_roots_in_few_batches(8, &sink, &recording);
    assert!(
        !sink.timed_out.load(Ordering::Acquire),
        "no second intent batch was written while the first was in flight"
    );
}

/// Holds every outcome until a second intent batch is written, as a first
/// batch whose copies are slower than reading roots would. The wait is
/// bounded only so a scheduler that never writes that batch fails instead of
/// hanging; once it times out, nothing waits again.
struct SlowFirstBatch<'s> {
    inner: &'s RecordingSink<'s>,
    batches: Mutex<usize>,
    written: Condvar,
    timed_out: AtomicBool,
}

impl CopySink for SlowFirstBatch<'_> {
    fn intents(&self, batch: &[(&str, &str)]) -> Result<(), Fault> {
        self.inner.intents(batch)?;
        *self.batches.lock().unwrap() += 1;
        self.written.notify_all();
        Ok(())
    }
    fn outcome(&self, item: ItemOutcome) -> Result<(), Fault> {
        if !self.timed_out.load(Ordering::Acquire) {
            let batches = self.batches.lock().unwrap();
            let (batches, wait) = self
                .written
                .wait_timeout_while(batches, Duration::from_secs(30), |batches| *batches < 2)
                .unwrap();
            drop(batches);
            if wait.timed_out() {
                self.timed_out.store(true, Ordering::Release);
            }
        }
        self.inner.outcome(item)
    }
    fn root_done(&self, index: u64) -> Result<(), Fault> {
        self.inner.root_done(index)
    }
}

/// 200 file roots take at most 8 intent batches. `recording` is `sink` or
/// the log behind it.
fn many_file_roots_in_few_batches(workers: usize, sink: &dyn CopySink, recording: &RecordingSink) {
    let f = Fixture::new();
    let roots: Vec<OperationSource> = (0..200)
        .map(|n| {
            f.write(&format!("src\\{n:03}.txt"), b"root");
            f.source(&format!("src\\{n:03}.txt"))
        })
        .collect();
    let targets: Vec<String> = (0..200).map(|n| f.copied(&format!("{n:03}.txt"))).collect();
    let (result, _) = f.copy(&roots, workers, &AtomicBool::new(false), sink);
    result.unwrap();
    let records = recording.records();
    assert!(replay(&records, &targets).is_empty());
    let batches = intents(&records);
    assert!(
        batches.len() <= 8,
        "{:?}",
        batches
            .iter()
            .map(|(_, pairs)| pairs.len())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        root_done(&records)
            .iter()
            .map(|&(_, index)| index)
            .collect::<Vec<_>>(),
        (0..200).collect::<Vec<_>>()
    );
    for target in &targets {
        assert_eq!(fs::read(target).unwrap(), b"root");
    }
}

/// A file with 63 named streams holds 64 handles while its batch is open, so
/// `BATCH_HANDLE_LIMIT` (512) closes a batch after 8 of them, however fast
/// they are prepared. The intent limit (64) and the window can only close it
/// sooner, so only the upper bound is asserted.
#[test]
fn files_with_many_streams_close_their_batch_at_the_handle_limit() {
    let f = Fixture::new();
    for n in 0..16 {
        let file = f.write(&format!("X\\{n:02}.txt"), b"main");
        for stream in 0..63 {
            fs::write(format!("{}:s{stream}", text(&file)), b"stream").unwrap();
        }
    }
    let sink = RecordingSink::default();
    let (result, _) = f.copy(&[f.source("X")], 1, &AtomicBool::new(false), &sink);
    result.unwrap();
    let records = sink.records();
    let copied = f.copied("X");
    assert!(replay(&records, std::slice::from_ref(&copied)).is_empty());
    let sizes: Vec<usize> = intents(&records)
        .iter()
        .map(|(_, pairs)| pairs.len())
        .collect();
    // The folder, its 16 files, and the folder's finalize.
    assert_eq!(sizes.iter().sum::<usize>(), 18, "{sizes:?}");
    assert!(sizes.iter().all(|&size| size <= 8), "{sizes:?}");
    for n in 0..16 {
        let target = f.copied(&format!("X\\{n:02}.txt"));
        assert_eq!(fs::read(&target).unwrap(), b"main");
        assert_eq!(fs::read(format!("{target}:s62")).unwrap(), b"stream");
    }
}

/// Records which thread reported each outcome, then forwards every call.
struct Threads<'s> {
    inner: &'s RecordingSink<'s>,
    outcomes: Mutex<Vec<(String, ThreadId)>>,
}

impl CopySink for Threads<'_> {
    fn intents(&self, batch: &[(&str, &str)]) -> Result<(), Fault> {
        self.inner.intents(batch)
    }
    fn outcome(&self, item: ItemOutcome) -> Result<(), Fault> {
        self.outcomes
            .lock()
            .unwrap()
            .push((item.source.clone(), thread::current().id()));
        self.inner.outcome(item)
    }
    fn root_done(&self, index: u64) -> Result<(), Fault> {
        self.inner.root_done(index)
    }
}

#[test]
fn roots_on_different_volume_keys_run_as_separate_plans() {
    const KEYS: [(&str, usize); 6] = [("a", 8), ("a", 8), ("b", 1), ("b", 1), ("a", 8), ("a", 8)];
    let f = Fixture::new();
    let roots: Vec<OperationSource> = (0..6)
        .map(|n| {
            f.write(&format!("src\\r{n}.txt"), format!("root {n}").as_bytes());
            f.source(&format!("src\\r{n}.txt"))
        })
        .collect();
    let targets: Vec<String> = (0..6).map(|n| f.copied(&format!("r{n}.txt"))).collect();
    let position = |source: &str| roots.iter().position(|root| root.path == source).unwrap();
    let calls = Mutex::new(Vec::new());
    let planner = |root: &OperationSource| {
        let n = position(&root.path);
        calls.lock().unwrap().push(n);
        let (key, workers) = KEYS[n];
        (
            Some(VolumeKey::new(key, 0)),
            EnginePlan {
                workers,
                source: None,
                destination: None,
            },
        )
    };
    let recording = RecordingSink::default();
    let sink = Threads {
        inner: &recording,
        outcomes: Mutex::new(Vec::new()),
    };
    let (result, _) = copy_roots_with(
        &mut roots.iter().cloned().map(Ok::<_, Fault>),
        &f.target,
        None,
        false,
        &AtomicBool::new(false),
        &sink,
        &planner,
    );
    result.unwrap();
    let records = recording.records();
    assert!(replay(&records, &targets).is_empty());
    // Each root is planned once, in capture order.
    assert_eq!(*calls.lock().unwrap(), (0..6).collect::<Vec<_>>());
    for (n, target) in targets.iter().enumerate() {
        assert_eq!(fs::read(target).unwrap(), format!("root {n}").as_bytes());
    }
    assert_eq!(
        root_done(&records)
            .iter()
            .map(|&(_, index)| index)
            .collect::<Vec<_>>(),
        (0..6).collect::<Vec<_>>()
    );
    for (_, pairs) in intents(&records) {
        let keys: HashSet<&str> = pairs
            .iter()
            .map(|(source, _)| KEYS[position(source)].0)
            .collect();
        assert_eq!(keys.len(), 1, "a batch mixes volume keys: {pairs:?}");
    }
    // The one-worker run copies on a single thread.
    let threads: HashSet<ThreadId> = sink
        .outcomes
        .lock()
        .unwrap()
        .iter()
        .filter(|(source, _)| KEYS[position(source)].0 == "b")
        .map(|&(_, thread)| thread)
        .collect();
    assert_eq!(threads.len(), 1);
}

#[test]
fn detect_plan_for_temp_to_temp_uses_local_ntfs_profiles() {
    let source = Fixture::new();
    let destination = Fixture::new();
    source.write("a.txt", b"a");
    let plan = detect_plan(&source.source("a.txt"), &destination.target);
    assert_eq!(plan.destination.unwrap().kind, VolumeKind::LocalNtfs);
    assert_eq!(plan.source.unwrap().kind, VolumeKind::LocalNtfs);
    assert!([1, 8].contains(&plan.workers), "workers {}", plan.workers);
}

/// Makes `occupant` right after an intent batch naming `source` is recorded,
/// so that item's create meets a name collision after its intent, as the
/// later of two names that differ only in letter case meets the earlier one.
struct OccupyAfterIntent<'s> {
    inner: &'s RecordingSink<'s>,
    source: String,
    occupant: PathBuf,
    folder: bool,
}

impl CopySink for OccupyAfterIntent<'_> {
    fn intents(&self, batch: &[(&str, &str)]) -> Result<(), Fault> {
        self.inner.intents(batch)?;
        if batch.iter().any(|&(source, _)| source == self.source) {
            if self.folder {
                fs::create_dir(&self.occupant).unwrap();
            } else {
                fs::write(&self.occupant, b"occupant").unwrap();
            }
        }
        Ok(())
    }
    fn outcome(&self, item: ItemOutcome) -> Result<(), Fault> {
        self.inner.outcome(item)
    }
    fn root_done(&self, index: u64) -> Result<(), Fault> {
        self.inner.root_done(index)
    }
}

/// What `leaf` is in the case-collision fixture.
#[derive(Clone, Copy)]
enum Leaf {
    /// A small file, copied by the byte loop.
    File,
    /// A file of `COPYFILE2_MIN_BYTES`, copied by CopyFile2.
    Large,
    /// A folder holding `inner.txt`.
    Folder,
}

/// Copies folder `X` = {a.txt, `leaf`, c.txt} with local NTFS profiles while
/// the upper-case spelling of `leaf` appears in the target right after
/// `leaf`'s intent.
fn copy_into_case_collision(skip: bool, leaf: &str, kind: Leaf) -> CaseCollision {
    let f = Fixture::new();
    f.write("X\\a.txt", b"a");
    let (relative, bytes) = match kind {
        Leaf::File => (leaf.to_owned(), b"leaf".to_vec()),
        Leaf::Large => (leaf.to_owned(), vec![7; COPYFILE2_MIN_BYTES as usize]),
        Leaf::Folder => (format!("{leaf}\\inner.txt"), b"inner".to_vec()),
    };
    f.write(&format!("X\\{relative}"), &bytes);
    f.write("X\\c.txt", b"c");
    let root = f.source("X");
    let source = text(&Path::new(&root.path).join(leaf));
    let occupant = PathBuf::from(f.copied(&format!("X\\{}", leaf.to_uppercase())));
    let recording = RecordingSink::default();
    let sink = OccupyAfterIntent {
        inner: &recording,
        source: source.clone(),
        occupant: occupant.clone(),
        folder: matches!(kind, Leaf::Folder),
    };
    let ntfs = VolumeProfile {
        kind: VolumeKind::LocalNtfs,
        serial: 1,
        seek_penalty: Some(false),
    };
    let local = |_: &OperationSource| {
        (
            Some(VolumeKey::new("test", 0)),
            EnginePlan {
                workers: 1,
                source: Some(ntfs),
                destination: Some(ntfs),
            },
        )
    };
    let (result, _) = copy_roots_with(
        &mut std::iter::once(Ok::<_, Fault>(root)),
        &f.target,
        None,
        skip,
        &AtomicBool::new(false),
        &sink,
        &local,
    );
    let records = recording.records();
    // The collision came after the leaf's intent.
    assert!(
        intents(&records)
            .iter()
            .any(|(_, pairs)| pairs.iter().any(|(named, _)| *named == source)),
        "{records:?}"
    );
    CaseCollision {
        target: f.copied(&format!("X\\{leaf}")),
        root: f.copied("X"),
        source,
        occupant,
        result,
        records,
        _f: f,
    }
}

struct CaseCollision {
    _f: Fixture,
    /// The copied `X`.
    root: String,
    source: String,
    /// Where the leaf was to be copied.
    target: String,
    occupant: PathBuf,
    result: Result<(), Fault>,
    records: Vec<Recorded>,
}

impl CaseCollision {
    /// The leaf's (status, HRESULT); it has exactly one outcome.
    fn leaf(&self) -> (ItemStatus, i32) {
        let found: Vec<_> = outcomes(&self.records)
            .into_iter()
            .filter(|(_, item)| item.source == self.source)
            .map(|(_, item)| {
                assert_eq!(item.destination.as_deref(), Some(self.target.as_str()));
                (item.status, item.hresult)
            })
            .collect();
        let [found] = found[..] else {
            panic!("{:?}", self.records);
        };
        found
    }
    /// Every outcome other than the leaf's is `Changed`.
    fn others_changed(&self) -> bool {
        outcomes(&self.records)
            .iter()
            .filter(|(_, item)| item.source != self.source)
            .all(|(_, item)| item.status == ItemStatus::Changed)
    }
}

/// Under skip-existing, a name collision at create, after the intent, skips
/// the item with no change and the copy goes on, as 1.5.3 skipped the second
/// of two names that differ only in letter case.
#[test]
fn skip_records_a_create_time_collision_as_skipped_and_continues() {
    for (leaf, kind) in [("b.txt", Leaf::File), ("b.bin", Leaf::Large)] {
        let run = copy_into_case_collision(true, leaf, kind);
        run.result.as_ref().unwrap();
        assert!(replay(&run.records, std::slice::from_ref(&run.root)).is_empty());
        assert_eq!(run.leaf(), (ItemStatus::Skipped, 0), "{leaf}");
        assert!(run.others_changed(), "{:?}", run.records);
        assert_eq!(fs::read(&run.occupant).unwrap(), b"occupant", "{leaf}");
        assert_eq!(fs::read(Path::new(&run.root).join("c.txt")).unwrap(), b"c");
    }
}

/// A skipped folder is not entered, as a skip at probe time is not.
#[test]
fn skip_records_a_create_time_folder_collision_as_skipped_without_entering_it() {
    let run = copy_into_case_collision(true, "b", Leaf::Folder);
    run.result.as_ref().unwrap();
    assert!(replay(&run.records, std::slice::from_ref(&run.root)).is_empty());
    assert_eq!(run.leaf(), (ItemStatus::Skipped, 0));
    assert!(run.others_changed(), "{:?}", run.records);
    assert_eq!(fs::read_dir(&run.occupant).unwrap().count(), 0);
    assert_eq!(fs::read(Path::new(&run.root).join("c.txt")).unwrap(), b"c");
}

/// Under fail-on-existing the same collision still fails the item with
/// DestinationExists and stops the copy.
#[test]
fn fail_still_stops_on_a_create_time_collision() {
    for (leaf, kind, hresult) in [
        ("b.txt", Leaf::File, E_FAIL),
        ("b.bin", Leaf::Large, HRESULT_FILE_EXISTS),
        ("b", Leaf::Folder, E_FAIL),
    ] {
        let run = copy_into_case_collision(false, leaf, kind);
        assert_eq!(
            run.result.as_ref().unwrap_err().code,
            FaultCode::DestinationExists,
            "{leaf}"
        );
        assert!(replay(&run.records, std::slice::from_ref(&run.root)).is_empty());
        assert_eq!(run.leaf(), (ItemStatus::Failed, hresult), "{leaf}");
        assert!(!Path::new(&run.root).join("c.txt").exists(), "{leaf}");
        if matches!(kind, Leaf::Folder) {
            assert_eq!(fs::read_dir(&run.occupant).unwrap().count(), 0);
        } else {
            assert_eq!(fs::read(&run.occupant).unwrap(), b"occupant", "{leaf}");
        }
    }
}
