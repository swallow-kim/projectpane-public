//! Read-only subprocess. A stuck OS call is contained in this process.
use crate::domain::*;
use std::{
    fs::{self, ReadDir},
    io::{self, BufRead, Read, Write},
    mem::size_of,
    path::Path,
};

mod activation;
mod changes;
mod entry;
mod folders;
mod native_id;
mod remote;
mod remote_name;
mod search;
#[cfg(windows)]
mod tracker;
mod view;
mod wire;
#[cfg(windows)]
pub(crate) use changes::verbatim;
use changes::{ChangeSource, recheck_name};
use entry::StoredEntry;
use remote::RemoteFolder;
pub use remote::{Pushed, RemoteRow, RemoteStat, RemoteTarget};
pub(crate) use remote_name::show as show_name;
pub(crate) use search::{End, Found, Query, Results};
pub(crate) use view::compare_names;

#[cfg(test)]
mod payload_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod view_tests;

// Conservative per-allocation allowance, not a process-private-bytes estimate.
const ALLOCATION_OVERHEAD: usize = 32;
const VIEW_SCRATCH_BYTES: usize = 24 * 1024;
#[derive(Default)]
pub struct Listing {
    iterator: Option<ReadDir>,
    root: Option<Box<Path>>,
    /// In place of `iterator` and `root` for a folder on a server.
    remote: Option<RemoteFolder>,
    entries: Vec<StoredEntry>,
    visible: Vec<usize>,
    view: ListingView,
    revision: u64,
    name_bytes: usize,
    cap_reason: Option<&'static str>,
    /// Records changes to `root` from before the enumeration began; set
    /// only for a local folder opened with change tracking.
    tracker: Option<Box<dyn ChangeSource>>,
    /// The file name search this worker runs, if it was asked for one.
    search: Option<search::Search>,
    /// The folder a folder tree is reading, until it has been read to its end.
    folders: Option<ReadDir>,
}

impl Listing {
    pub fn handle(&mut self, request: Request) -> Result<Batch, Fault> {
        match request {
            Request::Open {
                path,
                view,
                track_changes,
            } => {
                view.validate()?;
                let track = track_changes && crate::platform::project_roots::is_local_root(&path);
                let path = AbsolutePath::new(path)?;
                // Drops the previous tracker before a new one opens the folder.
                *self = Self::default();
                self.view = view;
                self.revision = 1;
                // Started before the enumeration so no change between the
                // two is missed; a folder that cannot be tracked still opens.
                let tracker = if track {
                    start_tracker(path.as_path())
                } else {
                    None
                };
                self.iterator = Some(fs::read_dir(path.as_path())?);
                self.tracker = tracker;
                self.root = Some(path.into_boxed_path());
                self.advance(true)
            }
            Request::Advance => self.advance(true),
            Request::Progress => self.advance(false),
            Request::SetView { view } => {
                view.validate()?;
                if self.snapshot_bytes() - self.view.filter.capacity() + view.filter.capacity()
                    > MAX_SNAPSHOT_BYTES
                {
                    return Err(Fault::new(FaultCode::ResourceLimit));
                }
                if self.view != view {
                    self.view = view;
                    self.rebuild_view();
                }
                self.batch(0, BATCH_SIZE)
            }
            // `respond` (wire.rs) answers these itself and never passes them
            // here, so this arm is unreachable through the worker protocol.
            Request::Locate { .. }
            | Request::FindPrefix { .. }
            | Request::Activate { .. }
            | Request::ActivateMany { .. }
            | Request::SearchOpen { .. }
            | Request::SearchRead { .. }
            | Request::FoldersOpen { .. }
            | Request::FoldersNext
            | Request::Sync => Err(Fault::new(FaultCode::InvalidRequest)),
            Request::Window { offset, limit } => {
                if limit == 0 || limit > BATCH_SIZE || offset > self.visible.len() {
                    return Err(Fault::new(FaultCode::InvalidRequest));
                }
                self.batch(offset, limit)
            }
        }
    }

