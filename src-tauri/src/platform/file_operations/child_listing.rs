//! P2 enumeration. A folder is listed with `FileIdBothDirectoryInfo` on its
//! pinned handle, and each child is opened relative to that handle with an
//! identity check, instead of a by-path open that walks every ancestor.
use super::{
    capture_source, guarded_io,
    phase_probe::timed,
    volume_profile::{VolumeKind, VolumeProfile},
};
use crate::domain::{EntryKind, Fault, FaultCode, operations::*};
use std::{
    ffi::OsString,
    fs::{self, DirEntry, File, ReadDir},
    mem::offset_of,
    os::windows::{ffi::OsStringExt, fs::MetadataExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_ID_BOTH_DIR_INFO, FILE_INFO_BY_HANDLE_CLASS, FILE_SHARE_READ,
        FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo, GetFileInformationByHandleEx,
    },
};

/// Bytes of directory records one listing query returns at most.
pub(super) const LISTING_BATCH_BYTES: usize = 64 * 1024;

/// One child as its parent's listing reports it.
#[derive(Debug)]
pub(super) struct ListedChild {
    pub name: String,
    /// The file ID the provider listed; 0 when it reports none or the folder
    /// was listed by path. A 0 child is opened by path.
    pub file_id: u64,
    pub attributes: u32,
    /// `EndOfFile` of the unnamed stream.
    pub size: u64,
}

/// The same with a name that need not be valid UTF-16.
#[derive(Debug)]
pub(super) struct RawChild {
    pub name: OsString,
    pub file_id: u64,
    pub attributes: u32,
    /// Whether it stands for something else: a symbolic link, a junction or a
    /// mounted volume, as `FileType::is_symlink` of the standard library says.
    pub is_link: bool,
    pub size: u64,
}

impl RawChild {
    pub fn is_folder(&self) -> bool {
        self.attributes & FILE_ATTRIBUTE_DIRECTORY != 0
    }

    fn named(self) -> Result<ListedChild, Fault> {
        Ok(ListedChild {
            name: self.name.into_string().map_err(|_| invalid_name())?,
            file_id: self.file_id,
            attributes: self.attributes,
            size: self.size,
        })
    }
}

/// Win32 errors of the first query that mean the provider cannot list by
/// handle: ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_INVALID_PARAMETER.
pub(super) fn by_path_fallback(win32_error: u32) -> bool {
    matches!(win32_error, 1 | 50 | 87)
}

/// A folder's children, read lazily in 64 KiB batches from its pinned handle.
/// After an error, or once exhausted, it yields nothing more.
pub(super) struct Listing {
    path: String,
    state: State,
}

enum State {
    /// Nothing queried yet; the first query restarts the scan.
    Start,
    /// The current batch: `next` is the offset of its next record, `None` once
    /// it is consumed. The u64 buffer is 8-byte aligned, and stays on the heap
    /// so a folder frame stays small.
    Batch {
        buffer: Box<[u64]>,
        next: Option<usize>,
    },
    /// The provider cannot list by handle: children come from `read_dir`.
    ByPath(Box<ReadDir>),
    Done,
}

impl Listing {
    /// Queries nothing: `start`, or the first `next`, lists the folder.
    pub fn new(path: &str) -> Listing {
        Listing {
            path: path.to_owned(),
            state: State::Start,
        }
    }

    /// Runs the first query of `folder`, the pinned handle of the folder at
    /// `path`, including the by-path fallback decision, so a folder that cannot
    /// be listed fails here. Does nothing once started.
    pub fn start(&mut self, folder: &File) -> Result<(), Fault> {
        if !matches!(self.state, State::Start) {
            return Ok(());
        }
        // Until the query succeeds the listing is over: an error ends it.
        self.state = State::Done;
        let mut buffer = vec![0u64; LISTING_BATCH_BYTES / 8].into_boxed_slice();
        if let Err(error) = query(folder, FileIdBothDirectoryRestartInfo, &mut buffer) {
            return match error.raw_os_error().map(|code| code as u32) {
                Some(ERROR_NO_MORE_FILES | ERROR_FILE_NOT_FOUND) => Ok(()),
                Some(code) if by_path_fallback(code) => {
                    self.state = State::ByPath(Box::new(fs::read_dir(&self.path)?));
                    Ok(())
                }
                _ => Err(error.into()),
            };
        }
        self.state = State::Batch {
            buffer,
            next: Some(0),
        };
        Ok(())
    }

    /// The next child of `folder`, starting the listing if `start` was not
    /// called. `.` and `..` are skipped. A name must be valid UTF-16; the
    /// leaf-name rules are checked when the child is opened.
    pub fn next(&mut self, folder: &File) -> Option<Result<ListedChild, Fault>> {
        let child = self.next_raw(folder)?.and_then(RawChild::named);
        if child.is_err() {
            self.state = State::Done;
        }
        Some(child)
    }

