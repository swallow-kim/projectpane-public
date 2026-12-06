//! P2 enumeration. A folder is listed with `FileIdBothDirectoryInfo` on its
//! pinned handle, and each child is opened relative to that handle with an
//! identity check, instead of a by-path open that walks every ancestor.
use super::{capture_source, guarded_io, phase_probe::timed};
use crate::domain::{EntryKind, Fault, FaultCode, operations::*};
use std::{
    fs::{self, DirEntry, File, ReadDir},
    mem::offset_of,
    os::windows::{fs::MetadataExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_GENERIC_READ, FILE_ID_BOTH_DIR_INFO,
        FILE_INFO_BY_HANDLE_CLASS, FILE_SHARE_READ, FileIdBothDirectoryInfo,
        FileIdBothDirectoryRestartInfo, GetFileInformationByHandleEx,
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
    #[allow(dead_code)] // read from Task 9 (size scan)
    pub size: u64,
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
    /// Queries nothing: the first `next` lists the folder.
    pub fn new(path: &str) -> Listing {
        Listing {
            path: path.to_owned(),
            state: State::Start,
        }
    }

    /// The next child of `folder`, the pinned handle of the folder at `path`.
    /// `.` and `..` are skipped.
    pub fn next(&mut self, folder: &File) -> Option<Result<ListedChild, Fault>> {
        let item = self.advance(folder);
        if !matches!(item, Some(Ok(_))) {
            self.state = State::Done;
        }
        item
    }

    fn advance(&mut self, folder: &File) -> Option<Result<ListedChild, Fault>> {
        loop {
            match &mut self.state {
                State::Done => return None,
                State::ByPath(entries) => return Some(by_path(entries.next()?)),
                State::Start => {
                    let mut buffer = vec![0u64; LISTING_BATCH_BYTES / 8].into_boxed_slice();
                    if let Err(error) = query(folder, FileIdBothDirectoryRestartInfo, &mut buffer) {
                        return match error.raw_os_error().map(|code| code as u32) {
                            Some(ERROR_NO_MORE_FILES | ERROR_FILE_NOT_FOUND) => None,
                            Some(code) if by_path_fallback(code) => {
                                match fs::read_dir(&self.path) {
                                    Ok(entries) => {
                                        self.state = State::ByPath(Box::new(entries));
                                        continue;
                                    }
                                    Err(error) => Some(Err(error.into())),
                                }
                            }
                            _ => Some(Err(error.into())),
                        };
                    }
                    self.state = State::Batch {
                        buffer,
                        next: Some(0),
                    };
                }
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
                            return Some(child);
                        }
                    }
                },
            }
        }
    }
}

/// One `GetFileInformationByHandleEx` directory query into `buffer`.
fn query(
    folder: &File,
    class: FILE_INFO_BY_HANDLE_CLASS,
    buffer: &mut [u64],
) -> std::io::Result<()> {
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
    child: Option<Result<ListedChild, Fault>>,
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
    let child = leaf(String::from_utf16(&name).ok()).map(|name| ListedChild {
        name,
        file_id,
        attributes,
        size: size.max(0) as u64,
    });
    Ok(Record {
        next,
        child: Some(child),
    })
}

fn field<const N: usize>(entry: &[u8], at: usize) -> Result<[u8; N], Fault> {
    entry
        .get(at..at + N)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(malformed)
}

fn malformed() -> Fault {
    Fault::new(FaultCode::IoError)
}

/// A listed name must decode and be a valid leaf.
fn leaf(name: Option<String>) -> Result<String, Fault> {
    let name = name.ok_or_else(|| Fault::new(FaultCode::InvalidPath))?;
    validate_leaf_name(&name)?;
    Ok(name)
}

/// A `read_dir` child, opened by path later (`file_id` 0).
fn by_path(entry: std::io::Result<DirEntry>) -> Result<ListedChild, Fault> {
    let entry = entry?;
    let name = leaf(entry.file_name().into_string().ok())?;
    let metadata = entry.metadata()?;
    Ok(ListedChild {
        name,
        file_id: 0,
        attributes: metadata.file_attributes(),
        size: metadata.file_size(),
    })
}

/// Opens a listed child of `parent` (the pinned handle of `parent_source`).
/// A child with a file ID is opened relative to `parent` and must have that
/// ID, the parent's volume and the listed directory bit. A child without one
/// takes today's by-path open.
pub(super) fn open_child(
    parent: &File,
    parent_source: &OperationSource,
    child: &ListedChild,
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
    let file_index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    if file_index == 0 {
        return Err(Fault::new(FaultCode::UnsupportedProvider));
    }
    let folder = child.attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
    if info.dwVolumeSerialNumber != parent_source.volume
        || file_index != child.file_id
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != folder
    {
        return Err(Fault::new(FaultCode::StaleRequest));
    }
    let kind = if folder {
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