    /// Drops a tracker that has failed so its directory handle is released
    /// while the folder is still shown. The drop joins the tracker thread; no
    /// lock is held here. A later sync then answers `NotTracked`.
    pub(super) fn release_failed_tracker(&mut self) {
        if self
            .tracker
            .as_ref()
            .is_some_and(|tracker| tracker.failed())
        {
            self.tracker = None;
        }
    }

    /// Applies the names recorded since the last sync, or says why a full
    /// read is needed. While enumerating, the names stay recorded for later.
    pub(super) fn sync(&mut self) -> Result<SyncOutcome, Fault> {
        if self.iterator.is_some() {
            return Ok(self.sync_outcome(0, None));
        }
        let (Some(tracker), Some(root)) = (self.tracker.take(), self.root.clone()) else {
            return Ok(self.sync_outcome(0, Some(FullReason::NotTracked)));
        };
        // From here a tracker that is not put back is dropped (no lock is
        // held), so the next full open starts a fresh one.
        if tracker.failed() {
            return Ok(self.sync_outcome(0, Some(FullReason::TrackerFailed)));
        }
        let pending = tracker.take();
        // A failure while the names were gathered may have lost some.
        if tracker.failed() {
            return Ok(self.sync_outcome(0, Some(FullReason::TrackerFailed)));
        }
        let root_ok = tracker.root_matches(&root);
        let outcome = self.apply_checked(
            pending,
            root_ok,
            &mut |name| recheck_name(&root, name),
            &mut || tracker.root_matches(&root),
        );
        if outcome.full_reason != Some(FullReason::TrackerFailed) {
            self.tracker = Some(tracker);
        }
        Ok(outcome)
    }

    pub fn snapshot_bytes(&self) -> usize {
        self.name_bytes
            + self.entries.capacity() * size_of::<StoredEntry>()
            + self.visible.capacity() * size_of::<usize>()
            + self.view.filter.capacity()
            + self.root_length().map_or(0, |length| {
                length + ALLOCATION_OVERHEAD + VIEW_SCRATCH_BYTES
            })
    }

    fn root_length(&self) -> Option<usize> {
        let on_server = self.remote.as_ref().map(|folder| folder.path.path().len());
        on_server.or_else(|| Some(self.root.as_ref()?.as_os_str().len()))
    }

    fn is_read(&self) -> bool {
        let folder = self.remote.as_ref();
        self.iterator.is_none() && folder.is_none_or(|folder| folder.reading.is_none())
    }

    /// Whether one entry stays within the per-row id and wire budget.
    fn fits_wire(entry: &StoredEntry) -> Result<bool, Fault> {
        let display = entry.display();
        let encoded = serde_json::to_vec(&display)
            .map_err(|_| Fault::new(FaultCode::ProtocolError))?
            .len();
        Ok(display.id.len() <= MAX_ENTRY_ID && encoded <= MAX_ENTRY_WIRE_BYTES)
    }

    /// What one retained name adds to `name_bytes`.
    fn name_cost(entry: &StoredEntry) -> usize {
        entry.name.len() + ALLOCATION_OVERHEAD
    }

    /// The entry capacity that holds `len` entries, doubling as `retain` does.
    /// `len` must not exceed `MAX_ENTRIES`.
    fn grown_capacity(&self, len: usize) -> usize {
        let mut capacity = self.entries.capacity();
        while capacity < len {
            capacity = (capacity * 2).clamp(BATCH_SIZE, MAX_ENTRIES);
        }
        capacity
    }