    /// `next` for a caller that can do with any name.
    pub fn next_raw(&mut self, folder: &File) -> Option<Result<RawChild, Fault>> {
        if let Err(error) = self.start(folder) {
            return Some(Err(error));
        }
        let item = self.advance(folder);
        if !matches!(item, Some(Ok(_))) {
            self.state = State::Done;
        }
        item
    }

    fn advance(&mut self, folder: &File) -> Option<Result<RawChild, Fault>> {
        loop {
            match &mut self.state {
                // `start` has already run, so `Start` cannot occur here.
                State::Start | State::Done => return None,
                State::ByPath(entries) => return Some(by_path(entries.next()?)),
                State::Batch { buffer, next } => match *next {
                    None => {
                        if let Err(error) = query(folder, FileIdBothDirectoryInfo, buffer) {
                            return match error.raw_os_error().map(|code| code as u32) {
                                Some(ERROR_NO_MORE_FILES) => None,
                                _ => Some(Err(error.into())),
                            };
                        }
                        *next = Some(0);
                    }
                    Some(at) => {
                        let record = match parse(bytes(buffer), at) {
                            Ok(record) => record,
                            Err(error) => return Some(Err(error)),
                        };
                        // An offset past the batch fails as malformed on the next call.
                        *next = (record.next != 0).then(|| at.saturating_add(record.next as usize));
                        if let Some(child) = record.child {
                            return Some(Ok(child));
                        }
                    }
                },
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only: the Win32 error this thread's next first query fails with.
    /// A pinned NTFS folder cannot be made to fail that query naturally.
    pub(super) static FAIL_FIRST_QUERY: std::cell::Cell<Option<u32>> =
        const { std::cell::Cell::new(None) };
}

/// One `GetFileInformationByHandleEx` directory query into `buffer`.
fn query(
    folder: &File,
    class: FILE_INFO_BY_HANDLE_CLASS,
    buffer: &mut [u64],
) -> std::io::Result<()> {
    #[cfg(test)]
    if class == FileIdBothDirectoryRestartInfo
        && let Some(code) = FAIL_FIRST_QUERY.take()
    {
        return Err(std::io::Error::from_raw_os_error(code as i32));
    }
    // SAFETY: `folder` is a borrowed live handle. `buffer` is an exclusively
    // borrowed, initialized u64 allocation, so it meets the 8-byte alignment
    // FILE_ID_BOTH_DIR_INFO needs, and the length passed is its exact byte
    // length (64 KiB, which fits u32). The call is synchronous and retains
    // nothing.
    if unsafe {
        GetFileInformationByHandleEx(
            folder.as_raw_handle(),
            class,
            buffer.as_mut_ptr().cast(),
            size_of_val(buffer) as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn bytes(buffer: &[u64]) -> &[u8] {
    // SAFETY: the u64 slice is live and initialized; viewing the same memory as
    // `size_of_val(buffer)` bytes is in bounds, and u8 has no alignment needs.
    // Records are then read only through bounds-checked `get`, so a
    // `NextEntryOffset` or `FileNameLength` past the batch fails as malformed.
    unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast(), size_of_val(buffer)) }
}

/// One `FILE_ID_BOTH_DIR_INFO` record: its `NextEntryOffset`, and the child it
/// names (`None` for `.` and `..`).
struct Record {
    next: u32,
    child: Option<RawChild>,
}

/// Reads the record at `at`. Every field read is bounds-checked against the
/// batch, so a malformed `NextEntryOffset` or name length fails closed.
fn parse(batch: &[u8], at: usize) -> Result<Record, Fault> {
    let entry = batch.get(at..).ok_or_else(malformed)?;
    let next = u32::from_ne_bytes(field(
        entry,
        offset_of!(FILE_ID_BOTH_DIR_INFO, NextEntryOffset),
    )?);
    let length = u32::from_ne_bytes(field(
        entry,
        offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength),
    )?) as usize;
    let start = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
    let name = entry
        .get(start..start.checked_add(length).ok_or_else(malformed)?)
        .ok_or_else(malformed)?;
    let (units, odd) = name.as_chunks::<2>();
    if !odd.is_empty() {
        return Err(malformed());
    }
    let name: Vec<u16> = units.iter().map(|&unit| u16::from_ne_bytes(unit)).collect();
    if name == [46] || name == [46, 46] {
        return Ok(Record { next, child: None });
    }
    let attributes = u32::from_ne_bytes(field(
        entry,
        offset_of!(FILE_ID_BOTH_DIR_INFO, FileAttributes),
    )?);
    let size = i64::from_ne_bytes(field(entry, offset_of!(FILE_ID_BOTH_DIR_INFO, EndOfFile))?);
    let file_id = u64::from_ne_bytes(field(entry, offset_of!(FILE_ID_BOTH_DIR_INFO, FileId))?);
    // The tag of a reparse point stands where the size of the extended
    // attributes of others does.
    let tag = u32::from_ne_bytes(field(entry, offset_of!(FILE_ID_BOTH_DIR_INFO, EaSize))?);
    let is_link = attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 && tag & NAME_SURROGATE != 0;
    Ok(Record {
        next,
        child: Some(RawChild {
            name: OsString::from_wide(&name),
            file_id,
            attributes,
            is_link,
            size: size.max(0) as u64,
        }),
    })
}

/// The bit in the tag of a reparse point that stands for another name.
const NAME_SURROGATE: u32 = 0x2000_0000;

fn field<const N: usize>(entry: &[u8], at: usize) -> Result<[u8; N], Fault> {
    entry
        .get(at..at + N)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(malformed)
}

fn malformed() -> Fault {
    Fault::new(FaultCode::IoError)
}

/// A listed name that is not valid UTF-16.
fn invalid_name() -> Fault {
    Fault::new(FaultCode::InvalidPath)
}

/// A `read_dir` child, opened by path later (`file_id` 0).
fn by_path(entry: std::io::Result<DirEntry>) -> Result<RawChild, Fault> {
    let entry = entry?;
    let metadata = entry.metadata()?;
    Ok(RawChild {
        name: entry.file_name(),
        file_id: 0,
        attributes: metadata.file_attributes(),
        is_link: metadata.is_symlink(),
        size: metadata.file_size(),
    })
}

/// Whether `open_child` holds a child to the file ID its listing gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ListedIds {
    /// The opened child must have the listed ID.
    Enforced,
    /// The listed ID is not compared with the opened child's.
    Unverified,
}
impl ListedIds {
    /// `Enforced` for a source on local NTFS or WSL only; see `open_child`.
    pub fn for_source(source: Option<VolumeProfile>) -> Self {
        match source.map(|profile| profile.kind) {
            Some(VolumeKind::LocalNtfs | VolumeKind::Wsl) => Self::Enforced,
            Some(VolumeKind::Other) | None => Self::Unverified,
        }
    }
}

/// Opens a listed child of `parent` (the pinned handle of `parent_source`).
/// A child with a file ID is opened relative to `parent` and must be on the
/// parent's volume, have the listed directory bit and a nonzero file index.
/// A child without one takes today's by-path open.
///
/// With `ListedIds::Enforced` the opened child must also have the listed ID,
/// which catches a child swapped between the listing and the open. Only local
/// NTFS and WSL sources get it, because there the provider is expected to
/// return the listed FileId as the opened nFileIndex; a mismatch fails closed
/// with `StaleRequest` (the release gate measures this on WSL). On ReFS and
/// Dev Drive (128-bit IDs), SMB, FAT/exFAT and undetected volumes the
/// equality is unverified, and a provider that disagreed would fail every
/// child, making the whole source uncopyable where 1.5.3 copied it. Those
/// sources get `Unverified`, which skips the equality and keeps the volume,
/// directory-bit and nonzero-index checks: at least the by-path guarantees
/// 1.5.3 had.
pub(super) fn open_child(
    parent: &File,
    parent_source: &OperationSource,
    child: &ListedChild,
    ids: ListedIds,
) -> Result<(OperationSource, File), Fault> {
    // A name with a separator or `..` must never resolve below or above `parent`.
    validate_leaf_name(&child.name)?;
    let path = Path::new(&parent_source.path).join(&child.name);
    let path = path
        .to_str()
        .ok_or_else(|| Fault::new(FaultCode::InvalidPath))?
        .to_owned();
    if child.file_id == 0 {
        let source = timed!(CaptureChild, capture_source(&path))?;
        let file = timed!(OpenSource, guarded_io::open(&source, false))?;
        return Ok((source, file));
    }
    let name: Vec<u16> = child.name.encode_utf16().collect();
    // `info` rejects reparse points and encrypted entries.
    let (file, info) = timed!(
        OpenSource,
        guarded_io::open_named(parent, &name, FILE_GENERIC_READ, FILE_SHARE_READ)
            .and_then(|file| guarded_io::info(&file).map(|info| (file, info)))
    )?;
    let file_index = opened_identity(&info, parent_source, child, ids)?;
    let kind = if child.attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        EntryKind::Folder
    } else {
        EntryKind::File
    };
    Ok((
        OperationSource {
            path,
            kind,
            volume: info.dwVolumeSerialNumber,
            file_index,
        },
        file,
    ))
}

/// `open_child`'s checks of a child opened by ID, from the opened handle's
/// `info`. Returns the child's file index.
pub(super) fn opened_identity(
    info: &BY_HANDLE_FILE_INFORMATION,
    parent_source: &OperationSource,
    child: &ListedChild,
    ids: ListedIds,
) -> Result<u64, Fault> {
    let file_index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    if file_index == 0 {
        return Err(Fault::new(FaultCode::UnsupportedProvider));
    }
    let folder = child.attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
    if info.dwVolumeSerialNumber != parent_source.volume
        || (ids == ListedIds::Enforced && file_index != child.file_id)
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != folder
    {
        return Err(Fault::new(FaultCode::StaleRequest));
    }
    Ok(file_index)
}

#[cfg(test)]
mod tests {
    //! `parse` on hand-built records: a name length or a next-entry offset that
    //! does not fit the batch fails as malformed instead of reading past it.
    use super::*;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE;

