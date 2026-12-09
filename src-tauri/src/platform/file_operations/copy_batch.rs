//! D1 batch units. `prepare_entry` runs every read-side check and changes
//! nothing. `apply_entry` and `finalize_folder` run only after the batch's
//! intents are durable.
use super::{
    capture_source,
    child_listing::Listing,
    copy_file2::{
        COPYFILE2_MIN_BYTES, HRESULT_ALREADY_EXISTS, HRESULT_FILE_EXISTS, copy_file2,
        copy2_outcome, falls_back_to_byte_loop, fault_of, remove_target,
    },
    copy_scheduler::EnginePlan,
    guarded_io,
    phase_probe::timed,
    stream_copy::{
        E_ABORT, E_FAIL, NamedStream, apply_basic, cancelled, capture_streams, copy_bytes,
        copy_named_streams, has_named_streams, inspect_basic, long_path, outcome, path_text,
        verify_source_streams, verify_stream_inventory,
    },
    volume_profile::{VolumeKind, use_copyfile2},
};
use crate::domain::{EntryKind, Fault, FaultCode, operations::*};
use std::{
    fs::{self, File},
    path::Path,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_BASIC_INFO, FILE_READ_ATTRIBUTES,
};

/// Most intent-carrying items (entries and folder finalizes) one barrier covers.
pub(super) const INTENT_BATCH_LIMIT: usize = 64;
/// A batch closes once this much time has passed since its first item.
pub(super) const INTENT_BATCH_WINDOW: Duration = Duration::from_millis(250);
/// A batch closes once its prepared entries pin this many source handles.
pub(super) const BATCH_HANDLE_LIMIT: usize = 512;

/// A created target folder (or the destination) that children are created in.
pub(super) struct TargetFolder {
    pub handle: File,
    pub path: String,
}

/// An entry whose read-side checks passed. It pins its source and streams,
/// has changed nothing, and has no intent record yet.
pub(super) struct Prepared {
    pub source: OperationSource,
    pub target_path: String,
    pub folder: bool,
    parent: Arc<TargetFolder>,
    name: String,
    input: File,
    basic: FILE_BASIC_INFO,
    /// The source's named streams. They stay pinned until the entry is
    /// applied, also when `drop_streams` leaves them out of the copy, so the
    /// source is verified against its whole stream inventory.
    streams: Vec<NamedStream>,
    /// The source has named streams and the destination volume cannot store
    /// them (no `FILE_NAMED_STREAMS`: a WSL folder, a FAT32 or exFAT drive).
    /// The entry is copied without them: no stream is created on the target,
    /// and the target must list none.
    drop_streams: bool,
    /// A file whose bytes CopyFile2 copies: the run's volume pair allows it,
    /// the file has at least `COPYFILE2_MIN_BYTES`, and its streams are not
    /// dropped (CopyFile2 copies streams itself).
    copyfile2: bool,
    /// The run's destination is WSL (9P), which lists no named streams.
    destination_wsl: bool,
    /// The copy skips existing targets: a name collision at create is
    /// recorded `Skipped`, as an occupied target at the probe is.
    skip_existing: bool,
}
impl Prepared {
    /// Source handles this entry pins: the primary stream and each named stream.
    pub fn handles(&self) -> usize {
        1 + self.streams.len()
    }
    /// The (source path, target path) its intent record names.
    pub fn intent(&self) -> (&str, &str) {
        (&self.source.path, &self.target_path)
    }
    /// Whether `apply_entry` copies this file's bytes with CopyFile2.
    pub fn uses_copyfile2(&self) -> bool {
        self.copyfile2
    }
}

pub(super) enum Entry {
    Copy(Prepared),
    Skip(ItemOutcome),
}

