//! D2: one file's bytes copied with `CopyFile2`, only where the volume pair is
//! proven safe (`volume_profile::use_copyfile2`) and the file has at least
//! `COPYFILE2_MIN_BYTES`. It never copies over an
//! existing target (`COPY_FILE_FAIL_IF_EXISTS` is the only flag) and only from
//! the captured source: the handle `CopyFile2` opened is checked against the
//! captured identity at `STREAM_STARTED` of stream 1. A copy whose source was
//! never checked is not kept. A checked copy hands back its own duplicate of
//! the target handle CopyFile2 wrote through. The identity post-check and
//! `apply_basic` use that duplicate; the target's stream inventory is still
//! listed by path (`FindFirstStreamW`), which reads no data but is not tied to
//! the handle.
//!
//! Follows `fast_copy_bench::{copy_file2, progress, remove_target}` and the
//! private reference engine's `direct/copy_file.rs`.
use super::stream_copy::{E_ABORT, long_path};
use crate::domain::{
    Fault, FaultCode,
    operations::{ItemStatus, OperationSource},
};
use std::{
    ffi::{OsString, c_void},
    fs::{File, OpenOptions},
    mem::size_of,
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::{
    Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, COPY_FILE_FAIL_IF_EXISTS, COPYFILE2_CALLBACK_CHUNK_FINISHED,
        COPYFILE2_CALLBACK_STREAM_STARTED, COPYFILE2_EXTENDED_PARAMETERS, COPYFILE2_MESSAGE,
        COPYFILE2_MESSAGE_ACTION, COPYFILE2_PROGRESS_CANCEL, COPYFILE2_PROGRESS_CONTINUE,
        CopyFile2, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
        FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO,
        FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_INFO_BY_HANDLE_CLASS,
        FILE_READ_ATTRIBUTES, FILE_WRITE_ATTRIBUTES, FileBasicInfo, FileDispositionInfo,
        GetFileInformationByHandle, SetFileInformationByHandle,
    },
    System::Threading::GetCurrentProcess,
};

