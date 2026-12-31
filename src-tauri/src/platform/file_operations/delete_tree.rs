//! D1: deletes capture roots, permanently or into the Recycle Bin, with no
//! count limit. Records go through the copy engine's `CopySink`. Roots are
//! taken in capture order in windows of `ROOT_BATCH`, and for each window:
//!
//! 1. nothing is written once the cancel flag is on;
//! 2. one `intents` call covers the window, each root as both source and
//!    destination, and nothing is deleted before it returns;
//! 3. the window's roots are deleted (Permanent: one by one; Recycle: see
//!    `recycle_window`);
//! 4. each root's outcome, then its `root_done`, follow in capture order, for
//!    a failed or cancelled root too;
//! 5. after a cancel, the roots not reached are `Skipped, HR_CANCELLED`, no
//!    `root_done` follows a root the cancel ended, and the call returns
//!    `Cancelled`.
//!
//! Permanent delete opens a root by its path and walks a folder bottom up
//! with one handle per level. A child is opened relative to its folder's
//! handle without following a reparse point, and entered only when that
//! handle reads as a plain folder, so a link or junction is deleted itself and
//! what it points at is never reached. The Recycle pre-scan is the same walk,
//! reading only. The ordering above is kept apart from the Windows calls:
//! `delete_roots_with` takes the recycle request as a function.
use super::{
    child_listing::{ListedChild, Listing},
    copy_scheduler::CopySink,
    execute::Apartment,
    guarded_io,
    identity::{fixed_local, recheck},
    recycle::in_recycle_bin,
    recycle_root::{Judgement, recycle_batch},
    stream_copy::{E_FAIL, MAX_DEPTH, cancelled, path_text},
};
use crate::domain::{
    EntryKind, Fault, FaultCode,
    operations::{ItemOutcome, ItemStatus, OperationSource},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr,
    sync::atomic::AtomicBool,
};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
        FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO,
        FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_INFO_BY_HANDLE_CLASS,
        FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_WRITE_ATTRIBUTES, FileBasicInfo,
        FileDispositionInfo, FileDispositionInfoEx, GetFileInformationByHandle,
        SetFileInformationByHandle,
    },
};

/// How the roots are deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeleteMode {
    Recycle,
    Permanent,
}

