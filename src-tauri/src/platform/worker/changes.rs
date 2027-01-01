//! Names a change notification reported, applied to the finished listing one
//! by one instead of reading the folder again.

use super::{Listing, entry::StoredEntry, view::compare};
use crate::domain::*;
#[cfg(any(windows, test))]
use std::ffi::OsString;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    mem::size_of,
    path::Path,
};

/// Where a tracked listing takes the names that changed since the last take.
/// The change tracker is the real one; tests put a fake in its place.
pub(super) trait ChangeSource: Send {
    /// Every recorded name, overflow and limit at once; the set starts empty.
    fn take(&self) -> PendingChanges;
    /// Recording stopped on an error; later changes are not recorded.
    fn failed(&self) -> bool;
    /// The watched folder is still the one at `root`.
    fn root_matches(&self, root: &Path) -> bool;
}

/// Names to check again, deduplicated. Past either limit the names are
/// dropped and only the fact that a full read is needed remains.
#[derive(Default)]
pub(super) struct PendingChanges {
    names: HashSet<Box<OsStr>>,
    #[cfg_attr(
        all(not(windows), not(test)),
        expect(dead_code, reason = "only the Windows change tracker records names")
    )]
    bytes: usize,
    overflow: bool,
    limit: bool,
}

impl PendingChanges {
    /// Recording is reached only from the Windows tracker (and tests).
    #[cfg(any(windows, test))]
    pub(super) fn record(&mut self, name: &OsStr) {
        if self.overflow || self.limit || self.names.contains(name) {
            return;
        }
        let bytes = name.as_encoded_bytes().len();
        if self.names.len() >= MAX_PENDING_NAMES || self.bytes + bytes > MAX_PENDING_NAME_BYTES {
            self.clear();
            self.limit = true;
            return;
        }
        self.names.insert(name.into());
        self.bytes += bytes;
    }

    #[cfg(any(windows, test))]
    pub(super) fn mark_overflow(&mut self) {
        self.clear();
        self.overflow = true;
    }

    pub(super) fn len(&self) -> usize {
        self.names.len()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.names.is_empty() && !self.overflow && !self.limit
    }

    #[cfg(any(windows, test))]
    fn clear(&mut self) {
        self.names = HashSet::new();
        self.bytes = 0;
    }
}

/// What checking one name again found.
pub(super) enum Recheck {
    /// The entry under exactly the name that was checked, as it is spelled
    /// on disk. Return it only when that exact spelling exists: a case-only
    /// rename reports both spellings, and the old one must answer `Absent`.
    Present(StoredEntry),
    Absent,
    Failed,
}

/// Looks one name up again under `root`, as the enumeration would list it.
/// The name must match the on-disk spelling exactly: after a case-only
/// rename the old spelling still finds the same file, but is `Absent`.
#[cfg(windows)]
pub(super) fn recheck_name(root: &Path, name: &OsStr) -> Recheck {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::{ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{FindClose, FindFirstFileW, FindNextFileW, WIN32_FIND_DATAW},
    };
    let wanted: Vec<u16> = name.encode_wide().collect();
    // `FindFirstFileW` reads its last component as a pattern (`<`, `>` and
    // `"` are wildcards too). A file name never holds one of these, so such
    // a name cannot be checked exactly.
    if wanted.is_empty()
        || wanted.iter().any(|unit| {
            matches!(
                char::from_u32(u32::from(*unit)),
                Some('\0' | '"' | '*' | '/' | '<' | '>' | '?' | '\\')
            )
        })
    {
        return Recheck::Failed;
    }
    let Some(mut path) = verbatim(root) else {
        return Recheck::Failed;
    };
    if path.last() != Some(&u16::from(b'\\')) {
        path.push(u16::from(b'\\'));
    }
    path.extend_from_slice(&wanted);
    path.push(0);
    /// Closes the search handle exactly once, on every return.
    struct Search(HANDLE);
    impl Drop for Search {
        fn drop(&mut self) {
            // SAFETY: handle category 7: a live search handle returned by
            // `FindFirstFileW`, owned by this guard and closed only here.
            unsafe {
                FindClose(self.0);
            }
        }
    }
    let mut data = WIN32_FIND_DATAW::default();
    // SAFETY: FFI category 8: `path` is an initialized NUL-terminated UTF-16
    // string and `data` an exclusive initialized output; neither is retained.
    let search = unsafe { FindFirstFileW(path.as_ptr(), &mut data) };
    if search == INVALID_HANDLE_VALUE {
        return match std::io::Error::last_os_error().kind() {
            std::io::ErrorKind::NotFound => Recheck::Absent,
            _ => Recheck::Failed,
        };
    }
    let search = Search(search);
    // More than one entry can answer the same name (a case-sensitive folder
    // holding `a.txt` and `A.txt`, or a short-name match); keep the one
    // spelled exactly as asked.
    loop {
        let found = data
            .cFileName
            .iter()
            .position(|unit| *unit == 0)
            .map_or(&data.cFileName[..], |end| &data.cFileName[..end]);
        if found == wanted.as_slice() {
            break;
        }
        // SAFETY: FFI category 8: the live search handle held by `search`
        // and an exclusive initialized output that the call does not retain.
        if unsafe { FindNextFileW(search.0, &mut data) } == 0 {
            return match std::io::Error::last_os_error().raw_os_error() {
                Some(code) if code == ERROR_NO_MORE_FILES as i32 => Recheck::Absent,
                _ => Recheck::Failed,
            };
        }
    }
    Recheck::Present(StoredEntry::from_find_data(
        name,
        data.dwFileAttributes,
        data.dwReserved0,
        (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow),
        (u64::from(data.ftLastWriteTime.dwHighDateTime) << 32)
            | u64::from(data.ftLastWriteTime.dwLowDateTime),
    ))
}

