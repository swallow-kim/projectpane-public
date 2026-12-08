use super::*;
use serde::de::DeserializeOwned;
use std::os::windows::ffi::OsStrExt;
use std::{
    fs::OpenOptions,
    io::{BufRead, Read, Seek, SeekFrom, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
};
const RECORD_LIMIT: u64 = 256 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Event {
    Intent { source: String, destination: String },
    Outcome { item: ItemOutcome },
    RootDone,
    Finished { snapshot: Snapshot },
}
pub(super) fn check(path: &Path) -> Result<(), Fault> {
    for p in path.ancestors() {
        match fs::symlink_metadata(p) {
            Ok(m) if m.file_attributes() & 0x400 != 0 => {
                return Err(Fault::new(FaultCode::InvalidPath));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
pub(super) fn pin_directory(path: &Path) -> Result<Vec<File>, Fault> {
    let mut pins = Vec::new();
    for ancestor in path.ancestors() {
        check(ancestor)?;
        let pin = OpenOptions::new()
            .access_mode(0x80)
            .share_mode(1)
            .custom_flags(0x02000000 | 0x00200000)
            .open(ancestor)
            .map_err(Fault::from)?;
        if pin.metadata().map_err(Fault::from)?.file_attributes() & 0x400 != 0 {
            return Err(Fault::new(FaultCode::UnsafeReparsePoint));
        }
        pins.push(pin);
    }
    Ok(pins)
}
pub(super) fn open_file(path: &Path, new: bool) -> Result<File, Fault> {
    check(path)?;
    let mut options = OpenOptions::new();
    options
        .write(true)
        .read(true)
        .share_mode(1)
        .custom_flags(0x00200000);
    if new {
        options.create_new(true);
    } else {
        options.create(true).truncate(false);
    }
    options.open(path).map_err(Fault::from)
}
pub(super) fn append_file(path: &Path) -> Result<File, Fault> {
    check(path)?;
    OpenOptions::new()
        .append(true)
        .share_mode(1)
        .custom_flags(0x00200000)
        .open(path)
        .map_err(Fault::from)
}
pub(super) fn read_file(path: &Path) -> Result<File, Fault> {
    check(path)?;
    OpenOptions::new()
        .read(true)
        .share_mode(3)
        .custom_flags(0x00200000)
        .open(path)
        .map_err(Fault::from)
}
pub(super) fn record_bytes(value: &impl Serialize) -> Result<Vec<u8>, Fault> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| Fault::new(FaultCode::InvalidState))?;
    if bytes.len() as u64 >= RECORD_LIMIT {
        return Err(Fault::new(FaultCode::PayloadLimit));
    }
    bytes.push(b'\n');
    Ok(bytes)
}
pub(super) fn write_record(file: &mut File, value: &impl Serialize) -> Result<(), Fault> {
    file.write_all(&record_bytes(value)?).map_err(Fault::from)?;
    file.sync_data().map_err(Fault::from)
}

pub(super) fn publish_header(directory: &Path, header: &Header) -> Result<(), Fault> {
    let pending = directory.join(format!("{}.pending", header.id));
    let target = directory.join(format!("{}.header", header.id));
    let mut file = open_file(&pending, true)?;
    write_record(&mut file, header)?;
    file.sync_all().map_err(Fault::from)?;
    drop(file);
    let source: Vec<u16> = pending.as_os_str().encode_wide().chain([0]).collect();
    let target: Vec<u16> = target.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: live NUL-terminated paths. No REPLACE_EXISTING flag: an existing header is never overwritten.
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::MoveFileExW(source.as_ptr(), target.as_ptr(), 0x8)
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
pub(super) fn write_capture_batch(
    file: &mut File,
    sources: &[OperationSource],
) -> Result<(), Fault> {
    for source in sources {
        let mut bytes =
            serde_json::to_vec(source).map_err(|_| Fault::new(FaultCode::InvalidState))?;
        if bytes.len() as u64 >= RECORD_LIMIT {
            return Err(Fault::new(FaultCode::PayloadLimit));
        }
        bytes.push(b'\n');
        file.write_all(&bytes).map_err(Fault::from)?;
    }
    file.sync_data().map_err(Fault::from)
}
pub(super) fn read_record<T: DeserializeOwned>(
    reader: &mut impl BufRead,
) -> Result<Option<T>, Fault> {
    let mut line = Vec::new();
    let read = reader
        .take(RECORD_LIMIT)
        .read_until(b'\n', &mut line)
        .map_err(Fault::from)?;
    if read == 0 {
        return Ok(None);
    }
    if line.last() != Some(&b'\n') {
        return Err(Fault::new(FaultCode::InvalidState));
    }
    serde_json::from_slice(&line)
        .map(Some)
        .map_err(|_| Fault::new(FaultCode::InvalidState))
}
pub(super) fn read_one<T: DeserializeOwned>(path: &Path) -> Result<T, Fault> {
    let mut reader = BufReader::new(read_file(path)?);
    let value = read_record(&mut reader)?.ok_or_else(|| Fault::new(FaultCode::InvalidState))?;
    if !reader.fill_buf().map_err(Fault::from)?.is_empty() {
        return Err(Fault::new(FaultCode::InvalidState));
    }
    Ok(value)
}
/// The most intents a journal may hold without an outcome at one time.
pub(super) const MAX_PENDING_INTENTS: usize = 4096;
/// What reading a journal proved, beyond its counts. Outcome pages use it to
/// place each recovered unknown at its intent and to stop at the first rejection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Evidence {
    /// Sorted start offsets of intents that never got an outcome.
    pub unresolved: Vec<u64>,
    /// Offset of the first record the reader rejected.
    pub corrupt_at: Option<u64>,
}
fn unknown(source: String, destination: String) -> ItemOutcome {
    ItemOutcome {
        source,
        destination: Some(destination),
        status: ItemStatus::Unknown,
        hresult: i32::MIN,
    }
}
/// A record that pairing leaves to the caller.
enum Paired {
    /// An outcome that pairing accepted.
    Outcome(ItemStatus),
    RootDone(u64),
    Finished(u64, Snapshot),
}
/// Reads a journal below its durable end and pairs every intent with its outcome
/// by exact (source, destination). Several intents may be pending at once.
/// Shared by `replay` and `journal_evidence`; nothing is ever replayed.
struct Pairing {
    reader: BufReader<std::io::Take<File>>,
    limit: u64,
    pending: BTreeMap<String, (String, u64)>,
    evidence: Evidence,
}
impl Pairing {
    fn open(directory: &Path, id: &str, durable_end: Option<u64>) -> Result<Self, Fault> {
        let limit = durable_end.unwrap_or(u64::MAX);
        let file = read_file(&directory.join(format!("{id}.journal")))?;
        Ok(Self {
            reader: BufReader::new(file.take(limit)),
            limit,
            pending: BTreeMap::new(),
            evidence: Evidence::default(),
        })
    }
    /// The offset of the next unread byte.
    fn position(&self) -> u64 {
        self.limit - self.reader.get_ref().limit() - self.reader.buffer().len() as u64
    }
    /// Pairs intents and outcomes until a record needs the caller. `None` at the
    /// end of the readable journal or after a rejected record.
    fn next(&mut self) -> Option<Paired> {
        if self.evidence.corrupt_at.is_some() {
            return None;
        }
        loop {
            let at = self.position();
            let accepted = match read_record::<Event>(&mut self.reader) {
                Ok(None) => return None,
                Err(_) => false,
                Ok(Some(Event::Intent {
                    source,
                    destination,
                })) => {
                    let room = self.pending.len() < MAX_PENDING_INTENTS
                        && !self.pending.contains_key(&destination);
                    if room {
                        self.pending.insert(destination, (source, at));
                    }
                    room
                }
                Ok(Some(Event::Outcome { item })) => {
                    if let Some(destination) = &item.destination
                        && self
                            .pending
                            .get(destination)
                            .is_some_and(|(source, _)| source == &item.source)
                    {
                        self.pending.remove(destination);
                        return Some(Paired::Outcome(item.status));
                    }
                    // Intent-less outcomes stay valid as they are today.
                    if matches!(item.status, ItemStatus::Skipped | ItemStatus::Failed)
                        || self.pending.is_empty()
                    {
                        return Some(Paired::Outcome(item.status));
                    }
                    false
                }
                Ok(Some(Event::RootDone)) => return Some(Paired::RootDone(at)),
                Ok(Some(Event::Finished { snapshot })) => {
                    return Some(Paired::Finished(at, snapshot));
                }
            };
            if !accepted {
                self.reject(at);
                return None;
            }
        }
    }
    fn reject(&mut self, at: u64) {
        self.evidence.corrupt_at = Some(at);
    }
    /// Whether a pending intent targets `root` or lies inside it.
    fn pending_within(&self, root: &str) -> bool {
        self.pending
            .range::<str, _>((std::ops::Bound::Included(root), std::ops::Bound::Unbounded))
            .take_while(|(destination, _)| destination.starts_with(root))
            .any(|(destination, _)| {
                let rest = &destination[root.len()..];
                rest.is_empty() || rest.starts_with('\\')
            })
    }
    /// Every pending intent becomes unknown. Returns how many.
    fn resolve(&mut self) -> u64 {
        let pending = std::mem::take(&mut self.pending);
        let count = pending.len() as u64;
        self.evidence
            .unresolved
            .extend(pending.into_values().map(|(_, at)| at));
        count
    }
    fn at_end(&mut self) -> Result<bool, Fault> {
        Ok(self.reader.fill_buf().map_err(Fault::from)?.is_empty())
    }
    /// Ends the read: returns how many intents became unknown, and the evidence.
    fn end(mut self) -> (u64, Evidence) {
        let unknown = self.resolve();
        self.evidence.unresolved.sort_unstable();
        (unknown, self.evidence)
    }
}
/// Names each root's target from `<capture>.sources`, read lazily and in
/// order. A delete job's target is the root itself.
struct RootTargets<'a> {
    directory: &'a Path,
    header: &'a Header,
    reader: Option<BufReader<File>>,
    read: u64,
}
impl RootTargets<'_> {
    /// The target path of root `index`. `None` when the manifest is missing or
    /// unreadable there.
    fn target(&mut self, index: u64) -> Option<String> {
        if self.reader.is_none() {
            let path = self
                .directory
                .join(format!("{}.sources", self.header.capture.id));
            self.reader = Some(BufReader::new(read_file(&path).ok()?));
        }
        let reader = self.reader.as_mut()?;
        let mut source = None;
        while self.read <= index {
            source = Some(read_record::<OperationSource>(reader).ok()??);
            self.read += 1;
        }
        let source = source?;
        if self.header.delete.is_some() {
            return Some(source.path);
        }
        let leaf = match self.header.name.as_deref() {
            Some(name) => name,
            None => Path::new(&source.path).file_name()?.to_str()?,
        };
        Some(
            Path::new(&self.header.destination.as_ref()?.path)
                .join(leaf)
                .to_str()?
                .to_owned(),
        )
    }
}
/// Rebuilds a job's snapshot and its evidence from the journal below `durable_end`.
pub(super) fn replay(
    directory: &Path,
    header: &Header,
    durable_end: Option<u64>,
) -> Result<(Snapshot, Evidence), Fault> {
    let mut snapshot = initial(header);
    snapshot.status = CopyStatus::InterruptedUnknown;
    let mut pairing = Pairing::open(directory, &header.id, durable_end)?;
    let mut roots = RootTargets {
        directory,
        header,
        reader: None,
        read: 0,
    };
    while let Some(paired) = pairing.next() {
        match paired {
            Paired::Outcome(status) => {
                snapshot.counts.add(status);
                snapshot.outcome_count += 1;
            }
            Paired::RootDone(at) => {
                if snapshot.roots_completed >= snapshot.roots_total
                    || (!pairing.pending.is_empty()
                        && roots
                            .target(snapshot.roots_completed)
                            .is_none_or(|root| pairing.pending_within(&root)))
                {
                    pairing.reject(at);
                    break;
                }
                snapshot.roots_completed += 1;
            }
            Paired::Finished(at, finished) => {
                let unknown = pairing.resolve();
                snapshot.counts.unknown += unknown;
                snapshot.outcome_count += unknown;
                if finished.id == header.id
                    && finished.kind == header.kind()
                    && finished.project_id == header.project_id
                    && finished.roots_total == header.capture.count
                    && finished.roots_completed == snapshot.roots_completed
                    && finished.outcome_count == snapshot.outcome_count
                    && finished.counts == snapshot.counts
                    && !finished.status.active()
                    && finished.roots_completed <= finished.roots_total
                    && (finished.status != CopyStatus::Succeeded
                        || (finished.roots_completed == finished.roots_total
                            && finished.counts.failed == 0
                            && finished.counts.unknown == 0
                            && finished.failure.is_none()
                            && finished.journal_saved))
                    && pairing.at_end()?
                {
                    return Ok((finished, pairing.end().1));
                }
                pairing.reject(at);
                break;
            }
        }
    }
    let (unknown, evidence) = pairing.end();
    snapshot.counts.unknown += unknown;
    snapshot.outcome_count += unknown;
    if evidence.corrupt_at.is_some() {
        snapshot.journal_saved = false;
    }
    Ok((snapshot, evidence))
}
/// The pairing evidence of a journal whose header is unusable: no root or
/// Finished checks.
pub(super) fn journal_evidence(
    directory: &Path,
    id: &str,
    durable_end: Option<u64>,
) -> Result<Evidence, Fault> {
    let mut pairing = Pairing::open(directory, id, durable_end)?;
    while pairing.next().is_some() {}
    Ok(pairing.end().1)
}
pub(super) fn recover(directory: &Path, header: &Header) -> Result<Snapshot, Fault> {
    recover_until(directory, header, None)
}
pub(super) fn recover_until(
    directory: &Path,
    header: &Header,
    durable_end: Option<u64>,
) -> Result<Snapshot, Fault> {
    Ok(replay(directory, header, durable_end)?.0)
}
#[cfg(test)]
pub(super) fn read_page(
    directory: &Path,
    id: &str,
    offset: u64,
    limit: usize,
    terminal: bool,
) -> Result<OutcomePage, Fault> {
    let evidence = if terminal {
        Some(journal_evidence(directory, id, None)?)
    } else {
        None
    };
    read_page_until(
        directory,
        id,
        offset,
        limit,
        evidence.as_ref(),
        None,
        OutcomeFilter::All,
    )
}
/// Journal bytes a `Problems` page scans past its offset before it ends, kept
/// items or not, so a long run of dropped outcomes never makes one page read
/// the whole journal.
pub(super) const FILTER_SCAN_BYTES: u64 = 8 * 1024 * 1024;
/// One page of outcomes. `terminal` is `None` while the job is active; for a
/// finished job it is the journal's evidence, so each recovered unknown appears
/// once, at its intent, and the page stops at the first rejected record.
/// `filter` drops the outcomes it does not keep; `next_offset` still moves past
/// them, and a `Problems` page may end empty at its scan budget.
pub(super) fn read_page_until(
    directory: &Path,
    id: &str,
    offset: u64,
    limit: usize,
    terminal: Option<&Evidence>,
    durable_end: Option<u64>,
    filter: OutcomeFilter,
) -> Result<OutcomePage, Fault> {
    let mut file = read_file(&directory.join(format!("{id}.journal")))?;
    let physical_end = file.metadata().map_err(Fault::from)?.len();
    let mut end = durable_end.unwrap_or(physical_end).min(physical_end);
    if offset > end {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    if offset > 0 {
        file.seek(SeekFrom::Start(offset - 1))
            .map_err(Fault::from)?;
        let mut previous = [0];
        file.read_exact(&mut previous).map_err(Fault::from)?;
        if previous[0] != b'\n' {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
    }
    let corrupt_at = terminal.and_then(|evidence| evidence.corrupt_at);
    if let Some(corrupt_at) = corrupt_at {
        if offset >= corrupt_at {
            return Ok(OutcomePage {
                items: Vec::new(),
                next_offset: offset,
                done: true,
                failure: Some(Fault::new(FaultCode::InvalidState)),
            });
        }
        end = end.min(corrupt_at);
    }
    file.seek(SeekFrom::Start(offset)).map_err(Fault::from)?;
    let mut reader = BufReader::new(file);
    let mut items = Vec::new();
    let mut bytes = 128usize;
    let mut next_offset = offset;
    let mut failure = None;
    while items.len() < limit {
        let before = reader.stream_position().map_err(Fault::from)?;
        if before >= end
            || (filter == OutcomeFilter::Problems && before - offset >= FILTER_SCAN_BYTES)
        {
            break;
        }
        let item = match read_record::<Event>(&mut reader) {
            Ok(Some(Event::Intent {
                source,
                destination,
            })) => terminal
                .filter(|evidence| evidence.unresolved.binary_search(&before).is_ok())
                .map(|_| unknown(source, destination)),
            Ok(Some(Event::Outcome { item })) => Some(item),
            Ok(Some(Event::RootDone | Event::Finished { .. })) => None,
            Ok(None) => break,
            Err(error) => {
                if terminal.is_some() {
                    failure = Some(error);
                    next_offset = end;
                }
                break;
            }
        };
        if let Some(item) = item.filter(|item| filter.keeps(item.status)) {
            let size = serde_json::to_vec(&item)
                .map_err(|_| Fault::new(FaultCode::InvalidState))?
                .len()
                + 1;
            if bytes + size >= RECORD_LIMIT as usize {
                if items.is_empty() {
                    return Err(Fault::new(FaultCode::PayloadLimit));
                }
                break;
            }
            bytes += size;
            items.push(item);
        }
        next_offset = reader.stream_position().map_err(Fault::from)?;
    }
    // Reaching the rejected record fails the page, also when the item limit
    // lands exactly on it.
    if failure.is_none() && corrupt_at.is_some_and(|corrupt_at| next_offset >= corrupt_at) {
        failure = Some(Fault::new(FaultCode::InvalidState));
    }
    Ok(OutcomePage {
        items,
        next_offset,
        done: terminal.is_some() && next_offset >= end,
        failure,
    })
}