/// A root stops once this many of its entries failed.
pub const MAX_ROOT_FAILURES: usize = 1024;
/// Roots whose intents are written at once; for Recycle, also the most roots
/// in one Windows request.
pub const ROOT_BATCH: usize = 64;
/// `HRESULT_FROM_WIN32(ERROR_NOT_SUPPORTED)`.
pub const HR_NOT_SUPPORTED: i32 = 0x8007_0032_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_FILE_INVALID)`: the path names another item than
/// the one chosen.
pub const HR_CHANGED: i32 = 0x8007_03EE_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_CANCELLED)`.
pub const HR_CANCELLED: i32 = 0x8007_04C7_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_DIR_NOT_EMPTY)`.
pub const HR_NOT_EMPTY: i32 = 0x8007_0091_u32 as i32;

/// `removed` is called each time this many more entries are removed.
const REMOVED_REPORT: u64 = 256;
/// The sharing every open allows: other handles stay usable.
const SHARE_ALL: u32 = 7;
/// What a permanent delete opens an entry with (plus `FILE_LIST_DIRECTORY`
/// for a folder).
const REMOVE: u32 = DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES;
/// What the Recycle pre-scan opens a folder with.
const LIST: u32 = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES;

/// A recycle request: `recycle_root::recycle_batch`, or a stand-in in tests.
pub(super) type RecycleBatch<'a> =
    dyn FnMut(&[&OperationSource], usize, &AtomicBool) -> (Vec<Judgement>, i32) + 'a;

/// Deletes `roots` (capture order) with `mode`, recording through `sink` as
/// the module documentation describes. `owner` is the window that owns a
/// Recycle request; Permanent does not use it. Recycle initializes an STA on
/// the calling thread, which must be dedicated to this delete.
///
/// A failed root is an outcome, not an error. An error means the delete
/// stopped: `Cancelled`, a `sink` error, or an error from `roots`; the roots
/// of a window whose intents were not written are untouched.
pub fn delete_roots(
    roots: &mut (dyn Iterator<Item = Result<OperationSource, Fault>> + Send),
    mode: DeleteMode,
    owner: usize,
    cancel: &AtomicBool,
    sink: &dyn CopySink,
) -> Result<(), Fault> {
    let _apartment = match mode {
        DeleteMode::Recycle => Some(Apartment::initialize()?),
        DeleteMode::Permanent => None,
    };
    let mut recycle = recycle_batch;
    delete_roots_with(
        roots,
        mode,
        owner,
        cancel,
        sink,
        &mut recycle,
        MAX_ROOT_FAILURES,
    )
}

/// `delete_roots` with the recycle request and the per-root failure limit
/// given. Tests drive the window ordering through it.
pub(super) fn delete_roots_with(
    roots: &mut (dyn Iterator<Item = Result<OperationSource, Fault>> + Send),
    mode: DeleteMode,
    owner: usize,
    cancel: &AtomicBool,
    sink: &dyn CopySink,
    recycle: &mut RecycleBatch,
    failure_limit: usize,
) -> Result<(), Fault> {
    let mut first = 0u64;
    loop {
        let mut window = Vec::with_capacity(ROOT_BATCH);
        while window.len() < ROOT_BATCH {
            match roots.next() {
                Some(root) => window.push(root?),
                None => break,
            }
        }
        if window.is_empty() {
            return Ok(());
        }
        cancelled(cancel)?;
        let pairs: Vec<(&str, &str)> = window
            .iter()
            .map(|root| (root.path.as_str(), root.path.as_str()))
            .collect();
        sink.intents(&pairs)?;
        let mut record = Recorder {
            sink,
            next: first,
            stopped: false,
        };
        match mode {
            DeleteMode::Permanent => {
                for root in &window {
                    let ended = if record.stopped || cancelled(cancel).is_err() {
                        Ended::Cancelled(ItemStatus::Skipped)
                    } else {
                        remove_root(root, cancel, sink, failure_limit)?
                    };
                    record.root(root, ended)?;
                }
            }
            DeleteMode::Recycle => {
                for (root, ended) in window
                    .iter()
                    .zip(recycle_window(&window, owner, cancel, recycle))
                {
                    record.root(root, ended)?;
                }
            }
        }
        if record.stopped {
            return Err(Fault::new(FaultCode::Cancelled));
        }
        first += window.len() as u64;
    }
}

/// How a root ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ended {
    Judged(ItemStatus, i32),
    /// The cancel flag ended it: `Unknown` once something of it was removed,
    /// else `Skipped`.
    Cancelled(ItemStatus),
}

/// Writes each root's outcome and `root_done` in capture order.
struct Recorder<'a> {
    sink: &'a dyn CopySink,
    /// The capture index of the next root.
    next: u64,
    /// A root was ended by the cancel flag: no `root_done` follows.
    stopped: bool,
}

impl Recorder<'_> {
    fn root(&mut self, root: &OperationSource, ended: Ended) -> Result<(), Fault> {
        let (status, hresult) = match ended {
            Ended::Judged(status, hresult) => (status, hresult),
            Ended::Cancelled(status) => {
                self.stopped = true;
                (status, HR_CANCELLED)
            }
        };
        self.sink.outcome(ItemOutcome {
            source: root.path.clone(),
            destination: Some(root.path.clone()),
            status,
            hresult,
        })?;
        if !self.stopped {
            self.sink.root_done(self.next)?;
        }
        self.next += 1;
        Ok(())
    }
}

/// The Recycle procedure for one window, whose intents are written:
///
/// 1. each root is checked against the target rules, and a folder's tree is
///    walked, read-only, for a link; a root that fails a check is judged and
///    never reaches Windows;
/// 2. the unjudged roots go to `recycle` together, and the ones it leaves
///    unjudged go again; a request that judges none fails them all with its
///    HRESULT, so this ends;
/// 3. the cancel flag is read before each request; once it is on, no request
///    follows, and every unjudged root ends `Cancelled`.
///
/// Returns each root's end, in capture order.
fn recycle_window(
    window: &[OperationSource],
    owner: usize,
    cancel: &AtomicBool,
    recycle: &mut RecycleBatch,
) -> Vec<Ended> {
    let mut judged: Vec<Judgement> = vec![None; window.len()];
    for (slot, root) in judged.iter_mut().zip(window) {
        if cancelled(cancel).is_err() {
            break;
        }
        *slot = recycle_check(root, cancel);
    }
    while cancelled(cancel).is_ok() {
        let pending: Vec<usize> = (0..window.len())
            .filter(|&at| judged[at].is_none())
            .collect();
        if pending.is_empty() {
            break;
        }
        let batch: Vec<&OperationSource> = pending.iter().map(|&at| &window[at]).collect();
        let (answers, hresult) = recycle(&batch, owner, cancel);
        let mut any = false;
        for (&at, answer) in pending.iter().zip(answers) {
            if answer.is_some() {
                judged[at] = answer;
                any = true;
            }
        }
        if !any && cancelled(cancel).is_ok() {
            let hresult = if hresult < 0 { hresult } else { E_FAIL };
            for &at in &pending {
                judged[at] = Some((ItemStatus::Failed, hresult));
            }
        }
    }
    judged
        .into_iter()
        .map(|judgement| match judgement {
            Some((status, hresult)) => Ended::Judged(status, hresult),
            None => Ended::Cancelled(ItemStatus::Skipped),
        })
        .collect()
}

/// Step 1 of `recycle_window` for `root`: its judgement, or `None` when it
/// goes to Windows (or the cancel flag stopped its scan).
fn recycle_check(root: &OperationSource, cancel: &AtomicBool) -> Judgement {
    let (file, attributes) = match open_root(root, DeleteMode::Recycle) {
        Ok(opened) => opened,
        Err(judgement) => return Some(judgement),
    };
    if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return None;
    }
    match walk(file, attributes, &root.path, cancel, &mut LinkScan) {
        Ok(_) | Err(Stop::Cancelled) => None,
        Err(Stop::Judged(status, hresult)) => Some((status, hresult)),
        // A scan that could not finish proves nothing about the folder, so
        // the root fails rather than going to Windows.
        Err(Stop::Fault(_)) => Some((ItemStatus::Failed, E_FAIL)),
    }
}

/// Opens `root` by its path and checks it against the target rules that
/// need no walk: a drive root or an item in a Recycle Bin, a missing root, a
/// link or junction, an item other than the one chosen (volume, file number,
/// kind, or a path that no longer leads to it through plain folders), and,
/// for Recycle, a volume that is not a fixed local drive. Permanent opens it
/// to delete, Recycle to read.
fn open_root(root: &OperationSource, mode: DeleteMode) -> Result<(File, u32), (ItemStatus, i32)> {
    if Path::new(&root.path).file_name().is_none() || in_recycle_bin(&root.path) {
        return Err((ItemStatus::Failed, HR_NOT_SUPPORTED));
    }
    let folder = root.kind == EntryKind::Folder;
    let access = match mode {
        DeleteMode::Permanent => REMOVE,
        DeleteMode::Recycle => FILE_READ_ATTRIBUTES,
    } | if folder { FILE_LIST_DIRECTORY } else { 0 };
    let file = OpenOptions::new()
        .access_mode(access)
        .share_mode(SHARE_ALL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&root.path)
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => (ItemStatus::Skipped, 0),
            _ => (ItemStatus::Failed, io_hresult(&error)),
        })?;
    let info = read_info(&file).map_err(|hresult| (ItemStatus::Failed, hresult))?;
    let attributes = info.dwFileAttributes;
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err((ItemStatus::Failed, HR_NOT_SUPPORTED));
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    if info.dwVolumeSerialNumber != root.volume
        || index != root.file_index
        || (attributes & FILE_ATTRIBUTE_DIRECTORY != 0) != folder
        || recheck(root).is_err()
    {
        return Err((ItemStatus::Failed, HR_CHANGED));
    }
    if mode == DeleteMode::Recycle && !fixed_local(&root.path) {
        return Err((ItemStatus::Failed, HR_NOT_SUPPORTED));
    }
    Ok((file, attributes))
}

/// Deletes one root permanently and judges it: `Changed, 0` once the root
/// itself is gone; `Failed` with `HR_NOT_EMPTY` when something inside
/// stayed, or with the root's own error; `Cancelled` when the flag stopped
/// it. Each entry that could not be removed is recorded as it fails. A sink
/// error stops the delete.
fn remove_root(
    root: &OperationSource,
    cancel: &AtomicBool,
    sink: &dyn CopySink,
    failure_limit: usize,
) -> Result<Ended, Fault> {
    let (file, attributes) = match open_root(root, DeleteMode::Permanent) {
        Ok(opened) => opened,
        Err((status, hresult)) => return Ok(Ended::Judged(status, hresult)),
    };
    let mut remover = Remover {
        sink,
        failure_limit,
        failures: 0,
        removed: 0,
        unreported: 0,
        root_error: None,
    };
    let ended = remove_opened(file, attributes, &root.path, cancel, &mut remover);
    remover.report();
    match ended {
        Ok(ended) => Ok(ended),
        Err(Stop::Cancelled) => Ok(remover.cancelled()),
        Err(Stop::Judged(status, hresult)) => Ok(Ended::Judged(status, hresult)),
        Err(Stop::Fault(fault)) => Err(fault),
    }
}

/// `remove_root` once the root is open.
fn remove_opened(
    file: File,
    attributes: u32,
    path: &str,
    cancel: &AtomicBool,
    remover: &mut Remover,
) -> Result<Ended, Stop> {
    let (file, kept) = if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        walk(file, attributes, path, cancel, remover)?
    } else {
        (file, false)
    };
    if let Some(hresult) = remover.root_error {
        return Ok(Ended::Judged(ItemStatus::Failed, hresult));
    }
    if kept {
        return Ok(Ended::Judged(ItemStatus::Failed, HR_NOT_EMPTY));
    }
    if cancelled(cancel).is_err() {
        return Err(Stop::Cancelled);
    }
    let removed = remove(&file, attributes);
    drop(file);
    match removed {
        Ok(()) => {
            remover.removed_one();
            Ok(Ended::Judged(ItemStatus::Changed, 0))
        }
        Err(hresult) => Ok(Ended::Judged(ItemStatus::Failed, hresult)),
    }
}

/// Why a walk ended before its root was done.
enum Stop {
    Cancelled,
    /// The visitor judged the root: the failure limit, or a link or a
    /// failure found by the Recycle pre-scan.
    Judged(ItemStatus, i32),
    /// A sink call failed.
    Fault(Fault),
}

/// What a walk does with the entries it reaches. Any method can end the walk
/// with a `Stop`.
trait Visit {
    /// The access to open `child` with, or `None` to pass it by unopened.
    fn access(&mut self, child: &ListedChild) -> Result<Option<u32>, Stop>;
    /// `entry`, at `path`, is a file or a link, and is not entered. Returns
    /// whether it stays.
    fn entry(&mut self, entry: File, attributes: u32, path: &str) -> Result<bool, Stop>;
    /// The folder `folder` at `path`, below the root, has nothing left in it.
    /// Returns whether it stays.
    fn emptied(&mut self, folder: File, attributes: u32, path: &str) -> Result<bool, Stop>;
    /// The entry at `path` could not be opened, read or listed; it stays.
    /// `root` marks the root's own listing.
    fn failed(&mut self, path: &str, hresult: i32, root: bool) -> Result<(), Stop>;
}

/// One open folder of a walk.
struct Level {
    folder: File,
    attributes: u32,
    listing: Listing,
    path: String,
    /// Something inside stays (a failure, or a listing that ended early), so
    /// the folder is not removed.
    kept: bool,
}

/// Walks the folder `root` (open, at `path`) depth first, with one handle
/// per level in the shape of `size_scan::walk`, and calls `visit` bottom up:
/// a folder's `emptied` comes after all of its children. A child is opened
/// with `guarded_io::open_named` relative to its folder's handle, so no link
/// is followed, and entered only when the opened handle reads as a folder
/// that is not a reparse point; the listing's attributes only pick the access.
/// A folder `MAX_DEPTH` levels down is not entered and fails. The cancel flag
/// is read before each entry.
///
/// Returns the root's handle, and whether anything below it stays.
fn walk(
    root: File,
    attributes: u32,
    path: &str,
    cancel: &AtomicBool,
    visit: &mut dyn Visit,
) -> Result<(File, bool), Stop> {
    let mut levels = vec![Level {
        folder: root,
        attributes,
        listing: Listing::new(path),
        path: path.to_owned(),
        kept: false,
    }];
    loop {
        if cancelled(cancel).is_err() {
            return Err(Stop::Cancelled);
        }
        let depth = levels.len();
        let Some(level) = levels.last_mut() else {
            unreachable!("the root level is the last to leave");
        };
        let child = match level.listing.next(&level.folder) {
            Some(Ok(child)) => child,
            Some(Err(fault)) => {
                // The listing is over: what it did not reach stays.
                level.kept = true;
                visit.failed(&level.path, fault_hresult(&fault), depth == 1)?;
                continue;
            }
            None => {
                let Some(done) = levels.pop() else {
                    unreachable!("a level was just read");
                };
                let Some(parent) = levels.last_mut() else {
                    return Ok((done.folder, done.kept));
                };
                let stays = done.kept || visit.emptied(done.folder, done.attributes, &done.path)?;
                parent.kept |= stays;
                continue;
            }
        };
        let child_path = match path_text(&Path::new(&level.path).join(&child.name)) {
            Ok(text) => text.to_owned(),
            Err(fault) => {
                level.kept = true;
                visit.failed(&level.path, fault_hresult(&fault), false)?;
                continue;
            }
        };
        let Some(access) = visit.access(&child)? else {
            continue;
        };
        let name: Vec<u16> = child.name.encode_utf16().collect();
        let opened = open_child(&level.folder, &name, &child_path, access).and_then(|file| {
            read_info(&file)
                .map(|info| (file, info.dwFileAttributes))
                .map_err(Unopened::Refused)
        });
        let (file, attributes) = match opened {
            Ok(opened) => opened,
            Err(Unopened::Gone) => continue,
            Err(Unopened::Refused(hresult)) => {
                level.kept = true;
                visit.failed(&child_path, hresult, false)?;
                continue;
            }
        };
        if attributes & FILE_ATTRIBUTE_DIRECTORY == 0
            || attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            level.kept |= visit.entry(file, attributes, &child_path)?;
            continue;
        }
        if depth >= MAX_DEPTH {
            drop(file);
            level.kept = true;
            visit.failed(&child_path, HR_NOT_SUPPORTED, false)?;
            continue;
        }
        levels.push(Level {
            folder: file,
            attributes,
            listing: Listing::new(&child_path),
            path: child_path,
            kept: false,
        });
    }
}

/// The permanent delete's visitor: removes every entry it reaches and
/// records each one it could not remove.
struct Remover<'a> {
    sink: &'a dyn CopySink,
    failure_limit: usize,
    failures: usize,
    /// Entries of this root removed so far, and those not yet reported
    /// through `removed`.
    removed: u64,
    unreported: u64,
    /// The root's own listing failed.
    root_error: Option<i32>,
}

impl Remover<'_> {
    fn removed_one(&mut self) {
        self.removed += 1;
        self.unreported += 1;
        if self.unreported == REMOVED_REPORT {
            self.report();
        }
    }

    fn report(&mut self) {
        if self.unreported > 0 {
            self.sink.removed(self.unreported);
            self.unreported = 0;
        }
    }

    fn cancelled(&self) -> Ended {
        Ended::Cancelled(if self.removed > 0 {
            ItemStatus::Unknown
        } else {
            ItemStatus::Skipped
        })
    }

    /// Removes `entry`, a file, a link or an emptied folder at `path`.
    fn remove(&mut self, entry: File, attributes: u32, path: &str) -> Result<bool, Stop> {
        let removed = remove(&entry, attributes);
        drop(entry);
        match removed {
            Ok(()) => {
                self.removed_one();
                Ok(false)
            }
            Err(hresult) => {
                self.failed(path, hresult, false)?;
                Ok(true)
            }
        }
    }
}

impl Visit for Remover<'_> {
    fn access(&mut self, child: &ListedChild) -> Result<Option<u32>, Stop> {
        Ok(Some(
            REMOVE
                | if child.attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
                    FILE_LIST_DIRECTORY
                } else {
                    0
                },
        ))
    }

    fn entry(&mut self, entry: File, attributes: u32, path: &str) -> Result<bool, Stop> {
        self.remove(entry, attributes, path)
    }

    fn emptied(&mut self, folder: File, attributes: u32, path: &str) -> Result<bool, Stop> {
        self.remove(folder, attributes, path)
    }

    fn failed(&mut self, path: &str, hresult: i32, root: bool) -> Result<(), Stop> {
        if root {
            // The root's outcome carries it.
            self.root_error = Some(hresult);
            return Ok(());
        }
        self.sink
            .outcome(ItemOutcome {
                source: path.to_owned(),
                destination: None,
                status: ItemStatus::Failed,
                hresult,
            })
            .map_err(Stop::Fault)?;
        self.failures += 1;
        if self.failures >= self.failure_limit {
            return Err(Stop::Judged(ItemStatus::Failed, HR_NOT_EMPTY));
        }
        Ok(())
    }
}

/// The Recycle pre-scan's visitor: reads only, and stops at the first link
/// or failure. Only folders are opened; a file's listed attributes tell
/// whether it is a link.
struct LinkScan;

impl Visit for LinkScan {
    fn access(&mut self, child: &ListedChild) -> Result<Option<u32>, Stop> {
        if child.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(Stop::Judged(ItemStatus::Failed, HR_NOT_SUPPORTED));
        }
        Ok((child.attributes & FILE_ATTRIBUTE_DIRECTORY != 0).then_some(LIST))
    }

    fn entry(&mut self, _: File, attributes: u32, _: &str) -> Result<bool, Stop> {
        if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(Stop::Judged(ItemStatus::Failed, HR_NOT_SUPPORTED));
        }
        Ok(false)
    }

    fn emptied(&mut self, _: File, _: u32, _: &str) -> Result<bool, Stop> {
        Ok(false)
    }

    fn failed(&mut self, _: &str, hresult: i32, _: bool) -> Result<(), Stop> {
        Err(Stop::Judged(ItemStatus::Failed, hresult))
    }
}

/// Why a child could not be opened.
enum Unopened {
    /// It is no longer there.
    Gone,
    /// The open failed with this HRESULT.
    Refused(i32),
}

/// Opens the child `name` of `parent`, found at `path`, with `access`
/// through `guarded_io::open_named`, which never follows a reparse point.
/// `open_named` keeps only a fault code, so a refusal other than "not found"
/// takes its HRESULT from `refusal`, or else the nearest one for the fault.
fn open_child(parent: &File, name: &[u16], path: &str, access: u32) -> Result<File, Unopened> {
    match guarded_io::open_named(parent, name, access, SHARE_ALL) {
        Ok(file) => Ok(file),
        Err(fault) if fault.code == FaultCode::NotFound => Err(Unopened::Gone),
        Err(fault) => Err(Unopened::Refused(
            refusal(path, access).unwrap_or_else(|| fault_hresult(&fault)),
        )),
    }
}

/// The Win32 error, as an HRESULT, of opening `path` again with the access,
/// sharing and flags of the refused open; `None` if it opens this time. This
/// open only reads the reason: it changes nothing, its handle is closed at
/// once, and FILE_FLAG_OPEN_REPARSE_POINT keeps it on the entry itself.
fn refusal(path: &str, access: u32) -> Option<i32> {
    OpenOptions::new()
        .access_mode(access)
        .share_mode(SHARE_ALL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .err()
        .map(|error| io_hresult(&error))
}

fn read_info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION, i32> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: FFI category 8: borrowed live handle; the output structure is
    // initialized and exclusively borrowed; nothing is retained.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io_hresult(&io::Error::last_os_error()));
    }
    Ok(info)
}

/// Deletes the entry `file` names: a file, an empty folder, or a link itself.
/// POSIX semantics take the name away at once and ignore a read-only
/// attribute. A file system that has no such delete (not NTFS, or an older
/// Windows) gets the classic one, with a read-only attribute cleared first as
/// `copy_file2::remove_target` does. Returns the failure's HRESULT.
pub(super) fn remove(file: &File, attributes: u32) -> Result<(), i32> {
    let posix = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    match set_information(file, FileDispositionInfoEx, &posix) {
        Ok(()) => return Ok(()),
        Err(ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED | ERROR_INVALID_FUNCTION) => {}
        Err(code) => return Err(win32_hresult(code)),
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
        set_information(file, FileBasicInfo, &basic).map_err(win32_hresult)?;
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    set_information(file, FileDispositionInfo, &disposition).map_err(win32_hresult)
}

/// `SetFileInformationByHandle` of `class` with `value`; the Win32 error.
fn set_information<T>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS, value: &T) -> Result<(), u32> {
    // SAFETY: FFI category 8: the handle is borrowed from a live File; the
    // caller passes the structure `class` names, initialized and with its
    // exact size; the call is synchronous and nothing is retained.
    let done = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            class,
            ptr::from_ref(value).cast(),
            size_of::<T>() as u32,
        )
    };
    if done != 0 {
        return Ok(());
    }
    Err(io::Error::last_os_error()
        .raw_os_error()
        .map_or(0, |code| code as u32))
}

/// `HRESULT_FROM_WIN32(code)` for a failure; `E_FAIL` when there is no code.
fn win32_hresult(code: u32) -> i32 {
    match code {
        0 => E_FAIL,
        code => (0x8007_0000 | (code & 0xFFFF)) as i32,
    }
}

fn io_hresult(error: &io::Error) -> i32 {
    error
        .raw_os_error()
        .map_or(E_FAIL, |code| win32_hresult(code as u32))
}

/// The nearest HRESULT for a fault that kept no Win32 error.
fn fault_hresult(fault: &Fault) -> i32 {
    match fault.code {
        FaultCode::AccessDenied => 0x8007_0005_u32 as i32,
        FaultCode::NotFound => 0x8007_0002_u32 as i32,
        _ => E_FAIL,
    }
}