    /// One record naming `name`, whose `FileNameLength` says `length` bytes
    /// and whose `NextEntryOffset` is `next`. The batch ends after the name.
    fn record(next: u32, name: &str, length: u32) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let start = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
        let mut batch = vec![0; start + 2 * units.len()];
        let mut put = |at: usize, value: &[u8]| batch[at..at + value.len()].copy_from_slice(value);
        put(
            offset_of!(FILE_ID_BOTH_DIR_INFO, NextEntryOffset),
            &next.to_ne_bytes(),
        );
        put(
            offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength),
            &length.to_ne_bytes(),
        );
        put(
            offset_of!(FILE_ID_BOTH_DIR_INFO, FileAttributes),
            &FILE_ATTRIBUTE_ARCHIVE.to_ne_bytes(),
        );
        put(
            offset_of!(FILE_ID_BOTH_DIR_INFO, EndOfFile),
            &5i64.to_ne_bytes(),
        );
        put(
            offset_of!(FILE_ID_BOTH_DIR_INFO, FileId),
            &42u64.to_ne_bytes(),
        );
        for (n, unit) in units.iter().enumerate() {
            put(start + 2 * n, &unit.to_ne_bytes());
        }
        batch
    }

    /// The listed child of the record at `at`.
    fn child_at(batch: &[u8], at: usize) -> ListedChild {
        match parse(batch, at) {
            Ok(Record {
                child: Some(child), ..
            }) => child.named().unwrap(),
            Ok(_) => panic!("no child at {at}"),
            Err(error) => panic!("{error:?} at {at}"),
        }
    }

    fn assert_malformed(batch: &[u8], at: usize) {
        match parse(batch, at) {
            Err(error) => assert_eq!(error.code, FaultCode::IoError),
            Ok(_) => panic!("parsed a malformed record at {at}"),
        }
    }

    #[test]
    fn a_well_formed_record_parses() {
        let batch = record(0, "a.txt", 10);
        assert_eq!(parse(&batch, 0).ok().map(|record| record.next), Some(0));
        let child = child_at(&batch, 0);
        assert_eq!(
            (
                child.name.as_str(),
                child.file_id,
                child.attributes,
                child.size
            ),
            ("a.txt", 42, FILE_ATTRIBUTE_ARCHIVE, 5)
        );
    }

    #[test]
    fn an_odd_file_name_length_is_malformed() {
        assert_malformed(&record(0, "a.txt", 9), 0);
        assert_malformed(&record(0, "a.txt", 1), 0);
    }

    #[test]
    fn a_file_name_length_past_the_batch_is_malformed() {
        assert_malformed(&record(0, "a.txt", 12), 0);
        assert_malformed(&record(0, "a.txt", u32::MAX - 1), 0);
    }

    #[test]
    fn a_next_entry_offset_past_the_batch_is_malformed() {
        let first = record(4096, "a.txt", 10);
        assert_eq!(parse(&first, 0).ok().map(|record| record.next), Some(4096));
        // Where the listing would read next: past the end, at the end, and
        // so near the end that the record's fixed fields are cut off.
        assert_malformed(&first, 4096);
        assert_malformed(&first, first.len());
        assert_malformed(&first, first.len() - 4);
        // An offset inside the batch reaches the next record.
        let mut chained = record(0, "a.txt", 10);
        let second = chained.len();
        chained[offset_of!(FILE_ID_BOTH_DIR_INFO, NextEntryOffset)..][..4]
            .copy_from_slice(&(second as u32).to_ne_bytes());
        chained.extend(record(0, "b.txt", 10));
        assert_eq!(child_at(&chained, 0).name, "a.txt");
        assert_eq!(child_at(&chained, second).name, "b.txt");
    }
}
