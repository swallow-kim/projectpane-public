//! Durable, bounded-record copy and delete jobs. Never replay an interrupted mutation.
#[cfg(test)]
mod benchmark_tests;
mod names;
#[cfg(test)]
mod new_name_tests;
mod storage;
#[cfg(test)]
mod tests;
mod writer;
use crate::{
    domain::{
        EntryKind, Fault, FaultCode,
        operations::{ItemOutcome, ItemStatus, OperationSource, valid_token, validate_leaf_name},
    },
    platform::file_operations::{
        CopySink, DeleteMode, RootNames, capture_source, copy_roots, delete_roots, is_fixed_local,
        phase_probe::timed, scan_sizes,
    },
};
use names::{CopyNames, Naming, occupied};
pub use names::{NameLanguage, NewNameScope, NewNames};
pub(crate) use names::{Units, changed_name, new_name};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ffi::OsStr,
    fs::{self, File},
    io::BufReader,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use storage::*;
pub const CHUNK_ITEMS: usize = 128;
/// Header schema of new copy jobs. Schema 2 journals may hold several pending intents.
const JOURNAL_SCHEMA: u32 = 2;
/// Header schema of delete jobs: `delete` is set, `destination` and `name` are not.
const DELETE_SCHEMA: u32 = 3;
/// Paths `describe_capture` returns, from the start of the capture.
pub const SUMMARY_SAMPLE: usize = 16;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Capture {
    pub id: String,
    pub count: u64,
    pub sealed: bool,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CopyStatus {
    Running,
    CancelRequested,
    Succeeded,
    Failed,
    Cancelled,
    InterruptedUnknown,
}
impl CopyStatus {
    pub fn active(self) -> bool {
        matches!(self, Self::Running | Self::CancelRequested)
    }
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Counts {
    pub changed: u64,
    pub skipped: u64,
    pub failed: u64,
    pub unknown: u64,
}
impl Counts {
    pub(crate) fn add(&mut self, status: ItemStatus) {
        match status {
            ItemStatus::Changed => self.changed += 1,
            ItemStatus::Skipped => self.skipped += 1,
            ItemStatus::Failed => self.failed += 1,
            ItemStatus::Unknown => self.unknown += 1,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Snapshot {
    pub id: String,
    pub project_id: Option<String>,
    pub status: CopyStatus,
    pub counts: Counts,
    pub roots_total: u64,
    pub roots_completed: u64,
    pub outcome_count: u64,
    pub journal_saved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<Fault>,
    /// Bytes of the files' unnamed streams copied so far.
    /// It counts bytes written to targets only.
    #[serde(default)]
    pub bytes_copied: u64,
    /// Bytes the size scan found so far; a lower bound until `scan_complete`.
    /// It counts every source file the scan saw, including files later skipped
    /// or failed, so `bytes_copied / bytes_found` is not a completion ratio when
    /// items are skipped.
    #[serde(default)]
    pub bytes_found: u64,
    /// The size scan saw every root.
    #[serde(default)]
    pub scan_complete: bool,
    /// What the job does. Not written for a copy job, so its records keep
    /// their bytes.
    #[serde(default, skip_serializing_if = "JobKind::is_copy")]
    pub kind: JobKind,
    /// Entries a delete job removed so far, its roots and everything inside
    /// them. Not written while zero, so a copy job's records keep their bytes.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub entries_removed: u64,
}
/// What a job does. The header decides it: no `delete` is a copy, `Recycle`
/// a recycle, `Permanent` a delete. The other kinds are for servers, and never
/// written to the disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    #[default]
    Copy,
    Recycle,
    Delete,
    Upload,
    Download,
    /// On a server, or from one to another.
    ServerCopy,
    ServerMove,
    ServerDelete,
    /// Changes permissions.
    ServerMode,
}
impl JobKind {
    pub fn is_copy(&self) -> bool {
        *self == Self::Copy
    }
}
fn is_zero(value: &u64) -> bool {
    *value == 0
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BeginDelete {
    pub capture_id: String,
    pub mode: DeleteMode,
    pub project_id: Option<String>,
}
/// What a sealed capture holds, read from its manifest alone.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSummary {
    pub count: u64,
    pub folders: u64,
    pub files: u64,
    /// The first `SUMMARY_SAMPLE` paths, in capture order.
    pub sample: Vec<String>,
    /// Every root is on a fixed local drive.
    pub fixed_local: bool,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    Fail,
    Skip,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BeginJob {
    pub capture_id: String,
    pub destination: String,
    pub project_id: Option<String>,
    pub conflict_policy: ConflictPolicy,
    pub name: Option<String>,
}
/// The most names `StartedCopy` holds, and their most UTF-8 bytes together.
const TOLD_NAMES: usize = 1000;
const TOLD_NAME_BYTES: usize = 128 * 1024;
/// A copy that has started, for the window that asked for it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartedCopy {
    #[serde(flatten)]
    pub job: Snapshot,
    /// The names of the copies in capture order, when new names were asked
    /// for. Empty when they are too many for one answer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub copy_names: Vec<String>,
}
impl StartedCopy {
    pub fn new(job: Snapshot, names: Vec<String>) -> Self {
        let told = names.len() <= TOLD_NAMES
            && names.iter().map(String::len).sum::<usize>() <= TOLD_NAME_BYTES;
        Self {
            job,
            copy_names: if told { names } else { Vec::new() },
        }
    }
}
/// A job's `.header` record. A copy job (schema 1 or 2) has `destination`
/// and no `delete`; a delete job (schema 3) has `delete` and neither
/// `destination` nor `name`, and its `conflict_policy` is `Fail`, unused.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Header {
    schema: u32,
    id: String,
    capture: Capture,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    destination: Option<OperationSource>,
    project_id: Option<String>,
    conflict_policy: ConflictPolicy,
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delete: Option<DeleteMode>,
}
impl Header {
    fn kind(&self) -> JobKind {
        match self.delete {
            None => JobKind::Copy,
            Some(DeleteMode::Recycle) => JobKind::Recycle,
            Some(DeleteMode::Permanent) => JobKind::Delete,
        }
    }
}
struct Job {
    snapshot: Snapshot,
    durable_end: Option<u64>,
    /// The journal's evidence once the job is terminal; computed at most once.
    evidence: Option<Arc<Evidence>>,
    cancel: Arc<AtomicBool>,
    /// Live byte progress; `view` shows it while the job is active.
    progress: Arc<ByteProgress>,
}
/// A running job's progress. The copy workers add to `copied`, the size
/// scan to `found`, the delete engine to `removed`; none is journaled until
/// the Finished snapshot.
#[derive(Default)]
struct ByteProgress {
    copied: AtomicU64,
    found: AtomicU64,
    /// Entries a delete job removed.
    removed: AtomicU64,
    /// Set once the scan saw every root, after its last addition to `found`.
    scan_complete: AtomicBool,
    /// Stops the size scan. The job's cancel sets it at any time, and `run()`
    /// once the copy returns, however it returns.
    scan_stop: AtomicBool,
}
impl Job {
    /// Asks an active job to stop: its copy and its size scan.
    fn request_cancel(&mut self) {
        if self.snapshot.status.active() {
            self.cancel.store(true, Ordering::Release);
            self.progress.scan_stop.store(true, Ordering::Release);
            self.snapshot.status = CopyStatus::CancelRequested;
        }
    }
}
/// Stops the size scan when dropped, which `run()` does as soon as the copy
/// returns `Ok` or `Err`, and unwinding does if the copy panics. Once the copy
/// is over, the job waits for no walk: under Skip the copy never enters an
/// occupied root, while the scan would walk all of it.
struct ScanStopper<'a>(&'a AtomicBool);
impl Drop for ScanStopper<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
/// The job's snapshot, with the live progress while it is active.
fn view(job: &Job) -> Snapshot {
    let mut snapshot = job.snapshot.clone();
    if snapshot.status.active() {
        // Read first: once it is set, `found` is final.
        snapshot.scan_complete = job.progress.scan_complete.load(Ordering::Acquire);
        snapshot.bytes_found = job.progress.found.load(Ordering::Relaxed);
        snapshot.bytes_copied = job.progress.copied.load(Ordering::Relaxed);
        snapshot.entries_removed = job.progress.removed.load(Ordering::Relaxed);
    }
    snapshot
}
struct State {
    busy_captures: BTreeSet<String>,
    referenced_captures: BTreeSet<String>,
    captures: BTreeMap<String, Capture>,
    jobs: BTreeMap<String, Job>,
    closing: bool,
}
pub struct CopyJobs {
    #[cfg(test)]
    legacy_sync: AtomicBool,
    #[cfg(test)]
    journal_syncs: std::sync::atomic::AtomicU64,
    /// Every `publish` as (outcome count, durable end), in call order.
    #[cfg(test)]
    published: Mutex<Vec<(u64, u64)>>,
    /// Run once by the next job's `run()`, just before and just after its
    /// copy or its delete, with the job's id: a test cancels or panics there.
    #[cfg(test)]
    before_copy: CopyHook,
    #[cfg(test)]
    after_copy: CopyHook,
    /// Run once by the next job's sink, after the first root it records as
    /// done, with the job's id: a test cancels there.
    #[cfg(test)]
    after_root_done: CopyHook,
    /// Run by the next job's size scan before it takes each root, with the
    /// root's index and the scan's stop flag: a test holds the scan there as
    /// a long walk would, polling the flag.
    #[cfg(test)]
    scan_gate: ScanGate,
    directory: PathBuf,
    _lease: File,
    _pins: Vec<File>,
    state: Mutex<State>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutcomePage {
    pub items: Vec<ItemOutcome>,
    pub next_offset: u64,
    pub done: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<Fault>,
}
/// Which outcomes a result page keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeFilter {
    #[default]
    All,
    /// Failed and unknown outcomes, including the unknown of each unresolved intent.
    Problems,
}
impl OutcomeFilter {
    pub(crate) fn keeps(self, status: ItemStatus) -> bool {
        self == Self::All || matches!(status, ItemStatus::Failed | ItemStatus::Unknown)
    }
}
impl CopyJobs {
    pub fn open(default: &Path, over: Option<&OsStr>) -> Result<Arc<Self>, Fault> {
        let root = crate::persistence::resolve_data_root(default, over)
            .map_err(|_| Fault::new(FaultCode::InvalidPath))?;
        let directory = root.join("copy-jobs-v1");
        check(&directory)?;
        fs::create_dir_all(&directory)?;
        check(&directory)?;
        let pins = pin_directory(&directory)?;
        let lease = open_file(&directory.join("jobs.lock"), false)?;
        lease.try_lock().map_err(|_| Fault::new(FaultCode::Busy))?;
        let mut jobs = BTreeMap::new();
        for entry in fs::read_dir(&directory).map_err(Fault::from)? {
            let entry = entry.map_err(Fault::from)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(id) = name.strip_suffix(".header") else {
                continue;
            };
            if !valid_token(id) {
                return Err(Fault::new(FaultCode::InvalidState));
            }
            if jobs.len() >= 256 {
                let first = jobs.keys().next().cloned().unwrap();
                jobs.remove(&first);
            }
            // A damaged historical record must not disable unrelated future copies.
            // Keep all evidence, expose an unknown diagnostic, and never replay it.
            let (snapshot, evidence) = match read_one::<Header>(&entry.path()) {
                Ok(header) if valid_header(&header, id) => {
                    match replay(&directory, &header, None) {
                        Ok((snapshot, evidence)) => (snapshot, Some(Arc::new(evidence))),
                        Err(error) => (damaged(id, Some(&header), error), None),
                    }
                }
                Ok(_) => (damaged(id, None, Fault::new(FaultCode::InvalidState)), None),
                Err(error) => (damaged(id, None, error), None),
            };
            jobs.insert(
                id.to_owned(),
                Job {
                    snapshot,
                    durable_end: None,
                    evidence,
                    cancel: Arc::new(AtomicBool::new(false)),
                    progress: Arc::default(),
                },
            );
        }
        Ok(Arc::new(Self {
            #[cfg(test)]
            legacy_sync: AtomicBool::new(false),
            #[cfg(test)]
            journal_syncs: std::sync::atomic::AtomicU64::new(0),
            #[cfg(test)]
            published: Mutex::new(Vec::new()),
            #[cfg(test)]
            before_copy: Mutex::new(None),
            #[cfg(test)]
            after_copy: Mutex::new(None),
            #[cfg(test)]
            after_root_done: Mutex::new(None),
            #[cfg(test)]
            scan_gate: Mutex::new(None),
            directory,
            _lease: lease,
            _pins: pins,
            state: Mutex::new(State {
                busy_captures: BTreeSet::new(),
                referenced_captures: BTreeSet::new(),
                captures: BTreeMap::new(),
                jobs,
                closing: false,
            }),
        }))
    }
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, State>, Fault> {
        self.state
            .lock()
            .map_err(|_| Fault::new(FaultCode::InvalidState))
    }
    pub fn begin_capture(&self) -> Result<Capture, Fault> {
        let mut state = self.lock()?;
        if state.closing {
            return Err(Fault::new(FaultCode::Busy));
        }
        if state.captures.len() >= 32 {
            return Err(Fault::new(FaultCode::ResourceLimit));
        }
        let id = crate::services::id::new_id().map_err(Fault::from)?;
        let value = Capture {
            id: id.clone(),
            count: 0,
            sealed: false,
        };
        let _ = open_file(&self.directory.join(format!("{id}.sources")), true)?;
        state.captures.insert(id, value.clone());
        Ok(value)
    }
    pub fn append(&self, id: &str, paths: Vec<String>) -> Result<Capture, Fault> {
        if paths.is_empty()
            || paths.len() > CHUNK_ITEMS
            || paths.iter().map(String::len).sum::<usize>() > 65536
        {
            return Err(Fault::new(FaultCode::ResourceLimit));
        }
        {
            let mut state = self.lock()?;
            if state.closing || state.busy_captures.contains(id) {
                return Err(Fault::new(FaultCode::Busy));
            }
            let capture = state
                .captures
                .get(id)
                .ok_or_else(|| Fault::new(FaultCode::StaleRequest))?;
            if capture.sealed {
                return Err(Fault::new(FaultCode::InvalidState));
            }
            state.busy_captures.insert(id.into());
        }
        // Network identity reads never hold the global progress/cancel lock.
        let result = (|| {
            let sources = paths
                .iter()
                .map(|p| capture_source(p))
                .collect::<Result<Vec<_>, _>>()?;
            let mut file = append_file(&self.directory.join(format!("{id}.sources")))?;
            write_capture_batch(&mut file, &sources)?;
            Ok(sources.len() as u64)
        })();
        let mut state = self.lock()?;
        state.busy_captures.remove(id);
        let capture = state
            .captures
            .get_mut(id)
            .ok_or_else(|| Fault::new(FaultCode::StaleRequest))?;
        match result {
            Ok(count) => {
                capture.count += count;
                Ok(capture.clone())
            }
            Err(error) => {
                capture.count = 0;
                capture.sealed = true;
                Err(error)
            }
        }
    }
    /// A command's resolved paths can be longer than its entry IDs. Split only
    /// capture-manifest writes by bytes; no destination mutation occurs here.
    pub fn append_bounded(&self, id: &str, paths: Vec<String>) -> Result<Capture, Fault> {
        if paths.is_empty() || paths.len() > CHUNK_ITEMS {
            return Err(Fault::new(FaultCode::ResourceLimit));
        }
        let result = (|| {
            let mut current = Vec::new();
            let mut bytes = 0;
            let mut last = None;
            for path in paths {
                if !current.is_empty() && bytes + path.len() > 65536 {
                    last = Some(self.append(id, std::mem::take(&mut current))?);
                    bytes = 0;
                }
                bytes += path.len();
                current.push(path);
            }
            if !current.is_empty() {
                last = Some(self.append(id, current)?);
            }
            last.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))
        })();
        if result.is_err() {
            let _ = self.discard_capture(id);
        }
        result
    }
    pub fn seal(&self, id: &str) -> Result<Capture, Fault> {
        let mut state = self.lock()?;
        if state.busy_captures.contains(id) {
            return Err(Fault::new(FaultCode::Busy));
        }
        let capture = state
            .captures
            .get_mut(id)
            .ok_or_else(|| Fault::new(FaultCode::StaleRequest))?;
        if capture.count == 0 {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        capture.sealed = true;
        Ok(capture.clone())
    }
    pub fn discard_capture(&self, id: &str) -> Result<(), Fault> {
        let mut state = self.lock()?;
        if state.busy_captures.contains(id) {
            return Err(Fault::new(FaultCode::Busy));
        }
        state
            .captures
            .remove(id)
            .ok_or_else(|| Fault::new(FaultCode::NotFound))?;
        if !state.referenced_captures.remove(id) {
            let path = self.directory.join(format!("{id}.sources"));
            check(&path)?;
            fs::remove_file(path).map_err(Fault::from)?;
        }
        // Durable jobs retain their source manifest; never replay or remove evidence.
        Ok(())
    }
    /// The paths in a sealed capture, when they still are what was captured.
    /// `go_on` is asked before each of them, and an error of it ends this.
    pub fn export_paths(
        &self,
        id: &str,
        go_on: impl Fn() -> Result<(), Fault>,
    ) -> Result<Vec<String>, Fault> {
        let capture = self
            .lock()?
            .captures
            .get(id)
            .filter(|c| c.sealed)
            .cloned()
            .ok_or_else(|| Fault::new(FaultCode::StaleRequest))?;
        let mut reader = BufReader::new(read_file(&self.directory.join(format!("{id}.sources")))?);
        let mut paths = Vec::new();
        let mut bytes = 0usize;
        for _ in 0..capture.count {
            go_on()?;
            let source: OperationSource =
                read_record(&mut reader)?.ok_or_else(|| Fault::new(FaultCode::InvalidState))?;
            if capture_source(&source.path)? != source {
                return Err(Fault::new(FaultCode::StaleRequest));
            }
            bytes = bytes
                .checked_add(source.path.len())
                .ok_or_else(|| Fault::new(FaultCode::ResourceLimit))?;
            if bytes > 16 * 1024 * 1024 {
                return Err(Fault::new(FaultCode::PayloadLimit));
            }
            paths.push(source.path);
        }
        Ok(paths)
    }
    /// Summarizes a sealed capture from its manifest alone: how many roots,
    /// how many are folders and files, the first `SUMMARY_SAMPLE` paths, and
    /// whether every root is on a fixed local drive. The roots themselves are
    /// not opened. `StaleRequest` unless the capture is sealed.
    pub fn describe_capture(&self, id: &str) -> Result<CaptureSummary, Fault> {
        let capture = self
            .lock()?
            .captures
            .get(id)
            .filter(|c| c.sealed)
            .cloned()
            .ok_or_else(|| Fault::new(FaultCode::StaleRequest))?;
        let mut reader = BufReader::new(read_file(&self.directory.join(format!("{id}.sources")))?);
        let mut summary = CaptureSummary {
            count: capture.count,
            folders: 0,
            files: 0,
            sample: Vec::new(),
            fixed_local: true,
        };
        for _ in 0..capture.count {
            let source: OperationSource =
                read_record(&mut reader)?.ok_or_else(|| Fault::new(FaultCode::InvalidState))?;
            match source.kind {
                EntryKind::Folder => summary.folders += 1,
                EntryKind::File => summary.files += 1,
                // `capture_source` records only files and folders.
                EntryKind::Link | EntryKind::Unknown => {
                    return Err(Fault::new(FaultCode::InvalidState));
                }
            }
            summary.fixed_local = summary.fixed_local && is_fixed_local(&source.path);
            if summary.sample.len() < SUMMARY_SAMPLE {
                summary.sample.push(source.path);
            }
        }
        Ok(summary)
    }
    pub fn list(&self) -> Result<Vec<Snapshot>, Fault> {
        Ok(self.lock()?.jobs.values().map(view).collect())
    }
    pub fn snapshot(&self, id: &str) -> Result<Snapshot, Fault> {
        if !valid_token(id) {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        if let Some(snapshot) = self.lock()?.jobs.get(id).map(view) {
            return Ok(snapshot);
        }
        let header: Header = read_one(&self.directory.join(format!("{id}.header")))?;
        recover(&self.directory, &header)
    }
    pub fn active(&self) -> bool {
        self.lock().map_or(true, |s| {
            s.jobs.values().any(|j| j.snapshot.status.active())
        })
    }
    pub fn close(&self, cancel: bool) -> Result<(), Fault> {
        let mut state = self.lock()?;
        state.closing = true;
        if cancel {
            for job in state.jobs.values_mut() {
                job.request_cancel();
            }
        }
        Ok(())
    }
    pub fn keep_open(&self) -> Result<(), Fault> {
        self.lock()?.closing = false;
        Ok(())
    }
    pub fn cancel(&self, id: &str) -> Result<Snapshot, Fault> {
        let mut state = self.lock()?;
        let job = state
            .jobs
            .get_mut(id)
            .ok_or_else(|| Fault::new(FaultCode::NotFound))?;
        job.request_cancel();
        Ok(view(job))
    }
    pub fn begin(self: &Arc<Self>, request: BeginJob) -> Result<Snapshot, Fault> {
        let (snapshot, _) = self.start(request, None)?;
        Ok(snapshot)
    }
    /// Starts a copy that gives the copies in `new_names`' scope a new name
    /// when theirs is taken, and returns the name of every root's copy, in
    /// capture order. Nothing is overwritten: when another item takes a chosen
    /// name before its copy is made, that copy fails.
    pub fn begin_new_names(
        self: &Arc<Self>,
        request: BeginJob,
        new_names: NewNames,
    ) -> Result<(Snapshot, Vec<String>), Fault> {
        if request.name.is_some() || !matches!(request.conflict_policy, ConflictPolicy::Fail) {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        self.start(request, Some(new_names))
    }
    fn start(
        self: &Arc<Self>,
        request: BeginJob,
        new_names: Option<NewNames>,
    ) -> Result<(Snapshot, Vec<String>), Fault> {
        if request.project_id.as_ref().is_some_and(|s| !valid_token(s)) {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        if let Some(name) = &request.name {
            validate_leaf_name(name)?;
        }
        let destination = capture_source(&request.destination)?;
        if destination.kind != EntryKind::Folder {
            return Err(Fault::new(FaultCode::InvalidPath));
        }
        let captured = self
            .lock()?
            .captures
            .get(&request.capture_id)
            .filter(|c| c.sealed && c.count > 0)
            .cloned()
            .ok_or_else(|| Fault::new(FaultCode::StaleRequest))?;
        // Bounded root-only preflight preserves the synchronous collision decision UI.
        // No descendants are enumerated and no destination bytes change here.
        let mut reader = BufReader::new(read_file(
            &self.directory.join(format!("{}.sources", captured.id)),
        )?);
        let mut naming = new_names.map(|request| Naming::new(request, &destination));
        for _ in 0..captured.count {
            let source: OperationSource =
                read_record(&mut reader)?.ok_or_else(|| Fault::new(FaultCode::InvalidState))?;
            let leaf = if let Some(name) = request.name.as_deref() {
                name
            } else {
                Path::new(&source.path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| Fault::new(FaultCode::InvalidPath))?
            };
            validate_leaf_name(leaf)?;
            let occupied = occupied(&destination, leaf)?;
            if let Some(naming) = &mut naming {
                naming.add(&source, leaf, occupied)?;
            } else if occupied && matches!(request.conflict_policy, ConflictPolicy::Fail) {
                return Err(Fault::new(FaultCode::DestinationExists));
            }
        }
        let (names, all_names) = match naming {
            Some(naming) => naming.choose()?,
            None => Default::default(),
        };
        let (state, capture) = self.admit(&request.capture_id)?;
        if request.name.is_some() && capture.count != 1 {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        let header = Header {
            schema: JOURNAL_SCHEMA,
            id: crate::services::id::new_id().map_err(Fault::from)?,
            capture,
            destination: Some(destination),
            project_id: request.project_id,
            conflict_policy: request.conflict_policy,
            name: request.name,
            delete: None,
        };
        let snapshot = self.launch(state, header, names, "projectpane-copy-job", 0)?;
        Ok((snapshot, all_names))
    }
    /// Starts a job that deletes the capture's roots with `request.mode`,
    /// after the same checks as `begin`, in the same order. In place of the
    /// destination checks, the roots must be distinct items directly inside
    /// one folder. `owner` is the window that owns a Recycle request.
    pub fn begin_delete(
        self: &Arc<Self>,
        request: BeginDelete,
        owner: usize,
    ) -> Result<Snapshot, Fault> {
        if request.project_id.as_ref().is_some_and(|s| !valid_token(s)) {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        let captured = self
            .lock()?
            .captures
            .get(&request.capture_id)
            .filter(|c| c.sealed && c.count > 0)
            .cloned()
            .ok_or_else(|| Fault::new(FaultCode::StaleRequest))?;
        self.check_siblings(&captured)?;
        let (state, capture) = self.admit(&request.capture_id)?;
        let header = Header {
            schema: DELETE_SCHEMA,
            id: crate::services::id::new_id().map_err(Fault::from)?,
            capture,
            destination: None,
            project_id: request.project_id,
            conflict_policy: ConflictPolicy::Fail,
            name: None,
            delete: Some(request.mode),
        };
        let names = CopyNames::new();
        self.launch(state, header, names, "projectpane-delete-job", owner)
    }
    /// Reads the capture's roots once and checks that they are distinct
    /// items (paths compared without case) directly inside one folder; else
    /// `InvalidRequest`. `append` keeps duplicates, and the journal reader
    /// rejects two intents for one target and a root inside another root, so
    /// such a capture must not start a delete. A selection from one folder's
    /// listing always passes.
    fn check_siblings(&self, capture: &Capture) -> Result<(), Fault> {
        let mut reader = BufReader::new(read_file(
            &self.directory.join(format!("{}.sources", capture.id)),
        )?);
        let mut folder: Option<String> = None;
        let mut seen = HashSet::new();
        for _ in 0..capture.count {
            let source: OperationSource =
                read_record(&mut reader)?.ok_or_else(|| Fault::new(FaultCode::InvalidState))?;
            let path = Path::new(&source.path);
            // A drive root has no name and no parent: it is inside no folder.
            let parent = path
                .file_name()
                .and(path.parent())
                .and_then(Path::to_str)
                .ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?
                .to_lowercase();
            if !seen.insert(source.path.to_lowercase()) {
                return Err(Fault::new(FaultCode::InvalidRequest));
            }
            match &folder {
                None => folder = Some(parent),
                Some(first) if *first == parent => {}
                Some(_) => return Err(Fault::new(FaultCode::InvalidRequest)),
            }
        }
        Ok(())
    }
    /// Admits a new job: the service is not closing and no job is active
    /// (`Busy`), one of the 256 kept jobs gives way to it (`ResourceLimit`
    /// when none is saved), and the capture is still sealed and not empty
    /// (`StaleRequest`). Returns the locked job table, for `launch`, and the
    /// capture.
    fn admit(&self, capture_id: &str) -> Result<(MutexGuard<'_, State>, Capture), Fault> {
        let mut state = self.lock()?;
        if state.closing || state.jobs.values().any(|j| j.snapshot.status.active()) {
            return Err(Fault::new(FaultCode::Busy));
        }
        if state.jobs.len() >= 256 {
            let old = state
                .jobs
                .iter()
                .find(|(_, job)| job.snapshot.journal_saved)
                .map(|(id, _)| id.clone())
                .ok_or_else(|| Fault::new(FaultCode::ResourceLimit))?;
            state.jobs.remove(&old);
        }
        let capture = state
            .captures
            .get(capture_id)
            .filter(|c| c.sealed && c.count > 0)
            .ok_or_else(|| Fault::new(FaultCode::StaleRequest))?
            .clone();
        Ok((state, capture))
    }
    /// Writes an admitted job's journal and header, enters it in the job
    /// table, and runs it on a new thread named `thread`. `names` are the new
    /// names of a copy's roots.
    fn launch(
        self: &Arc<Self>,
        mut state: MutexGuard<'_, State>,
        header: Header,
        names: CopyNames,
        thread: &str,
        owner: usize,
    ) -> Result<Snapshot, Fault> {
        let id = header.id.clone();
        let snapshot = initial(&header);
        let mut journal = open_file(&self.directory.join(format!("{id}.journal")), true)?;
        journal.sync_all().map_err(Fault::from)?;
        publish_header(&self.directory, &header)?;
        state.referenced_captures.insert(header.capture.id.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(ByteProgress::default());
        state.jobs.insert(
            id.clone(),
            Job {
                snapshot: snapshot.clone(),
                durable_end: Some(0),
                evidence: None,
                cancel: cancel.clone(),
                progress: progress.clone(),
            },
        );
        drop(state);
        let service = self.clone();
        if std::thread::Builder::new()
            .name(thread.into())
            .spawn(move || service.run(header, &names, &mut journal, &cancel, &progress, owner))
            .is_err()
        {
            let mut failed = snapshot.clone();
            failed.status = CopyStatus::Failed;
            failed.failure = Some(Fault::new(FaultCode::WorkerUnavailable));
            failed.journal_saved = false;
            if let Ok(mut log) = append_file(&self.directory.join(format!("{id}.journal"))) {
                failed.journal_saved = true;
                if write_record(
                    &mut log,
                    &Event::Finished {
                        snapshot: failed.clone(),
                    },
                )
                .is_err()
                {
                    failed.journal_saved = false;
                }
            }
            self.publish(&failed, 0);
            return Err(Fault::new(FaultCode::WorkerUnavailable));
        }
        Ok(snapshot)
    }
    /// Runs the job's copy or delete, then decides its state and journals the
    /// Finished snapshot, the same way for both.
    fn run(
        &self,
        header: Header,
        names: &CopyNames,
        journal: &mut File,
        cancel: &AtomicBool,
        progress: &ByteProgress,
        owner: usize,
    ) {
        #[cfg(test)]
        let legacy = self.legacy_sync.load(Ordering::Acquire);
        #[cfg(not(test))]
        let legacy = false;
        let log = match writer::JobLog::new(journal, legacy) {
            Ok(log) => log,
            Err(error) => {
                self.publish(&damaged(&header.id, Some(&header), error), 0);
                return;
            }
        };
        let sink = JobSink {
            jobs: self,
            log: Mutex::new(log),
            snapshot: Mutex::new(initial(&header)),
            progress,
            #[cfg(test)]
            between: Mutex::new(None),
        };
        let result = match header.delete {
            // A delete runs no size scan.
            Some(mode) => self.engine(&header.id, || {
                self.delete(&header, mode, owner, cancel, &sink)
            }),
            // The size scan runs beside the copy over its own reader of the
            // sources, and never fails the copy. The job's cancel stops it at
            // any time, and so does the copy's return, whether `Ok`, `Err`,
            // cancelled or a panic. The Finished snapshot keeps whatever
            // `found` and `scan_complete` the scan reached by then.
            None => std::thread::scope(|scope| {
                let scan = std::thread::Builder::new()
                    .name("projectpane-copy-scan".into())
                    .spawn_scoped(scope, || {
                        if self
                            .scan(&header, &progress.scan_stop, &progress.found)
                            .is_ok()
                        {
                            progress.scan_complete.store(true, Ordering::Release);
                        }
                    });
                let stopper = ScanStopper(&progress.scan_stop);
                let result = self.engine(&header.id, || self.copy(&header, names, cancel, &sink));
                drop(stopper);
                // A scan that could not start leaves `scan_complete` false.
                if let Ok(scan) = scan {
                    let _ = scan.join();
                }
                result
            }),
        };
        let JobSink { log, snapshot, .. } = sink;
        let mut log = log.into_inner().unwrap_or_else(PoisonError::into_inner);
        let mut snapshot = snapshot
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        snapshot.status = match &result {
            Ok(()) if snapshot.counts.unknown > 0 => CopyStatus::InterruptedUnknown,
            Ok(()) if snapshot.counts.failed > 0 => CopyStatus::Failed,
            Ok(()) => CopyStatus::Succeeded,
            Err(error) if error.code == FaultCode::Cancelled => CopyStatus::Cancelled,
            Err(_) => CopyStatus::Failed,
        };
        snapshot.failure = result.err();
        snapshot.bytes_copied = progress.copied.load(Ordering::Acquire);
        snapshot.bytes_found = progress.found.load(Ordering::Acquire);
        snapshot.scan_complete = progress.scan_complete.load(Ordering::Acquire);
        snapshot.entries_removed = progress.removed.load(Ordering::Acquire);
        // Reading the OS cache cannot turn a failed barrier into durable evidence.
        // A poisoned writer never appends Finished onto a possibly torn tail.
        let completion = if log.poisoned() {
            Err(snapshot
                .failure
                .clone()
                .unwrap_or_else(|| Fault::new(FaultCode::IoError)))
        } else {
            log.finish(&snapshot)
        };
        #[cfg(test)]
        self.journal_syncs.store(log.syncs(), Ordering::Release);
        match completion {
            Ok(()) => self.publish(&snapshot, log.durable_end()),
            Err(error) => {
                let mut unknown = recover_until(&self.directory, &header, Some(log.durable_end()))
                    .unwrap_or_else(|failure| damaged(&header.id, Some(&header), failure));
                unknown.status = CopyStatus::InterruptedUnknown;
                unknown.journal_saved = false;
                unknown.failure = Some(error);
                unknown.bytes_copied = snapshot.bytes_copied;
                unknown.bytes_found = snapshot.bytes_found;
                unknown.scan_complete = snapshot.scan_complete;
                unknown.entries_removed = snapshot.entries_removed;
                self.publish(&unknown, log.durable_end());
            }
        }
    }
    /// Runs a job's copy or delete, `work`, between the test hooks
    /// `before_copy` and `after_copy`.
    #[cfg_attr(not(test), allow(unused_variables))] // `id` goes only to the test hooks
    fn engine(&self, id: &str, work: impl FnOnce() -> Result<(), Fault>) -> Result<(), Fault> {
        #[cfg(test)]
        {
            if let Some(hook) = take_hook(&self.before_copy) {
                hook(self, id);
            }
        }
        let result = work();
        #[cfg(test)]
        {
            if let Some(hook) = take_hook(&self.after_copy) {
                hook(self, id);
            }
        }
        result
    }
    /// Copies the capture's roots into the destination, reading the sources
    /// in capture order.
    fn copy(
        &self,
        header: &Header,
        names: &CopyNames,
        cancel: &AtomicBool,
        sink: &JobSink,
    ) -> Result<(), Fault> {
        // A copy header always has a destination; `valid_header` and `begin`
        // see to it.
        let destination = header
            .destination
            .as_ref()
            .ok_or_else(|| Fault::new(FaultCode::InvalidState))?;
        let mut sources = self.sources(header)?;
        copy_roots(
            &mut sources,
            destination,
            Some(match header.name.as_deref() {
                Some(name) => RootNames::One(name),
                None => RootNames::New(names),
            }),
            matches!(header.conflict_policy, ConflictPolicy::Skip),
            cancel,
            sink,
        )
    }
    /// Deletes the capture's roots with `mode`, reading the sources in
    /// capture order. Runs on the job's own thread, as a Recycle needs.
    fn delete(
        &self,
        header: &Header,
        mode: DeleteMode,
        owner: usize,
        cancel: &AtomicBool,
        sink: &JobSink,
    ) -> Result<(), Fault> {
        let mut sources = self.sources(header)?;
        delete_roots(&mut sources, mode, owner, cancel, sink)
    }
    /// Sums the sizes under the capture's roots into `found` with a second
    /// reader of the sources. Read only.
    fn scan(&self, header: &Header, stop: &AtomicBool, found: &AtomicU64) -> Result<(), Fault> {
        let roots = self.sources(header)?;
        #[cfg(test)]
        let roots = {
            let gate = take_hook(&self.scan_gate);
            roots.enumerate().map(move |(index, root)| {
                if let Some(gate) = gate {
                    gate(index, stop);
                }
                root
            })
        };
        let mut roots = roots;
        scan_sizes(&mut roots, stop, found)
    }
    /// A fresh reader of the capture's sources, in capture order.
    fn sources(
        &self,
        header: &Header,
    ) -> Result<impl Iterator<Item = Result<OperationSource, Fault>> + Send, Fault> {
        let mut reader = BufReader::new(read_file(
            &self
                .directory
                .join(format!("{}.sources", header.capture.id)),
        )?);
        Ok((0..header.capture.count).map(move |_| {
            read_record::<OperationSource>(&mut reader)?
                .ok_or_else(|| Fault::new(FaultCode::InvalidState))
        }))
    }
    fn publish(&self, snapshot: &Snapshot, durable_end: u64) {
        #[cfg(test)]
        self.published
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((snapshot.outcome_count, durable_end));
        if let Ok(mut state) = self.lock()
            && let Some(job) = state.jobs.get_mut(&snapshot.id)
        {
            job.snapshot = snapshot.clone();
            job.durable_end = Some(durable_end);
            if job.cancel.load(Ordering::Acquire) && job.snapshot.status.active() {
                job.snapshot.status = CopyStatus::CancelRequested;
            }
        }
    }
    pub fn outcomes(
        &self,
        id: &str,
        offset: u64,
        limit: usize,
        filter: OutcomeFilter,
    ) -> Result<OutcomePage, Fault> {
        if !valid_token(id) || limit == 0 || limit > 128 {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        let current = self.lock()?.jobs.get(id).map(|job| {
            (
                job.snapshot.status.active(),
                job.durable_end,
                job.evidence.clone(),
            )
        });
        let (active, durable_end, evidence) = match current {
            Some(value) => value,
            None => (self.snapshot(id)?.status.active(), None, None),
        };
        if active {
            return read_page_until(
                &self.directory,
                id,
                offset,
                limit,
                None,
                durable_end,
                filter,
            );
        }
        let evidence = match evidence {
            Some(evidence) => evidence,
            None => {
                // Read outside the state lock; a terminal job's journal no longer changes.
                let evidence = Arc::new(self.evidence(id, durable_end)?);
                if let Some(job) = self.lock()?.jobs.get_mut(id) {
                    job.evidence = Some(evidence.clone());
                }
                evidence
            }
        };
        read_page_until(
            &self.directory,
            id,
            offset,
            limit,
            Some(&evidence),
            durable_end,
            filter,
        )
    }
    /// Pairing evidence below `durable_end`, with the header's root and
    /// Finished checks when the header reads and validates.
    fn evidence(&self, id: &str, durable_end: Option<u64>) -> Result<Evidence, Fault> {
        match read_one::<Header>(&self.directory.join(format!("{id}.header"))) {
            Ok(header) if valid_header(&header, id) => {
                Ok(replay(&self.directory, &header, durable_end)?.1)
            }
            _ => journal_evidence(&self.directory, id, durable_end),
        }
    }
}
/// A test hook around a job's copy, taken by the next job.
#[cfg(test)]
type CopyHook = Mutex<Option<fn(&CopyJobs, &str)>>;
/// A test hook before each root of a job's size scan, taken by the next job.
#[cfg(test)]
type ScanGate = Mutex<Option<fn(usize, &AtomicBool)>>;
/// Takes a test hook, so it runs once.
#[cfg(test)]
fn take_hook<T>(slot: &Mutex<Option<T>>) -> Option<T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner).take()
}
/// `run()`'s journal and progress, shared by the copy workers. Locks nest as
/// `log`, then `snapshot`, then the job table in `publish`, and never wait on
/// the copy engine.
struct JobSink<'a> {
    jobs: &'a CopyJobs,
    log: Mutex<writer::JobLog<&'a mut File>>,
    snapshot: Mutex<Snapshot>,
    progress: &'a ByteProgress,
    /// Runs once between an intent batch's append and its barrier, so a test
    /// can put other workers' records there.
    #[cfg(test)]
    between: Mutex<Option<fn(&JobSink<'a>)>>,
}
impl<'a> JobSink<'a> {
    fn log(&self) -> Result<MutexGuard<'_, writer::JobLog<&'a mut File>>, Fault> {
        self.log
            .lock()
            .map_err(|_| Fault::new(FaultCode::InvalidState))
    }
    fn snapshot(&self) -> Result<MutexGuard<'_, Snapshot>, Fault> {
        self.snapshot
            .lock()
            .map_err(|_| Fault::new(FaultCode::InvalidState))
    }
}
impl CopySink for JobSink<'_> {
    fn intents(&self, batch: &[(&str, &str)]) -> Result<(), Fault> {
        let through = self.log()?.intents(batch)?;
        #[cfg(test)]
        {
            let between = self
                .between
                .lock()
                .map_err(|_| Fault::new(FaultCode::InvalidState))?
                .take();
            if let Some(between) = between {
                between(self);
            }
        }
        // The log is released between the append and the barrier, so one
        // barrier can cover other workers' intents too. No target changes
        // before it returns.
        let mut log = self.log()?;
        // When an earlier checkpoint covered `through`, whoever ran it
        // published then. Outcomes appended since may not be durable yet, so
        // publishing them here would show counts a crash could lose.
        if log.barrier(through)? {
            let snapshot = self.snapshot()?;
            timed!(Publish, self.jobs.publish(&snapshot, log.durable_end()));
        }
        Ok(())
    }
    fn outcome(&self, item: ItemOutcome) -> Result<(), Fault> {
        let mut log = self.log()?;
        let status = item.status;
        let committed = log.result(&Event::Outcome { item })?;
        let mut snapshot = self.snapshot()?;
        snapshot.counts.add(status);
        snapshot.outcome_count += 1;
        if committed {
            timed!(Publish, self.jobs.publish(&snapshot, log.durable_end()));
        }
        Ok(())
    }
    fn root_done(&self, _: u64) -> Result<(), Fault> {
        let mut log = self.log()?;
        let committed = log.result(&Event::RootDone)?;
        let mut snapshot = self.snapshot()?;
        snapshot.roots_completed += 1;
        if committed {
            self.jobs.publish(&snapshot, log.durable_end());
        }
        #[cfg(test)]
        {
            let id = snapshot.id.clone();
            drop((snapshot, log));
            if let Some(hook) = take_hook(&self.jobs.after_root_done) {
                hook(self.jobs, &id);
            }
        }
        Ok(())
    }
    fn copied(&self, bytes: u64) {
        self.progress.copied.fetch_add(bytes, Ordering::Relaxed);
    }
    fn removed(&self, entries: u64) {
        self.progress.removed.fetch_add(entries, Ordering::Relaxed);
    }
}
fn initial(header: &Header) -> Snapshot {
    Snapshot {
        id: header.id.clone(),
        project_id: header.project_id.clone(),
        status: CopyStatus::Running,
        counts: Counts::default(),
        roots_total: header.capture.count,
        roots_completed: 0,
        outcome_count: 0,
        journal_saved: true,
        failure: None,
        bytes_copied: 0,
        bytes_found: 0,
        scan_complete: false,
        kind: header.kind(),
        entries_removed: 0,
    }
}

/// A copy header (schema 1 or 2) has no `delete` and a folder destination;
/// a delete header (schema 3) has `delete` and neither `destination` nor
/// `name`.
fn valid_header(header: &Header, id: &str) -> bool {
    let shape = match header.schema {
        1 | 2 => {
            header.delete.is_none()
                && header.destination.as_ref().is_some_and(|destination| {
                    destination.kind == EntryKind::Folder
                        && destination.file_index != 0
                        && crate::domain::projects::normalize_absolute_path(&destination.path)
                            .is_ok()
                })
                && header
                    .name
                    .as_ref()
                    .is_none_or(|name| validate_leaf_name(name).is_ok())
        }
        DELETE_SCHEMA => {
            header.delete.is_some() && header.destination.is_none() && header.name.is_none()
        }
        _ => false,
    };
    shape
        && header.id == id
        && valid_token(&header.capture.id)
        && header.capture.count > 0
        && header.capture.count <= 9_007_199_254_740_991
        && header.capture.sealed
        && header.project_id.as_ref().is_none_or(|id| valid_token(id))
}
fn damaged(id: &str, header: Option<&Header>, error: Fault) -> Snapshot {
    Snapshot {
        id: id.into(),
        project_id: header.and_then(|h| h.project_id.clone()),
        status: CopyStatus::InterruptedUnknown,
        counts: Counts {
            unknown: 1,
            ..Counts::default()
        },
        roots_total: header.map_or(0, |h| h.capture.count),
        roots_completed: 0,
        outcome_count: 0,
        journal_saved: false,
        failure: Some(error),
        bytes_copied: 0,
        bytes_found: 0,
        scan_complete: false,
        kind: header.map_or(JobKind::Copy, Header::kind),
        entries_removed: 0,
    }
}