    fn retain(&mut self, entry: StoredEntry) -> Result<bool, Fault> {
        if self.entries.len() == MAX_ENTRIES {
            self.cap_reason = Some("entry_limit");
            return Ok(false);
        }
        if !Self::fits_wire(&entry)? {
            self.cap_reason = Some("payload_budget");
            return Ok(false);
        }
        let capacity = self.entries.capacity();
        let next_capacity = self.grown_capacity(self.entries.len() + 1);
        let cost = Self::name_cost(&entry);
        let index_growth = next_capacity.saturating_sub(self.visible.capacity());
        if self.snapshot_bytes()
            + (next_capacity - capacity) * size_of::<StoredEntry>()
            + index_growth * size_of::<usize>()
            + cost
            > MAX_SNAPSHOT_BYTES
        {
            self.cap_reason = Some("snapshot_budget");
            return Ok(false);
        }
        if next_capacity != capacity {
            self.entries
                .try_reserve_exact(next_capacity - self.entries.len())
                .map_err(|_| Fault::new(FaultCode::ResourceLimit))?;
        }
        if index_growth > 0 {
            self.visible
                .try_reserve_exact(next_capacity - self.visible.len())
                .map_err(|_| Fault::new(FaultCode::ResourceLimit))?;
        }
        // Use the allocator-reported capacity, including any excess reservation.
        if self.snapshot_bytes() + cost > MAX_SNAPSHOT_BYTES {
            return Err(Fault::new(FaultCode::ResourceLimit));
        }
        self.name_bytes += cost;
        if self.matches_filter(&entry) {
            self.visible.push(self.entries.len());
        }
        self.entries.push(entry);
        Ok(true)
    }

    fn advance(&mut self, include_entries: bool) -> Result<Batch, Fault> {
        let start = self.entries.len();
        let offset = self.visible.len();
        let was_loading = self.iterator.is_some();
        while self.entries.len() - start < BATCH_SIZE {
            let Some(iterator) = &mut self.iterator else {
                break;
            };
            let Some(item) = iterator.next() else {
                self.iterator = None;
                break;
            };
            let item = item?;
            let entry = StoredEntry::from_dir_entry(&item);
            if !self.retain(entry)? {
                self.iterator = None;
                break;
            }
        }
        if was_loading && self.iterator.is_none() {
            self.rebuild_view();
            return self.batch(0, if include_entries { BATCH_SIZE } else { 0 });
        }
        self.batch(offset, if include_entries { BATCH_SIZE } else { 0 })
    }

    fn batch(&self, offset: usize, limit: usize) -> Result<Batch, Fault> {
        let mut entries = Vec::new();
        let mut bytes = 0;
        for index in self.visible.iter().skip(offset).take(limit) {
            let entry = self.entries[*index].display();
            let size = serde_json::to_vec(&entry)
                .map_err(|_| Fault::new(FaultCode::ProtocolError))?
                .len();
            if bytes + size > MAX_FRAME - 4096 {
                break;
            }
            bytes += size;
            entries.push(entry);
        }
        let complete = self.is_read();
        let cap_reason = self.cap_reason.filter(|_| complete);
        let result = Batch {
            revision: self.revision.max(1),
            offset,
            entries,
            total: self.visible.len(),
            complete,
            capped: cap_reason.is_some(),
            snapshot_bytes: self.snapshot_bytes(),
            cap_reason: cap_reason.map(str::to_owned),
        };
        if serde_json::to_vec(&result)
            .map_err(|_| Fault::new(FaultCode::ProtocolError))?
            .len()
            >= MAX_FRAME - 2048
        {
            return Err(Fault::new(FaultCode::PayloadLimit));
        }
        Ok(result)
    }
}

#[cfg(windows)]
fn start_tracker(root: &Path) -> Option<Box<dyn ChangeSource>> {
    tracker::ChangeTracker::start(root)
        .ok()
        .map(|tracker| Box::new(tracker) as Box<dyn ChangeSource>)
}

/// Change tracking is Windows-only; elsewhere every sync asks for a full read.
#[cfg(not(windows))]
fn start_tracker(_root: &Path) -> Option<Box<dyn ChangeSource>> {
    None
}

pub fn run() -> io::Result<()> {
    let mut listing = Listing::default();
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut line = Vec::new();
        // Bound malformed input before allocation; parent owns both pipe ends.
        let n = std::io::Read::by_ref(&mut input)
            .take(MAX_FRAME as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            return Ok(());
        }
        if n > MAX_FRAME || !line.ends_with(b"\n") {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let result = serde_json::from_slice::<Request>(&line)
            .map_err(|_| Fault::new(FaultCode::InvalidRequest))
            .and_then(|request| listing.respond(request));
        serde_json::to_writer(&mut output, &result)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
}