/// Today's pre-intent checks, without any record: the leaf name, the occupied
/// target, basic info and stream capture. A source with named streams whose
/// destination volume cannot store them is copied without them
/// (`drop_streams`); the volume is asked only for such a source, and a failed
/// query is a fault. `plan` is the run's: its volume pair decides whether
/// CopyFile2 copies the bytes of a file of at least `COPYFILE2_MIN_BYTES`
/// (64 KiB); a smaller file, or one whose streams are dropped, takes the byte
/// loop.
pub(super) fn prepare_entry(
    source: &OperationSource,
    input: File,
    parent: &Arc<TargetFolder>,
    name: &str,
    skip_existing: bool,
    plan: &EnginePlan,
) -> Result<Entry, Fault> {
    validate_leaf_name(name)?;
    let target = Path::new(&parent.path).join(name);
    let target_path = path_text(&target)?;
    // Check occupied targets before journal intent, and bind an existing item to
    // native identity so aliases/reparse points cannot become a silent skip.
    match timed!(TargetProbe, fs::symlink_metadata(&target)) {
        Ok(_) => {
            let existing = capture_source(target_path)?;
            let _existing_pin = guarded_io::open(&existing, false)?;
            if (existing.volume, existing.file_index) == (source.volume, source.file_index) {
                return Err(Fault::new(FaultCode::InvalidPath));
            }
            if skip_existing {
                return Ok(Entry::Skip(outcome(
                    source,
                    target_path,
                    ItemStatus::Skipped,
                    0,
                )));
            }
            return Err(Fault::new(FaultCode::DestinationExists));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let basic = timed!(InspectBasic, inspect_basic(&input, &source.path))?;
    let (streams, size) = timed!(StreamCapture, capture_streams(source, &input, &basic))?;
    let drop_streams = !streams.is_empty() && !has_named_streams(&parent.handle)?;
    let folder = source.kind == EntryKind::Folder;
    // CopyFile2 would copy the streams itself and, on a 9P destination, leave
    // each as a `name:stream` side file.
    let copyfile2 = !folder
        && !drop_streams
        && size >= COPYFILE2_MIN_BYTES
        && matches!(
            (plan.source, plan.destination),
            (Some(s), Some(d)) if use_copyfile2(&s, &d, !streams.is_empty())
        );
    Ok(Entry::Copy(Prepared {
        source: source.clone(),
        target_path: target_path.to_owned(),
        folder,
        parent: Arc::clone(parent),
        name: name.to_owned(),
        input,
        basic,
        streams,
        drop_streams,
        copyfile2,
        destination_wsl: matches!(plan.destination, Some(d) if d.kind == VolumeKind::Wsl),
        skip_existing,
    }))
}

/// A folder created in the target whose children are being copied.
pub(super) struct CreatedFolder {
    pub source: OperationSource,
    pub basic: FILE_BASIC_INFO,
    /// Pins the source folder until its children finish. The folder is listed
    /// through it and its children are opened relative to it.
    pub pin: File,
    pub target: Arc<TargetFolder>,
    pub listing: Listing,
}

/// One applied entry: its outcome, the folder to descend into, and the error
/// that stops the batch.
pub(super) struct Applied {
    pub outcome: ItemOutcome,
    pub folder: Option<CreatedFolder>,
    pub error: Option<Fault>,
}

fn stopped(
    source: &OperationSource,
    target_path: &str,
    status: ItemStatus,
    hresult: i32,
    error: Fault,
) -> Applied {
    Applied {
        outcome: outcome(source, target_path, status, hresult),
        folder: None,
        error: Some(error),
    }
}

/// Under skip-existing, the create met an existing name after the intent was
/// durable. Two names that differ only in letter case both pass the probe and
/// collide here, as can an item created since the probe. The item is skipped
/// with no change, as an occupied target at the probe is: a folder is not
/// entered, the existing item is not touched, and the copy goes on. Without
/// skip-existing the collision fails the item and stops the copy.
fn skipped_at_create(source: &OperationSource, target_path: &str) -> Applied {
    Applied {
        outcome: outcome(source, target_path, ItemStatus::Skipped, 0),
        folder: None,
        error: None,
    }
}

/// The post-intent body. Call it only once `entry`'s intent is durable. A file
/// of at least `COPYFILE2_MIN_BYTES` (64 KiB) whose volume pair allows it, and
/// whose streams are not dropped, is copied with CopyFile2; everything else
/// takes the byte loop. Either way `copied` hears of each increase of the
/// unnamed stream's copied bytes.
pub(super) fn apply_entry(
    entry: Prepared,
    cancel: &AtomicBool,
    buffer: &mut [u8],
    copied: &dyn Fn(u64),
) -> Applied {
    if entry.uses_copyfile2() {
        return apply_copyfile2(entry, cancel, buffer, copied);
    }
    apply_bytes(entry, cancel, buffer, copied)
}

/// Copies a file's bytes with CopyFile2 while `entry` keeps holding the source
/// pin and the ADS guards (Ruling N9), then maps the result to one row of the
/// outcome table. A failed or unknown outcome stops the copy.
fn apply_copyfile2(
    entry: Prepared,
    cancel: &AtomicBool,
    buffer: &mut [u8],
    copied: &dyn Fn(u64),
) -> Applied {
    let Prepared {
        source,
        target_path,
        ..
    } = &entry;
    if let Err(error) = cancelled(cancel) {
        return stopped(source, target_path, ItemStatus::Failed, E_ABORT, error);
    }
    let (result, target) = timed!(DataCopy, copy_file2(source, target_path, cancel, copied));
    if result.hresult >= 0 && result.checked {
        return match post_checks(&entry, target) {
            Ok(()) => Applied {
                outcome: outcome(source, target_path, ItemStatus::Changed, 0),
                folder: None,
                error: None,
            },
            Err(error) => stopped(source, target_path, ItemStatus::Unknown, E_FAIL, error),
        };
    }
    // `copy_file2` returns a target handle only for a checked success, so no
    // handle is held while the target is probed or removed below.
    drop(target);
    let (status, hresult) = match result.hresult {
        // Finished from a source that was never checked. Under
        // COPY_FILE_FAIL_IF_EXISTS this call created the target, so it is
        // removed.
        0.. => {
            let removed = remove_target(&long_path(target_path));
            copy2_outcome(&result, removed, true)
        }
        // Someone else's item: never probed, never removed.
        HRESULT_FILE_EXISTS | HRESULT_ALREADY_EXISTS if entry.skip_existing => {
            return skipped_at_create(source, target_path);
        }
        HRESULT_FILE_EXISTS | HRESULT_ALREADY_EXISTS => copy2_outcome(&result, false, true),
        _ => {
            let present = timed!(
                TargetProbe,
                target_present(&entry.parent.handle, &entry.name)
            );
            if falls_back_to_byte_loop(&result, present) {
                // CopyFile2 could not open the source, and no target exists.
                // The durable intent already names this exact pair, so the
                // byte loop copies the file under the same pins.
                return apply_bytes(entry, cancel, buffer, copied);
            }
            copy2_outcome(&result, false, present)
        }
    };
    stopped(source, target_path, status, hresult, fault_of(hresult))
}

/// Whether an item named `name` exists under `parent`. Only `NotFound` counts
/// as absent: any other error counts as present, which is the safe side.
fn target_present(parent: &File, name: &str) -> bool {
    let name: Vec<u16> = name.encode_utf16().collect();
    !matches!(
        guarded_io::open_named(parent, &name, FILE_READ_ATTRIBUTES, 7),
        Err(error) if error.code == FaultCode::NotFound
    )
}

/// The checks after a checked CopyFile2 success, in order:
/// 1. the target is a file on the pinned parent's volume and not the source
///    itself;
/// 2. the source and its streams are unchanged;
/// 3. the target's streams match the source's (skipped on WSL: 9P lists no
///    streams, and CopyFile2 runs there only for a source without them);
/// 4. the basic info is re-applied, restoring the creation time CopyFile2
///    stamped.
///
/// `target` is `copy_file2`'s duplicate of the handle CopyFile2 wrote the
/// file through, so checks 1 and 4 run on that very file, under CopyFile2's
/// own access and sharing, without opening it again: a second open with data
/// access made the antivirus filter scan every copy again. Check 3 lists the
/// target's streams by path (`stream_inventory`, `FindFirstStreamW`): it reads
/// no data, but it is not tied to the handle. A checked success without the
/// handle fails closed.
fn post_checks(entry: &Prepared, target: Option<File>) -> Result<(), Fault> {
    let target = target.ok_or_else(|| Fault::new(FaultCode::IoError))?;
    let info = timed!(CreateTarget, guarded_io::info(&target))?;
    let parent = timed!(CreateTarget, guarded_io::info(&entry.parent.handle))?;
    let file_index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0
        || info.dwVolumeSerialNumber != parent.dwVolumeSerialNumber
        || (info.dwVolumeSerialNumber, file_index) == (entry.source.volume, entry.source.file_index)
    {
        return Err(Fault::new(FaultCode::StaleRequest));
    }
    timed!(
        StreamVerify,
        verify_source_streams(&entry.source, &entry.input, &entry.basic, &entry.streams)
    )?;
    if !entry.destination_wsl {
        let target_identity = OperationSource {
            path: entry.target_path.clone(),
            kind: entry.source.kind,
            volume: info.dwVolumeSerialNumber,
            file_index,
        };
        timed!(
            StreamVerify,
            verify_stream_inventory(&target_identity, &target, &entry.streams)
        )?;
    }
    timed!(ApplyBasic, apply_basic(&target, &entry.basic))
}

/// Today's byte-loop body: create the target relative to `parent`, check its
/// identity, copy the bytes and named streams, verify, and apply basic info.
/// With `drop_streams` no named stream is created on the target: the source
/// is still verified against its whole stream inventory, and the target must
/// list no stream at all.
fn apply_bytes(
    entry: Prepared,
    cancel: &AtomicBool,
    buffer: &mut [u8],
    copied: &dyn Fn(u64),
) -> Applied {
    let Prepared {
        source,
        target_path,
        folder,
        parent,
        name,
        mut input,
        basic,
        mut streams,
        drop_streams,
        skip_existing,
        ..
    } = entry;
    if let Err(error) = cancelled(cancel) {
        return stopped(&source, &target_path, ItemStatus::Failed, E_ABORT, error);
    }
    let mut output = match timed!(
        CreateTarget,
        guarded_io::create(&parent.handle, &name, folder)
    ) {
        Ok(file) => file,
        Err(error) if skip_existing && error.code == FaultCode::DestinationExists => {
            return skipped_at_create(&source, &target_path);
        }
        // No mutation was made.
        Err(error) => return stopped(&source, &target_path, ItemStatus::Failed, E_FAIL, error),
    };
    let mut copied_streams = Vec::new();
    let result = (|| {
        let info = timed!(CreateTarget, guarded_io::info(&output))?;
        if info.dwVolumeSerialNumber == source.volume
            && ((u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow))
                == source.file_index
        {
            return Err(Fault::new(FaultCode::StaleRequest));
        }
        if !folder {
            timed!(
                DataCopy,
                copy_bytes(&mut input, &mut output, buffer, cancel, copied)
            )?;
        }
        if !drop_streams {
            copied_streams = timed!(
                NamedStreamCopy,
                copy_named_streams(&mut streams, &parent.handle, &output, &name, buffer, cancel)
            )?;
        }
        timed!(
            StreamVerify,
            verify_source_streams(&source, &input, &basic, &streams)
        )?;
        let target_identity = OperationSource {
            path: target_path.clone(),
            kind: source.kind,
            volume: info.dwVolumeSerialNumber,
            file_index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        };
        // With dropped streams the target must list none. This check is
        // narrow: on a volume without `FILE_NAMED_STREAMS` the inventory lists
        // nothing, so it cannot see a 9P `name:stream` side file, which is a
        // separate file. What keeps side files away is that a dropped-streams
        // entry never calls `create_stream` (no `copy_named_streams` above)
        // and never takes CopyFile2 (`prepare_entry`).
        let expected: &[NamedStream] = if drop_streams { &[] } else { &streams };
        timed!(
            StreamVerify,
            verify_stream_inventory(&target_identity, &output, expected)
        )?;
        if !folder {
            timed!(ApplyBasic, apply_basic(&output, &basic))?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let hresult = if error.code == FaultCode::Cancelled {
            E_ABORT
        } else {
            E_FAIL
        };
        return stopped(&source, &target_path, ItemStatus::Unknown, hresult, error);
    }
    let _stream_guards = copied_streams;
    if !folder {
        return Applied {
            outcome: outcome(&source, &target_path, ItemStatus::Changed, 0),
            folder: None,
            error: None,
        };
    }
    // The first query runs while this folder's intent is open, so a folder
    // that cannot be listed gets today's paired outcome for a failed `read_dir`.
    let mut listing = Listing::new(&source.path);
    if let Err(error) = timed!(Enumerate, listing.start(&input)) {
        return stopped(&source, &target_path, ItemStatus::Unknown, E_FAIL, error);
    }
    Applied {
        outcome: outcome(&source, &target_path, ItemStatus::Changed, 0),
        folder: Some(CreatedFolder {
            source,
            basic,
            pin: input,
            target: Arc::new(TargetFolder {
                handle: output,
                path: target_path,
            }),
            listing,
        }),
        error: None,
    }
}

/// Applies a folder's basic info once all its children are done.
pub(super) fn finalize_folder(folder: &CreatedFolder) -> (ItemOutcome, Option<Fault>) {
    match timed!(
        ApplyBasic,
        apply_basic(&folder.target.handle, &folder.basic)
    ) {
        Ok(()) => (
            outcome(&folder.source, &folder.target.path, ItemStatus::Changed, 0),
            None,
        ),
        Err(error) => (
            outcome(
                &folder.source,
                &folder.target.path,
                ItemStatus::Unknown,
                E_FAIL,
            ),
            Some(error),
        ),
    }
}

/// The outcome of an item whose intent is durable but that was never started.
pub(super) fn aborted(source: &OperationSource, target_path: &str) -> ItemOutcome {
    outcome(source, target_path, ItemStatus::Failed, E_ABORT)
}

#[cfg(test)]
#[path = "copy_batch_drop_tests.rs"]
mod tests;