/// Smaller files take the byte loop: below this, CopyFile2's fixed per-file
/// cost plus its checks exceeds the byte loop's (600 x 4 KiB: 646 vs 575 ms).
pub(super) const COPYFILE2_MIN_BYTES: u64 = 64 * 1024;
/// `E_CHANGED_STATE`: the copied source is not known to be the captured one.
pub(super) const E_CHANGED_STATE: i32 = 0x8000_000C_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_FILE_EXISTS)`.
pub(super) const HRESULT_FILE_EXISTS: i32 = 0x8007_0050_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS)`.
pub(super) const HRESULT_ALREADY_EXISTS: i32 = 0x8007_00B7_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_REQUEST_ABORTED)`: the progress routine cancelled.
pub(super) const HRESULT_REQUEST_ABORTED: i32 = 0x8007_04D3_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_SHARING_VIOLATION)`.
pub(super) const HRESULT_SHARING_VIOLATION: i32 = 0x8007_0020_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_ACCESS_DENIED)`.
const HRESULT_ACCESS_DENIED: i32 = 0x8007_0005_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)`.
const HRESULT_FILE_NOT_FOUND: i32 = 0x8007_0002_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_PATH_NOT_FOUND)`.
const HRESULT_PATH_NOT_FOUND: i32 = 0x8007_0003_u32 as i32;

/// How one `CopyFile2` call ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Copy2 {
    pub hresult: i32,
    /// The progress routine found the opened source to be the captured one.
    pub checked: bool,
    /// The progress routine found another source and cancelled.
    pub changed: bool,
    /// The progress routine cancelled because the job was cancelled.
    pub cancelled: bool,
}

/// The progress routine's state for one `CopyFile2` call.
struct Watch<'a> {
    expected: (u32, u64),
    cancel: &'a AtomicBool,
    /// Hears of each increase of stream 1's transferred bytes.
    copied: &'a dyn Fn(u64),
    /// Stream 1's transferred bytes reported to `copied` so far.
    reported: u64,
    checked: bool,
    changed: bool,
    cancelled: bool,
    /// A duplicate of CopyFile2's target handle, taken once the source is
    /// checked.
    target: Option<File>,
}

impl Watch<'_> {
    fn stream_started(&mut self, source: HANDLE) -> COPYFILE2_MESSAGE_ACTION {
        if self.cancel.load(Ordering::Acquire) {
            self.cancelled = true;
            return COPYFILE2_PROGRESS_CANCEL;
        }
        // A source whose identity cannot be read is not taken for the
        // captured one.
        if identity(source) != Some(self.expected) {
            self.changed = true;
            return COPYFILE2_PROGRESS_CANCEL;
        }
        self.checked = true;
        COPYFILE2_PROGRESS_CONTINUE
    }

    /// Reports how far stream 1's transferred bytes grew since the last chunk,
    /// before the cancel flag is polled, so a cancel the report sets takes
    /// effect at this chunk.
    fn chunk_finished(&mut self, stream: u32, transferred: u64) -> COPYFILE2_MESSAGE_ACTION {
        if stream == 1 && transferred > self.reported {
            (self.copied)(transferred - self.reported);
            self.reported = transferred;
        }
        if self.cancel.load(Ordering::Acquire) {
            self.cancelled = true;
            return COPYFILE2_PROGRESS_CANCEL;
        }
        COPYFILE2_PROGRESS_CONTINUE
    }

    fn on(&mut self, message: &COPYFILE2_MESSAGE) -> COPYFILE2_MESSAGE_ACTION {
        match message.Type {
            COPYFILE2_CALLBACK_STREAM_STARTED => {
                // SAFETY: FFI category 8: `Type` says `StreamStarted` is the
                // union member CopyFile2 wrote; the read is a copy.
                let started = unsafe { message.Info.StreamStarted };
                if started.dwStreamNumber == 1 {
                    let action = self.stream_started(started.hSourceFile);
                    if self.checked {
                        self.target = duplicate(started.hDestinationFile);
                    }
                    action
                } else {
                    COPYFILE2_PROGRESS_CONTINUE
                }
            }
            COPYFILE2_CALLBACK_CHUNK_FINISHED => {
                // SAFETY: FFI category 8: `Type` says `ChunkFinished` is the
                // union member CopyFile2 wrote; the read is a copy.
                let chunk = unsafe { message.Info.ChunkFinished };
                self.chunk_finished(chunk.dwStreamNumber, chunk.uliStreamBytesTransferred)
            }
            _ => COPYFILE2_PROGRESS_CONTINUE,
        }
    }
}

/// Copies the captured `source` to `target_path`, which must not exist, with
/// its named streams, attributes and times (CopyFile2 stamps the creation
/// time; the caller re-applies it). `cancel` is polled when stream 1 starts
/// and after each chunk. After each chunk of stream 1 (the unnamed stream),
/// `copied` hears of how many more bytes were transferred; named streams are
/// not reported. A cancelled or failed call normally leaves no target
/// (CopyFile2 deletes its partial one); a finished call whose source was never
/// checked leaves one, which the caller removes with `remove_target`.
///
/// A checked success also returns a handle to the very file CopyFile2 wrote,
/// with CopyFile2's own access and sharing, for the post-checks (`None` if it
/// could not be duplicated). Every other result returns no handle: the
/// duplicate is closed before this returns, so it never holds open a partial
/// target that CopyFile2 deletes on close, and nothing is held while the
/// caller probes for or removes a target.
pub(super) fn copy_file2(
    source: &OperationSource,
    target_path: &str,
    cancel: &AtomicBool,
    copied: &dyn Fn(u64),
) -> (Copy2, Option<File>) {
    let (source_path, target) = (long_path(&source.path), long_path(target_path));
    let mut watch = Watch {
        expected: (source.volume, source.file_index),
        cancel,
        copied,
        reported: 0,
        checked: false,
        changed: false,
        cancelled: false,
        target: None,
    };
    let parameters = COPYFILE2_EXTENDED_PARAMETERS {
        dwSize: size_of::<COPYFILE2_EXTENDED_PARAMETERS>() as u32,
        dwCopyFlags: COPY_FILE_FAIL_IF_EXISTS,
        pfCancel: ptr::null_mut(),
        pProgressRoutine: Some(progress),
        pvCallbackContext: (&raw mut watch).cast(),
    };
    // SAFETY: FFI category 8: both paths are NUL-terminated UTF-16 buffers
    // that live through the call, and the parameters are initialized with
    // their own size. CopyFile2 is synchronous and calls `progress` on this
    // thread only while it runs, so the context pointer is used only during
    // the call; `watch` outlives it and is not touched here until CopyFile2
    // returns.
    let hresult = unsafe { CopyFile2(source_path.as_ptr(), target.as_ptr(), &parameters) };
    let copied = match watch.target.take() {
        Some(file) if hresult >= 0 && watch.checked => Some(file),
        // Dropping the duplicate closes it.
        _ => None,
    };
    let result = Copy2 {
        hresult,
        checked: watch.checked,
        changed: watch.changed,
        cancelled: watch.cancelled,
    };
    (result, copied)
}

/// The `CopyFile2` progress routine: checks the opened source's identity when
/// stream 1 starts, reports stream 1's copied bytes and polls the cancel flag.
/// A panic, including one in `copied`, never unwinds into CopyFile2: it
/// cancels the copy instead.
unsafe extern "system" fn progress(
    message: *const COPYFILE2_MESSAGE,
    context: *const c_void,
) -> COPYFILE2_MESSAGE_ACTION {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: FFI category 8: by the CopyFile2 callback contract,
        // `message` is valid for the duration of this call, and `context` is
        // the `pvCallbackContext` that `copy_file2` passed: a pointer to its
        // live `Watch`, which outlives the synchronous CopyFile2 call and
        // which nothing else reads or writes while CopyFile2 runs. CopyFile2
        // calls this routine on the calling thread, never concurrently.
        let (message, watch) = unsafe { (&*message, &mut *context.cast_mut().cast::<Watch>()) };
        watch.on(message)
    }))
    .unwrap_or(COPYFILE2_PROGRESS_CANCEL)
}

/// A handle of this process's own, with the same access, to the target file
/// CopyFile2 has open, or `None` if it cannot be duplicated.
fn duplicate(target: HANDLE) -> Option<File> {
    let mut copy: HANDLE = ptr::null_mut();
    // SAFETY: FFI category 8: GetCurrentProcess returns a pseudo handle that
    // is never closed. CopyFile2 owns `target` and keeps it open while the
    // progress routine runs; it is only borrowed for this synchronous call
    // and never closed here. `copy` is an initialized, exclusively borrowed
    // output.
    let duplicated = unsafe {
        let process = GetCurrentProcess();
        DuplicateHandle(
            process,
            target,
            process,
            &mut copy,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if duplicated == 0 {
        return None;
    }
    // SAFETY: on success `copy` is a new handle of this process that nothing
    // else owns or closes; the File takes sole ownership and closes it once.
    Some(unsafe { File::from_raw_handle(copy) })
}

/// `(volume, file index)` of the source handle CopyFile2 opened.
fn identity(source: HANDLE) -> Option<(u32, u64)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: FFI category 8: CopyFile2 owns `source` and keeps it open while
    // the progress routine runs; it is only borrowed for this synchronous
    // query and never closed here. The output structure is initialized and
    // exclusively borrowed; nothing is retained.
    if unsafe { GetFileInformationByHandle(source, &mut info) } == 0 {
        return None;
    }
    Some((
        info.dwVolumeSerialNumber,
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

/// The item status and HRESULT of a `CopyFile2` result.
///
/// - A checked success is `(Changed, 0)`; the post-checks may still turn it
///   into `(Unknown, E_FAIL)`.
/// - An unchecked success fails closed with `E_CHANGED_STATE`: `Failed` once
///   `remove_target` removed this call's target (`removed_unchecked`),
///   `Unknown` otherwise.
/// - FILE_EXISTS and ALREADY_EXISTS name someone else's item: `Failed`.
///   Under skip-existing `apply_entry` records them `Skipped` instead.
/// - Anything else is `Unknown` when a target is present and `Failed` when
///   none is, with `E_CHANGED_STATE` for a changed source and `E_ABORT` for a
///   cancel. Ask `falls_back_to_byte_loop` first: its row is not an outcome.
pub(super) fn copy2_outcome(
    result: &Copy2,
    removed_unchecked: bool,
    target_present: bool,
) -> (ItemStatus, i32) {
    let left = |hresult| {
        if target_present {
            (ItemStatus::Unknown, hresult)
        } else {
            (ItemStatus::Failed, hresult)
        }
    };
    match result.hresult {
        0.. if result.checked => (ItemStatus::Changed, 0),
        0.. if removed_unchecked => (ItemStatus::Failed, E_CHANGED_STATE),
        0.. => (ItemStatus::Unknown, E_CHANGED_STATE),
        HRESULT_FILE_EXISTS | HRESULT_ALREADY_EXISTS => (ItemStatus::Failed, result.hresult),
        HRESULT_REQUEST_ABORTED if result.changed => left(E_CHANGED_STATE),
        HRESULT_REQUEST_ABORTED if result.cancelled => left(E_ABORT),
        hresult => left(hresult),
    }
}

/// Whether the file is copied with the byte loop instead (Ruling N9): a
/// sharing violation before stream 1 started, and no target present.
pub(super) fn falls_back_to_byte_loop(result: &Copy2, target_present: bool) -> bool {
    result.hresult == HRESULT_SHARING_VIOLATION
        && !result.checked
        && !result.changed
        && !result.cancelled
        && !target_present
}

/// The fault that stops the copy after a failed or unknown `CopyFile2` result.
pub(super) fn fault_of(hresult: i32) -> Fault {
    Fault::new(match hresult {
        HRESULT_FILE_EXISTS | HRESULT_ALREADY_EXISTS => FaultCode::DestinationExists,
        E_CHANGED_STATE => FaultCode::StaleRequest,
        E_ABORT | HRESULT_REQUEST_ABORTED => FaultCode::Cancelled,
        HRESULT_ACCESS_DENIED => FaultCode::AccessDenied,
        HRESULT_FILE_NOT_FOUND | HRESULT_PATH_NOT_FOUND => FaultCode::NotFound,
        _ => FaultCode::IoError,
    })
}

/// Deletes the file at `target` (NUL-terminated UTF-16) that `CopyFile2`
/// created for a copy that is not kept. Call it only for a target this call
/// created under `COPY_FILE_FAIL_IF_EXISTS`, so it was no one else's. Only a
/// plain file is deleted: the name itself is opened, never a reparse target,
/// and a folder is not opened at all. A read-only attribute, which CopyFile2
/// copies from the source, is cleared first. Returns whether the file was
/// deleted; one that was not stays under the item's reported destination.
pub(super) fn remove_target(target: &[u16]) -> bool {
    let path = OsString::from_wide(target.strip_suffix(&[0]).unwrap_or(target));
    // Without FILE_FLAG_BACKUP_SEMANTICS a folder cannot be opened.
    let Ok(file) = OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    else {
        return false;
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: FFI category 8: the handle is borrowed from a live File and the
    // output structure is initialized and exclusively borrowed; the call is
    // synchronous and nothing is retained.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return false;
    }
    let attributes = info.dwFileAttributes;
    if attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return false;
    }
    if attributes & FILE_ATTRIBUTE_READONLY != 0 {
        // Zero would leave the attributes as they are.
        let cleared = match attributes & !FILE_ATTRIBUTE_READONLY {
            0 => FILE_ATTRIBUTE_NORMAL,
            rest => rest,
        };
        let basic = FILE_BASIC_INFO {
            FileAttributes: cleared,
            ..Default::default()
        };
        if !set_information(&file, FileBasicInfo, &basic) {
            return false;
        }
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // The file is deleted when this, the last handle, closes.
    set_information(&file, FileDispositionInfo, &disposition)
}

/// `SetFileInformationByHandle` of `class` with `value`.
fn set_information<T>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS, value: &T) -> bool {
    // SAFETY: FFI category 8: the handle is borrowed from a live File; the
    // caller passes the structure `class` names, initialized and with its
    // exact size; the call is synchronous and nothing is retained.
    unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            class,
            ptr::from_ref(value).cast(),
            size_of::<T>() as u32,
        ) != 0
    }
}
