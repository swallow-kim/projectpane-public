//! D1 batch units. `prepare_entry` runs every read-side check and changes
//! nothing. `apply_entry` and `finalize_folder` run only after the batch's
//! intents are durable.
use super::{
    capture_source,
    child_listing::Listing,
    guarded_io,
    phase_probe::timed,
    stream_copy::{
        E_ABORT, E_FAIL, NamedStream, apply_basic, cancelled, capture_streams, copy_bytes,
        copy_named_streams, has_named_streams, inspect_basic, outcome, path_text,
        verify_source_streams, verify_stream_inventory,
    },
};
use crate::domain::{EntryKind, Fault, FaultCode, operations::*};
use std::{
    fs::{self, File},
    path::Path,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};
use windows_sys::Win32::Storage::FileSystem::FILE_BASIC_INFO;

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
    streams: Vec<NamedStream>,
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
}

pub(super) enum Entry {
    Copy(Prepared),
    Skip(ItemOutcome),
}

/// Today's pre-intent checks, without any record: the leaf name, the occupied
/// target, basic info, stream capture and the destination ADS pre-check.
pub(super) fn prepare_entry(
    source: &OperationSource,
    input: File,
    parent: &Arc<TargetFolder>,
    name: &str,
    skip_existing: bool,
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
    let streams = timed!(StreamCapture, capture_streams(source, &input, &basic))?;
    if !streams.is_empty() && !has_named_streams(&parent.handle)? {
        return Err(Fault::new(FaultCode::DestinationStreamsUnsupported));
    }
    Ok(Entry::Copy(Prepared {
        source: source.clone(),
        target_path: target_path.to_owned(),
        folder: source.kind == EntryKind::Folder,
        parent: Arc::clone(parent),
        name: name.to_owned(),
        input,
        basic,
        streams,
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

/// Today's post-intent body. Call it only once `entry`'s intent is durable.
pub(super) fn apply_entry(entry: Prepared, cancel: &AtomicBool, buffer: &mut [u8]) -> Applied {
    let Prepared {
        source,
        target_path,
        folder,
        parent,
        name,
        mut input,
        basic,
        mut streams,
    } = entry;
    if let Err(error) = cancelled(cancel) {
        return stopped(&source, &target_path, ItemStatus::Failed, E_ABORT, error);
    }
    let mut output = match timed!(
        CreateTarget,
        guarded_io::create(&parent.handle, &name, folder)
    ) {
        Ok(file) => file,
        // A racing collision is not a proven skip. No mutation was made.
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
                copy_bytes(&mut input, &mut output, buffer, cancel)
            )?;
        }
        copied_streams = timed!(
            NamedStreamCopy,
            copy_named_streams(&mut streams, &parent.handle, &output, &name, buffer, cancel)
        )?;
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
        timed!(
            StreamVerify,
            verify_stream_inventory(&target_identity, &output, &streams)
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