/// `root` as an absolute verbatim (`\\?\`) path, so a name joined to it
/// reaches the file system unchanged (no trailing dot or space trimming)
/// and long paths work, as they do for the enumeration.
#[cfg(windows)]
pub(crate) fn verbatim(root: &Path) -> Option<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().collect() };
    let absolute: Vec<u16> = std::path::absolute(root)
        .ok()?
        .as_os_str()
        .encode_wide()
        .collect();
    Some(
        if absolute.starts_with(&wide(r"\\?\")) || absolute.starts_with(&wide(r"\\.\")) {
            absolute
        } else if let Some(share) = absolute.strip_prefix(wide(r"\\").as_slice()) {
            [wide(r"\\?\UNC\").as_slice(), share].concat()
        } else {
            [wide(r"\\?\").as_slice(), &absolute].concat()
        },
    )
}

/// Tracking never starts off Windows; this keeps a source usable in tests.
#[cfg(not(windows))]
pub(super) fn recheck_name(root: &Path, name: &OsStr) -> Recheck {
    match std::fs::symlink_metadata(root.join(name)) {
        Ok(metadata) => Recheck::Present(StoredEntry::from_metadata(name, &metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Recheck::Absent,
        Err(_) => Recheck::Failed,
    }
}

// Notification parsing feeds only the Windows tracker (and tests).
#[cfg(any(windows, test))]
const NOTIFY_HEADER: usize = 12;

/// Reads a chain of `FILE_NOTIFY_INFORMATION` records. An empty buffer means
/// the system dropped notifications; a malformed one is treated the same way.
#[cfg(any(windows, test))]
pub(super) fn parse_notifications(buffer: &[u8], pending: &mut PendingChanges) {
    if buffer.is_empty() {
        pending.mark_overflow();
        return;
    }
    let mut offset = 0;
    loop {
        let Some((next, name)) = parse_record(&buffer[offset..]) else {
            pending.mark_overflow();
            return;
        };
        if let Some(name) = name {
            pending.record(&name);
        }
        if next == 0 {
            return;
        }
        match offset.checked_add(next) {
            Some(following) if following < buffer.len() => offset = following,
            _ => {
                pending.mark_overflow();
                return;
            }
        }
    }
}

#[cfg(any(windows, test))]
fn read_u32(bytes: &[u8], at: usize) -> Option<usize> {
    let raw = <[u8; 4]>::try_from(bytes.get(at..at.checked_add(4)?)?).ok()?;
    usize::try_from(u32::from_le_bytes(raw)).ok()
}

/// One record: the offset of the next record (0 for the last) and the name
/// of the entry that changed, if the record names one.
#[cfg(any(windows, test))]
fn parse_record(record: &[u8]) -> Option<(usize, Option<OsString>)> {
    let next = read_u32(record, 0)?;
    let length = read_u32(record, 8)?;
    let end = NOTIFY_HEADER.checked_add(length)?;
    if length == 0 || !length.is_multiple_of(2) || (next != 0 && next < end) {
        return None;
    }
    let units: Vec<u16> = record
        .get(NOTIFY_HEADER..end)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    // The watch is not recursive: a separator or NUL is never a valid
    // component name and must not reach a path join.
    if units.iter().any(|unit| matches!(*unit, 0 | 0x2f | 0x5c)) {
        return None;
    }
    // A stream change arrives as `name:stream[:type]`; the file itself is
    // the entry that changed. Dot entries are never listed.
    let file = units.split(|unit| *unit == 0x3a).next().unwrap_or_default();
    if file.is_empty() || file == [0x2e] || file == [0x2e, 0x2e] {
        return Some((next, None));
    }
    #[cfg(windows)]
    let name = {
        use std::os::windows::ffi::OsStringExt;
        OsString::from_wide(file)
    };
    #[cfg(not(windows))]
    let name = OsString::from(String::from_utf16_lossy(file));
    Some((next, Some(name)))
}

/// A name the listing does not hold that looks like an 8.3 alias: the
/// notification may refer to a long name under another spelling.
fn is_short_alias(name: &OsStr) -> bool {
    name.as_encoded_bytes().contains(&b'~') && name.to_string_lossy().encode_utf16().count() <= 12
}

struct Plan {
    removed: Vec<usize>,
    updated: Vec<(usize, StoredEntry)>,
    added: Vec<StoredEntry>,
}

impl Listing {
    /// Applies every pending name or none. With `root_ok` false nothing
    /// changes and the answer is `RootChanged`.
    /// `apply_checked` without the second root check; tests use it.
    #[cfg(test)]
    pub(super) fn apply_changes(
        &mut self,
        pending: PendingChanges,
        root_ok: bool,
        recheck: &mut dyn FnMut(&OsStr) -> Recheck,
    ) -> SyncOutcome {
        self.apply_checked(pending, root_ok, recheck, &mut || true)
    }

    /// `apply_changes`, asking `root_still_ok` once more after every name is
    /// checked again: a folder moved meanwhile makes the answers unreliable,
    /// so nothing is applied and the answer is `RootChanged`.
    pub(super) fn apply_checked(
        &mut self,
        pending: PendingChanges,
        root_ok: bool,
        recheck: &mut dyn FnMut(&OsStr) -> Recheck,
        root_still_ok: &mut dyn FnMut() -> bool,
    ) -> SyncOutcome {
        debug_assert!(self.iterator.is_none());
        let plan = match self.plan_changes(&pending, root_ok, recheck, root_still_ok) {
            Ok(plan) => plan,
            Err(reason) => return self.sync_outcome(0, Some(reason)),
        };
        let applied = plan.removed.len() + plan.updated.len() + plan.added.len();
        self.commit_changes(plan);
        if applied > 0 {
            self.revision += 1;
        }
        self.sync_outcome(applied, None)
    }

    pub(super) fn sync_outcome(
        &self,
        applied: usize,
        full_reason: Option<FullReason>,
    ) -> SyncOutcome {
        SyncOutcome {
            revision: self.revision.max(1),
            total: self.visible.len(),
            applied,
            full_reason,
        }
    }

    /// Every check that can refuse the changes, in order. Only capacity may
    /// be reserved here; entries, the view and the revision stay as they are.
    fn plan_changes(
        &mut self,
        pending: &PendingChanges,
        root_ok: bool,
        recheck: &mut dyn FnMut(&OsStr) -> Recheck,
        root_still_ok: &mut dyn FnMut() -> bool,
    ) -> Result<Plan, FullReason> {
        if !root_ok {
            return Err(FullReason::RootChanged);
        }
        if pending.overflow {
            return Err(FullReason::Overflow);
        }
        if pending.limit {
            return Err(FullReason::PendingLimit);
        }
        if self.cap_reason.is_some() {
            return Err(FullReason::Capped);
        }
        if pending.len() > MAX_SYNC_CHANGES {
            return Err(FullReason::TooMany);
        }
        // One pass over the entries finds the index of every pending name.
        let mut known: HashMap<&OsStr, Option<usize>> =
            pending.names.iter().map(|name| (&**name, None)).collect();
        if !known.is_empty() {
            for (index, entry) in self.entries.iter().enumerate() {
                if let Some(slot) = known.get_mut(&*entry.name) {
                    *slot = Some(index);
                }
            }
        }
        if known
            .iter()
            .any(|(name, index)| index.is_none() && is_short_alias(name))
        {
            return Err(FullReason::ShortName);
        }
        let mut checked = Vec::with_capacity(known.len());
        for (name, index) in known {
            match recheck(name) {
                Recheck::Failed => return Err(FullReason::TrackerFailed),
                found => checked.push((index, found)),
            }
        }
        if !root_still_ok() {
            return Err(FullReason::RootChanged);
        }
        let mut plan = Plan {
            removed: Vec::new(),
            updated: Vec::new(),
            added: Vec::new(),
        };
        for (index, found) in checked {
            match (index, found) {
                (Some(index), Recheck::Absent) => plan.removed.push(index),
                (Some(index), Recheck::Present(entry)) => {
                    let old = &self.entries[index];
                    debug_assert_eq!(old.name, entry.name);
                    if (old.kind, old.size_bytes, old.modified_at_ms)
                        != (entry.kind, entry.size_bytes, entry.modified_at_ms)
                    {
                        plan.updated.push((index, entry));
                    }
                }
                (None, Recheck::Present(entry)) => plan.added.push(entry),
                (None, Recheck::Absent) | (_, Recheck::Failed) => {}
            }
        }
        if !plan
            .updated
            .iter()
            .map(|(_, entry)| entry)
            .chain(&plan.added)
            .all(|entry| Self::fits_wire(entry).unwrap_or(false))
        {
            return Err(FullReason::Capped);
        }
        self.reserve_for(&plan)?;
        plan.removed.sort_unstable();
        Ok(plan)
    }

    /// The limits `retain` keeps, for the listing after the plan is applied.
    fn reserve_for(&mut self, plan: &Plan) -> Result<(), FullReason> {
        let len = self.entries.len() - plan.removed.len() + plan.added.len();
        if len > MAX_ENTRIES {
            return Err(FullReason::Capped);
        }
        let freed: usize = plan
            .removed
            .iter()
            .map(|index| Self::name_cost(&self.entries[*index]))
            .sum();
        let cost: usize = plan.added.iter().map(Self::name_cost).sum();
        let capacity = self.entries.capacity();
        let next_capacity = self.grown_capacity(len);
        let index_growth = next_capacity.saturating_sub(self.visible.capacity());
        // `freed` is part of `name_bytes`, so the subtraction cannot wrap.
        let fits = |snapshot: usize| snapshot + cost - freed <= MAX_SNAPSHOT_BYTES;
        if !fits(
            self.snapshot_bytes()
                + (next_capacity - capacity) * size_of::<StoredEntry>()
                + index_growth * size_of::<usize>(),
        ) {
            return Err(FullReason::Capped);
        }
        if next_capacity != capacity {
            self.entries
                .try_reserve_exact(next_capacity - self.entries.len())
                .map_err(|_| FullReason::Capped)?;
        }
        if index_growth > 0 {
            self.visible
                .try_reserve_exact(next_capacity - self.visible.len())
                .map_err(|_| FullReason::Capped)?;
        }
        // Use the allocator-reported capacity, including any excess reservation.
        if !fits(self.snapshot_bytes()) {
            return Err(FullReason::Capped);
        }
        Ok(())
    }

    fn commit_changes(&mut self, plan: Plan) {
        for index in &plan.removed {
            self.unlist(*index);
            self.name_bytes -= Self::name_cost(&self.entries[*index]);
        }
        for (index, entry) in plan.updated {
            self.unlist(index);
            let stored = &mut self.entries[index];
            stored.kind = entry.kind;
            stored.size_bytes = entry.size_bytes;
            stored.modified_at_ms = entry.modified_at_ms;
            self.list(index);
        }
        if !plan.removed.is_empty() {
            let removed = &plan.removed;
            let mut index = 0;
            self.entries.retain(|_| {
                let keep = removed.binary_search(&index).is_err();
                index += 1;
                keep
            });
            for position in &mut self.visible {
                *position -= removed.partition_point(|gone| gone < position);
            }
        }
        for entry in plan.added {
            self.name_bytes += Self::name_cost(&entry);
            self.entries.push(entry);
            self.list(self.entries.len() - 1);
        }
    }

    /// Takes the entry out of the view if it is shown there.
    fn unlist(&mut self, index: usize) {
        let entries = &self.entries;
        let view = &self.view;
        if let Ok(position) = self
            .visible
            .binary_search_by(|other| compare(&entries[*other], &entries[index], view))
        {
            self.visible.remove(position);
        }
    }

    /// Puts the entry where a full sort would, if the filter shows it.
    fn list(&mut self, index: usize) {
        if !self.matches_filter(&self.entries[index]) {
            return;
        }
        let entries = &self.entries;
        let view = &self.view;
        let position = self
            .visible
            .binary_search_by(|other| compare(&entries[*other], &entries[index], view))
            .unwrap_or_else(|position| position);
        self.visible.insert(position, index);
    }
}

#[cfg(test)]
#[path = "changes_tests.rs"]
mod tests;
