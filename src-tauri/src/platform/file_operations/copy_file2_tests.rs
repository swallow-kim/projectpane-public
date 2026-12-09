//! D2/P3: CopyFile2 copies a file's bytes only where the volume pair is proven
//! safe, under the source pin and ADS guards `prepare_entry` holds, and every
//! result maps to exactly one outcome row.
use super::{
    capture_source,
    copy_batch::{Entry, Prepared, TargetFolder, apply_entry, prepare_entry},
    copy_file2::{
        COPYFILE2_MIN_BYTES, Copy2, E_CHANGED_STATE, HRESULT_ALREADY_EXISTS, HRESULT_FILE_EXISTS,
        HRESULT_REQUEST_ABORTED, HRESULT_SHARING_VIOLATION, copy_file2, copy2_outcome,
        falls_back_to_byte_loop, fault_of, remove_target,
    },
    copy_roots,
    copy_scheduler::{EnginePlan, copy_roots_with},
    copy_scheduler_tests::{Recorded, RecordingSink, replay},
    guarded_io,
    stream_copy::{E_ABORT, E_FAIL, StreamDescription, apply_basic, read_basic, stream_inventory},
    volume_profile::{VolumeKind, VolumeProfile},
};
use crate::domain::{
    EntryKind, Fault, FaultCode,
    operations::{ItemStatus, OperationSource},
};
use std::{
    cell::Cell,
    collections::HashMap,
    env,
    fs::{self, File, OpenOptions},
    io,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_READONLY, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES,
    FILE_WRITE_ATTRIBUTES,
};

const MIB: usize = 1024 * 1024;
/// 2001-01-01 00:00 UTC as a FILETIME.
const CREATED_2001: i64 = 126_227_808_000_000_000;
const STREAMS: [(&str, &[u8]); 2] = [
    ("Zone.Identifier", b"[ZoneTransfer]\r\nZoneId=3\r\n"),
    ("한글스트림", b"korean stream"),
];

fn profile(kind: VolumeKind) -> VolumeProfile {
    VolumeProfile {
        kind,
        serial: 1,
        seek_penalty: Some(false),
    }
}

/// A one-worker plan with both profiles known.
fn plan(source: VolumeKind, destination: VolumeKind) -> EnginePlan {
    EnginePlan {
        workers: 1,
        source: Some(profile(source)),
        destination: Some(profile(destination)),
    }
}

/// Bytes that a shifted, repeated or truncated copy does not reproduce.
fn pattern(length: usize) -> Vec<u8> {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        })
        .collect()
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

fn assert_absent(path: &str) {
    assert_eq!(
        fs::symlink_metadata(path).unwrap_err().kind(),
        io::ErrorKind::NotFound,
        "{path}"
    );
}

fn set_readonly(path: &str, readonly: bool) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)] // Windows-only fixture cleanup.
    permissions.set_readonly(readonly);
    fs::set_permissions(path, permissions).unwrap();
}

/// A %TEMP% `source` folder and an empty `target` folder.
struct Fixture {
    _root: tempfile::TempDir,
    source: PathBuf,
    target: OperationSource,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let target = root.path().join("target");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        Self {
            source: PathBuf::from(capture_source(source.to_str().unwrap()).unwrap().path),
            target: capture_source(target.to_str().unwrap()).unwrap(),
            _root: root,
        }
    }

    /// Writes a source file with named streams and captures it.
    fn file(&self, leaf: &str, bytes: &[u8], streams: &[(&str, &[u8])]) -> OperationSource {
        let path = self.source.join(leaf);
        fs::write(&path, bytes).unwrap();
        for (name, value) in streams {
            fs::write(format!("{}:{name}", path.display()), value).unwrap();
        }
        capture_source(path.to_str().unwrap()).unwrap()
    }

    /// The target folder, pinned as the engine pins it.
    fn parent(&self) -> Arc<TargetFolder> {
        Arc::new(TargetFolder {
            handle: guarded_io::open(&self.target, false).unwrap(),
            path: self.target.path.clone(),
        })
    }

    fn copied(&self, leaf: &str) -> String {
        text(&Path::new(&self.target.path).join(leaf))
    }
}

fn leaf(source: &OperationSource) -> &str {
    Path::new(&source.path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap()
}

/// `prepare_entry` as the scheduler calls it: the source opened with today's
/// pin, then every pre-intent check.
fn prepare(source: &OperationSource, parent: &Arc<TargetFolder>, plan: &EnginePlan) -> Prepared {
    let input = guarded_io::open(source, false).unwrap();
    match prepare_entry(source, input, parent, leaf(source), false, plan) {
        Ok(Entry::Copy(prepared)) => prepared,
        Ok(Entry::Skip(skipped)) => panic!("skipped {skipped:?}"),
        Err(error) => panic!("prepare failed: {error:?}"),
    }
}

/// Named streams of a file, by its path.
fn inventory(path: &str) -> Vec<StreamDescription> {
    let identity = capture_source(path).unwrap();
    let primary = File::open(path).unwrap();
    stream_inventory(&identity, &primary).unwrap()
}

#[test]
fn copyfile2_keeps_bytes_streams_attributes_and_creation_time() {
    let f = Fixture::new();
    let bytes = pattern(3 * MIB);
    let path = f.source.join("payload.bin");
    fs::write(&path, &bytes).unwrap();
    for (name, value) in STREAMS {
        fs::write(format!("{}:{name}", path.display()), value).unwrap();
    }
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
        .open(&path)
        .unwrap();
    let mut basic = read_basic(&file).unwrap();
    basic.CreationTime = CREATED_2001;
    basic.FileAttributes |= FILE_ATTRIBUTE_READONLY;
    apply_basic(&file, &basic).unwrap();
    drop(file);
    let source = capture_source(path.to_str().unwrap()).unwrap();
    let prepared = prepare(
        &source,
        &f.parent(),
        &plan(VolumeKind::LocalNtfs, VolumeKind::LocalNtfs),
    );
    assert!(prepared.uses_copyfile2());

    let applied = apply_entry(
        prepared,
        &AtomicBool::new(false),
        &mut vec![0; MIB],
        &|_| {},
    );

    assert_eq!(
        (applied.outcome.status, applied.outcome.hresult),
        (ItemStatus::Changed, 0)
    );
    assert!(applied.error.is_none(), "{:?}", applied.error);
    let target = f.copied("payload.bin");
    assert_eq!(
        applied.outcome.destination.as_deref(),
        Some(target.as_str())
    );
    assert_eq!(fs::read(&target).unwrap(), bytes);
    assert_eq!(inventory(&target), inventory(&source.path));
    for (name, value) in STREAMS {
        assert_eq!(fs::read(format!("{target}:{name}")).unwrap(), value);
    }
    let (copied, original) = (
        fs::metadata(&target).unwrap(),
        fs::metadata(&source.path).unwrap(),
    );
    // CopyFile2 stamps the copy time; only post-check 4 restores this.
    assert_eq!(copied.creation_time(), CREATED_2001 as u64);
    assert_eq!(original.creation_time(), CREATED_2001 as u64);
    assert_eq!(copied.last_write_time(), original.last_write_time());
    assert_eq!(copied.file_attributes(), original.file_attributes());
    assert_ne!(copied.file_attributes() & FILE_ATTRIBUTE_READONLY, 0);
    set_readonly(&source.path, false);
    set_readonly(&target, false);
}

/// CopyFile2 copies files of at least 64 KiB; one byte less takes the byte
/// loop. Both copy as (Changed, 0) with the same bytes, and both report the
/// primary stream's bytes, never the named streams', as copied.
#[test]
fn copyfile2_starts_at_64_kib() {
    assert_eq!(COPYFILE2_MIN_BYTES, 64 * 1024);
    let f = Fixture::new();
    let parent = f.parent();
    let local = plan(VolumeKind::LocalNtfs, VolumeKind::LocalNtfs);
    for (leaf, length, copyfile2) in [
        ("below.bin", 64 * 1024 - 1, false),
        ("at.bin", 64 * 1024, true),
    ] {
        let bytes = pattern(length);
        let source = f.file(leaf, &bytes, &STREAMS);
        let prepared = prepare(&source, &parent, &local);
        assert_eq!(prepared.uses_copyfile2(), copyfile2, "{leaf}");
        let copied = Cell::new(0);

        let applied = apply_entry(
            prepared,
            &AtomicBool::new(false),
            &mut vec![0; MIB],
            &|bytes| copied.set(copied.get() + bytes),
        );

        assert_eq!(copied.get(), length as u64, "{leaf}");
        assert_eq!(
            (applied.outcome.status, applied.outcome.hresult),
            (ItemStatus::Changed, 0),
            "{leaf}"
        );
        assert!(applied.error.is_none(), "{leaf}: {:?}", applied.error);
        assert_eq!(fs::read(f.copied(leaf)).unwrap(), bytes, "{leaf}");
        assert_eq!(
            inventory(&f.copied(leaf)),
            inventory(&source.path),
            "{leaf}"
        );
    }
}

/// A checked success hands back a duplicate of the handle CopyFile2 wrote the
/// target through: the very file at the target path, with the access every
/// post-check needs (the file information, a by-path stream listing and
/// re-applying the basic info).
#[test]
fn checked_copy_returns_a_handle_to_the_file_it_wrote() {
    let f = Fixture::new();
    let source = f.file("payload.bin", &pattern(MIB), &STREAMS);
    let target = f.copied("payload.bin");

    let (result, copied) = copy_file2(&source, &target, &AtomicBool::new(false), &|_| {});

    assert_eq!((result.hresult, result.checked), (0, true));
    let copied = copied.expect("a checked success returns the target handle");
    let opened = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(7)
        .open(&target)
        .unwrap();
    let (info, by_path) = (
        guarded_io::info(&copied).unwrap(),
        guarded_io::info(&opened).unwrap(),
    );
    assert_eq!(
        (
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow
        ),
        (
            by_path.dwVolumeSerialNumber,
            by_path.nFileIndexHigh,
            by_path.nFileIndexLow
        )
    );
    let identity = OperationSource {
        path: target.clone(),
        kind: EntryKind::File,
        volume: info.dwVolumeSerialNumber,
        file_index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    };
    assert_eq!(
        stream_inventory(&identity, &copied).unwrap(),
        inventory(&source.path)
    );
    let mut basic = read_basic(&copied).unwrap();
    basic.CreationTime = CREATED_2001;
    apply_basic(&copied, &basic).unwrap();
    drop(copied);
    assert_eq!(
        fs::metadata(&target).unwrap().creation_time(),
        CREATED_2001 as u64
    );
}

/// Opens `path` with no sharing at all, which fails while any other handle to
/// the file is open, then deletes it.
fn assert_unheld_and_delete(path: &str) {
    drop(
        OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(path)
            .unwrap(),
    );
    fs::remove_file(path).unwrap();
}

/// `apply_entry` holds no target handle once it returns: neither after a
/// checked success nor after a planted target's FILE_EXISTS row, whose
/// planted bytes stay as they were.
#[test]
fn apply_entry_holds_no_target_handle_once_it_returns() {
    let f = Fixture::new();
    let parent = f.parent();
    let local = plan(VolumeKind::LocalNtfs, VolumeKind::LocalNtfs);
    let copied = f.file("copied.bin", &pattern(MIB), &STREAMS);
    let applied = apply_entry(
        prepare(&copied, &parent, &local),
        &AtomicBool::new(false),
        &mut vec![0; MIB],
        &|_| {},
    );
    assert_eq!(
        (applied.outcome.status, applied.outcome.hresult),
        (ItemStatus::Changed, 0)
    );
    assert_unheld_and_delete(&f.copied("copied.bin"));

    let planted = f.file("planted.bin", &pattern(64 * 1024), &[]);
    let prepared = prepare(&planted, &parent, &local);
    assert!(prepared.uses_copyfile2());
    fs::write(f.copied("planted.bin"), b"planted").unwrap();
    let applied = apply_entry(
        prepared,
        &AtomicBool::new(false),
        &mut vec![0; MIB],
        &|_| {},
    );
    assert_eq!(
        (applied.outcome.status, applied.outcome.hresult),
        (ItemStatus::Failed, HRESULT_FILE_EXISTS)
    );
    assert_eq!(
        applied.error.map(|error| error.code),
        Some(FaultCode::DestinationExists)
    );
    assert_eq!(fs::read(f.copied("planted.bin")).unwrap(), b"planted");
    assert_unheld_and_delete(&f.copied("planted.bin"));
}

/// A copy that fails after stream 1 started, once the duplicate is taken,
/// returns no handle: it is closed before `copy_file2` returns, so nothing
/// holds the partial target CopyFile2 deletes. Through `apply_entry` the row
/// is (Failed, the HRESULT) and no target is left.
#[test]
fn failure_after_stream_start_returns_no_handle_and_leaves_no_target() {
    const HRESULT_LOCK_VIOLATION: i32 = 0x8007_0021_u32 as i32;
    let f = Fixture::new();
    let source = f.file("locked.bin", &pattern(4 * MIB), &[]);
    let target = f.copied("locked.bin");
    // Every read of the source through another handle now fails.
    let lock = File::open(&source.path).unwrap();
    lock.lock().unwrap();

    let (result, copied) = copy_file2(&source, &target, &AtomicBool::new(false), &|_| {});

    assert_eq!(
        (result.hresult, result.checked),
        (HRESULT_LOCK_VIOLATION, true),
        "HRESULT {:#010x}",
        result.hresult
    );
    assert!(copied.is_none());
    assert_absent(&target);

    let prepared = prepare(
        &source,
        &f.parent(),
        &plan(VolumeKind::LocalNtfs, VolumeKind::LocalNtfs),
    );
    let applied = apply_entry(
        prepared,
        &AtomicBool::new(false),
        &mut vec![0; MIB],
        &|_| {},
    );
    assert_eq!(
        (applied.outcome.status, applied.outcome.hresult),
        (ItemStatus::Failed, HRESULT_LOCK_VIOLATION)
    );
    assert_eq!(
        applied.error.map(|error| error.code),
        Some(FaultCode::IoError)
    );
    assert_absent(&target);
    drop(lock);
}

#[test]
fn copyfile2_runs_while_deny_write_pins_are_held() {
    let f = Fixture::new();
    let bytes = pattern(3 * MIB);
    let source = f.file("pinned.bin", &bytes, &STREAMS);
    let parent = f.parent();
    let prepared = prepare(
        &source,
        &parent,
        &plan(VolumeKind::LocalNtfs, VolumeKind::LocalNtfs),
    );
    // The pins deny writers to the primary stream and to each named stream.
    assert!(OpenOptions::new().write(true).open(&source.path).is_err());
    for (name, _) in STREAMS {
        let stream = format!("{}:{name}", source.path);
        assert!(OpenOptions::new().write(true).open(stream).is_err());
    }

    let (result, copied) = copy_file2(
        &prepared.source,
        &prepared.target_path,
        &AtomicBool::new(false),
        &|_| {},
    );

    assert_eq!(
        result,
        Copy2 {
            hresult: 0,
            checked: true,
            changed: false,
            cancelled: false,
        },
        "HRESULT {:#010x}",
        result.hresult
    );
    assert!(copied.is_some());
    drop(copied);
    assert_eq!(fs::read(&prepared.target_path).unwrap(), bytes);
    drop(prepared);
}

#[test]
fn sharing_violation_before_stream_start_falls_back_only_without_target() {
    let violation = Copy2 {
        hresult: HRESULT_SHARING_VIOLATION,
        checked: false,
        changed: false,
        cancelled: false,
    };
    assert!(falls_back_to_byte_loop(&violation, false));
    assert!(!falls_back_to_byte_loop(&violation, true));
    assert_eq!(
        copy2_outcome(&violation, false, true),
        (ItemStatus::Unknown, HRESULT_SHARING_VIOLATION)
    );
    let checked = Copy2 {
        checked: true,
        ..violation
    };
    assert!(!falls_back_to_byte_loop(&checked, false));
    let denied = Copy2 {
        hresult: 0x8007_0005_u32 as i32,
        ..violation
    };
    assert!(!falls_back_to_byte_loop(&denied, false));
}

#[test]
fn wsl_destination_with_streams_takes_the_stream_path() {
    let f = Fixture::new();
    let parent = f.parent();
    let to_wsl = plan(VolumeKind::LocalNtfs, VolumeKind::Wsl);
    // At least 64 KiB, so only the stream rule keeps it off CopyFile2.
    let streamy = f.file("streamy.txt", &pattern(64 * 1024), &STREAMS[..1]);
    let plain = f.file("plain.txt", &pattern(64 * 1024), &[]);
    assert!(!prepare(&streamy, &parent, &to_wsl).uses_copyfile2());
    assert!(prepare(&plain, &parent, &to_wsl).uses_copyfile2());
    // Without both profiles there is no CopyFile2, and a folder never uses it.
    let unknown = EnginePlan {
        source: None,
        ..to_wsl
    };
    assert!(!prepare(&plain, &parent, &unknown).uses_copyfile2());
    let folder = f.source.join("folder");
    fs::create_dir(&folder).unwrap();
    let folder = capture_source(folder.to_str().unwrap()).unwrap();
    let local = plan(VolumeKind::LocalNtfs, VolumeKind::LocalNtfs);
    assert!(!prepare(&folder, &parent, &local).uses_copyfile2());
}

#[test]
fn copy2_outcome_table() {
    use ItemStatus::{Changed, Failed, Unknown};
    let result = |hresult: i32, checked: bool, changed: bool, cancelled: bool| Copy2 {
        hresult,
        checked,
        changed,
        cancelled,
    };
    let disk_full = 0x8007_0070_u32 as i32;
    for present in [false, true] {
        for removed in [false, true] {
            // Checked success: post-checks decide, from (Changed, 0).
            assert_eq!(
                copy2_outcome(&result(0, true, false, false), removed, present),
                (Changed, 0)
            );
            // Someone else's item: never probed, never removed.
            for exists in [HRESULT_FILE_EXISTS, HRESULT_ALREADY_EXISTS] {
                assert_eq!(
                    copy2_outcome(&result(exists, false, false, false), removed, present),
                    (Failed, exists)
                );
            }
        }
        // Unchecked success: what removing this call's target achieved.
        assert_eq!(
            copy2_outcome(&result(0, false, false, false), true, present),
            (Failed, E_CHANGED_STATE)
        );
        assert_eq!(
            copy2_outcome(&result(0, false, false, false), false, present),
            (Unknown, E_CHANGED_STATE)
        );
        let left = if present { Unknown } else { Failed };
        assert_eq!(
            copy2_outcome(
                &result(HRESULT_REQUEST_ABORTED, false, true, false),
                false,
                present
            ),
            (left, E_CHANGED_STATE)
        );
        for checked in [false, true] {
            assert_eq!(
                copy2_outcome(
                    &result(HRESULT_REQUEST_ABORTED, checked, false, true),
                    false,
                    present
                ),
                (left, E_ABORT)
            );
        }
        let violation = result(HRESULT_SHARING_VIOLATION, false, false, false);
        assert_eq!(falls_back_to_byte_loop(&violation, present), !present);
        if present {
            assert_eq!(
                copy2_outcome(&violation, false, present),
                (Unknown, HRESULT_SHARING_VIOLATION)
            );
        }
        assert_eq!(
            copy2_outcome(&result(disk_full, true, false, false), false, present),
            (left, disk_full)
        );
    }
}

#[test]
fn fault_of_maps_each_hresult() {
    for (hresult, code) in [
        (HRESULT_FILE_EXISTS, FaultCode::DestinationExists),
        (HRESULT_ALREADY_EXISTS, FaultCode::DestinationExists),
        (E_CHANGED_STATE, FaultCode::StaleRequest),
        (E_ABORT, FaultCode::Cancelled),
        (HRESULT_REQUEST_ABORTED, FaultCode::Cancelled),
        (0x8007_0005_u32 as i32, FaultCode::AccessDenied),
        (0x8007_0002_u32 as i32, FaultCode::NotFound),
        (0x8007_0003_u32 as i32, FaultCode::NotFound),
        (HRESULT_SHARING_VIOLATION, FaultCode::IoError),
        (0x8007_0070_u32 as i32, FaultCode::IoError),
    ] {
        assert_eq!(fault_of(hresult), Fault::new(code), "{hresult:#010x}");
    }
}

#[test]
fn copyfile2_cancelled_at_stream_start_reports_failed_abort_without_target() {
    let f = Fixture::new();
    let source = f.file("cancelled.bin", &pattern(MIB), &[]);
    let target = f.copied("cancelled.bin");

    let (result, copied) = copy_file2(&source, &target, &AtomicBool::new(true), &|_| {});

    assert_eq!(result.hresult, HRESULT_REQUEST_ABORTED);
    assert!(result.cancelled && !result.checked && !result.changed);
    assert!(copied.is_none());
    assert_absent(&target);
    assert_eq!(
        copy2_outcome(&result, false, false),
        (ItemStatus::Failed, E_ABORT)
    );
}

/// Review Focus 3: a cancel while CopyFile2 is in the middle of a large file
/// stops the copy within one chunk. The item is (Failed, E_ABORT) with no
/// target, or (Unknown, E_ABORT) with the partial target kept and named:
/// never a file that no record names.
#[test]
fn copyfile2_cancel_mid_file_reports_abort_without_unrecorded_target() {
    let f = Fixture::new();
    let source = f.file("large.bin", &vec![0x5A; 64 * MIB], &[]);
    let target = f.copied("large.bin");
    let cancel = AtomicBool::new(false);
    // The first bytes CopyFile2 reports set the cancel flag.
    let sink = RecordingSink::cancel_on_copied(&cancel);
    let local = |_: &OperationSource| (None, plan(VolumeKind::LocalNtfs, VolumeKind::LocalNtfs));
    let started = Instant::now();

    let (result, _) = copy_roots_with(
        &mut std::iter::once(Ok::<_, Fault>(source.clone())),
        &f.target,
        None,
        false,
        &cancel,
        &sink,
        &local,
    );

    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
    assert_eq!(result.unwrap_err().code, FaultCode::Cancelled);
    assert!(sink.bytes() > 0, "CopyFile2 reported no bytes");
    let records = sink.records();
    let outcomes: Vec<_> = records
        .iter()
        .filter_map(|record| match record {
            Recorded::Outcome(item) => Some(item),
            _ => None,
        })
        .collect();
    let [outcome] = outcomes[..] else {
        panic!("{records:?}");
    };
    assert_eq!(outcome.source, source.path);
    assert_eq!(outcome.destination.as_deref(), Some(target.as_str()));
    assert_eq!(outcome.hresult, E_ABORT);
    let exists = fs::symlink_metadata(&target).is_ok();
    assert!(
        matches!(
            (outcome.status, exists),
            (ItemStatus::Failed, false) | (ItemStatus::Unknown, true)
        ),
        "{:?} with the target {}",
        outcome.status,
        if exists { "present" } else { "absent" }
    );
    assert!(replay(&records, std::slice::from_ref(&target)).is_empty());
}

#[test]
fn remove_target_deletes_a_read_only_copy_but_never_a_folder() {
    let f = Fixture::new();
    let copy = f.copied("copied.txt");
    fs::write(&copy, b"copied").unwrap();
    set_readonly(&copy, true);
    let folder = f.copied("folder");
    fs::create_dir(&folder).unwrap();
    let wide = |path: &str| -> Vec<u16> { path.encode_utf16().chain([0]).collect() };

    assert!(remove_target(&wide(&copy)));
    assert!(!remove_target(&wide(&folder)));
    assert!(!remove_target(&wide(&copy)));

    assert_absent(&copy);
    assert!(fs::metadata(&folder).unwrap().is_dir());
}

/// `open_named` takes one leaf. Each name below reaches an existing item when
/// NtCreateFile resolves it: through a subfolder, or into a named stream. Its
/// NTSTATUS would map to success, `NotFound` or `IoError`, never to
/// `InvalidPath`, so `InvalidPath` shows the name was refused before the call.
#[test]
fn open_named_rejects_a_name_that_is_not_one_leaf() {
    let f = Fixture::new();
    let folder = Path::new(&f.target.path);
    fs::create_dir(folder.join("sub")).unwrap();
    fs::write(folder.join("sub").join("x"), b"x").unwrap();
    fs::write(folder.join("f"), b"f").unwrap();
    fs::write(format!("{}:s", folder.join("f").display()), b"s").unwrap();
    let parent = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
        .unwrap();
    let open = |name: &str| {
        let name: Vec<u16> = name.encode_utf16().collect();
        guarded_io::open_named(&parent, &name, FILE_READ_ATTRIBUTES, 7)
    };
    for name in ["sub\\x", "sub/x", "f:s", "f:s:$DATA", "f::$DATA", ""] {
        assert_eq!(
            open(name).unwrap_err().code,
            FaultCode::InvalidPath,
            "{name:?}"
        );
    }
    assert!(open("f").is_ok());
    assert_eq!(open("missing").unwrap_err().code, FaultCode::NotFound);
}

/// Removes a WSL fixture child when dropped, so a failing assertion still
/// leaves nothing behind under the WSL home.
struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        match fs::remove_dir_all(&self.0) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                eprintln!("could not remove {}: {error}", self.0.display())
            }
            _ => {}
        }
    }
}

/// Writes each named stream of `path`.
fn write_streams(path: &Path, streams: &[(&str, &[u8])]) {
    for (name, value) in streams {
        fs::write(format!("{}:{name}", path.display()), value).unwrap();
    }
}

/// A WSL (9P) folder stores no named streams. A file or folder that has some
/// is copied without them and finishes `Changed`; the source keeps every
/// stream, and no `name:stream` side file appears on the destination. Covers
/// the byte loop (small file), a file large enough for CopyFile2 (which must
/// not run, as it would create the side files) and a folder whose own streams
/// and child's streams are dropped.
#[test]
#[ignore = "needs PROJECTPANE_WSL_FIXTURE_PARENT"]
fn wsl_target_copies_stream_sources_without_streams() {
    let parent = env::var("PROJECTPANE_WSL_FIXTURE_PARENT")
        .expect("set PROJECTPANE_WSL_FIXTURE_PARENT to a folder under \\\\wsl.localhost");
    // A fresh child: creating it fails if the name is taken.
    let child = Path::new(&parent).join(format!(
        "projectpane-copyfile2-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&child).unwrap();
    let guard = RemoveOnDrop(child);
    let local = tempfile::tempdir().unwrap();
    let zone = [STREAMS[0]];
    let plain = local.path().join("plain.txt");
    let plain_bytes = pattern(MIB + 17);
    fs::write(&plain, &plain_bytes).unwrap();
    let streamy = local.path().join("streamy.txt");
    fs::write(&streamy, b"streamy").unwrap();
    write_streams(&streamy, &zone);
    // The case of a downloaded archive: large enough for CopyFile2.
    let big = local.path().join("big.bin");
    let big_bytes = pattern(COPYFILE2_MIN_BYTES as usize + 17);
    fs::write(&big, &big_bytes).unwrap();
    let big_streams = [STREAMS[0], ("custom", b"custom stream".as_slice())];
    write_streams(&big, &big_streams);
    let tree = local.path().join("tree");
    fs::create_dir(&tree).unwrap();
    let tree_streams = [("folder", b"folder stream".as_slice())];
    write_streams(&tree, &tree_streams);
    let inner = tree.join("inner.txt");
    fs::write(&inner, b"inner").unwrap();
    write_streams(&inner, &zone);
    let destination = capture_source(guard.0.to_str().unwrap()).unwrap();
    // Whatever the volume kinds say, an entry whose streams are dropped never
    // takes CopyFile2; the same pair still gives it to a file without streams.
    let wsl_parent = Arc::new(TargetFolder {
        handle: guarded_io::open(&destination, false).unwrap(),
        path: destination.path.clone(),
    });
    let claimed_local = plan(VolumeKind::LocalNtfs, VolumeKind::LocalNtfs);
    let big_source = capture_source(big.to_str().unwrap()).unwrap();
    assert!(!prepare(&big_source, &wsl_parent, &claimed_local).uses_copyfile2());
    let plain_source = capture_source(plain.to_str().unwrap()).unwrap();
    assert!(prepare(&plain_source, &wsl_parent, &claimed_local).uses_copyfile2());
    drop(wsl_parent);
    // Each root is its own copy: a root whose checks fail discards the batch
    // it shares with earlier roots.
    let copy = |root: &Path| {
        let source = capture_source(root.to_str().unwrap()).unwrap();
        let sink = RecordingSink::default();
        let result = copy_roots(
            &mut std::iter::once(Ok::<_, Fault>(source.clone())),
            &destination,
            None,
            false,
            &AtomicBool::new(false),
            &sink,
        );
        (source, result, sink.records())
    };
    let outcomes = |records: &[Recorded]| -> Vec<(String, Option<String>, ItemStatus)> {
        records
            .iter()
            .filter_map(|record| match record {
                Recorded::Outcome(item) => {
                    Some((item.source.clone(), item.destination.clone(), item.status))
                }
                _ => None,
            })
            .collect()
    };

    // Copies `root` and checks the run: it finishes, the journal replays with
    // nothing pending, each item (the root and its `children`) has an intent,
    // and the run reports `count` outcomes, all `Changed`, for exactly those
    // items at their expected targets. A folder reports twice: when it is
    // created and when it is finalized.
    let copied = |root: &Path, children: &[&str], count: usize| {
        let (source, result, records) = copy(root);
        if let Err(error) = result {
            panic!("{}: {error:?}; {records:?}", source.path);
        }
        let target = Path::new(&destination.path).join(root.file_name().unwrap());
        assert!(replay(&records, &[text(&target)]).is_empty(), "{records:?}");
        let mut expected = vec![(source.path.clone(), text(&target))];
        for child in children {
            expected.push((
                text(&Path::new(&source.path).join(child)),
                text(&target.join(child)),
            ));
        }
        for (item, _) in &expected {
            assert!(
                records.iter().any(|record| matches!(
                    record,
                    Recorded::Intents(pairs) if pairs.iter().any(|(source, _)| source == item)
                )),
                "no intent for {item}: {records:?}"
            );
        }
        let reported = outcomes(&records);
        assert_eq!(reported.len(), count, "{records:?}");
        assert!(
            reported
                .iter()
                .all(|(_, _, status)| *status == ItemStatus::Changed),
            "{records:?}"
        );
        let mut pairs: Vec<(String, String)> = reported
            .into_iter()
            .map(|(source, destination, _)| (source, destination.unwrap()))
            .collect();
        pairs.sort();
        pairs.dedup();
        expected.sort();
        assert_eq!(pairs, expected, "{records:?}");
        target
    };

    let plain_target = copied(&plain, &[], 1);
    assert_eq!(fs::read(&plain_target).unwrap(), plain_bytes);
    let streamy_target = copied(&streamy, &[], 1);
    assert_eq!(fs::read(&streamy_target).unwrap(), b"streamy");
    let big_target = copied(&big, &[], 1);
    assert_eq!(fs::read(&big_target).unwrap(), big_bytes);
    let tree_target = copied(&tree, &["inner.txt"], 3);
    assert!(tree_target.is_dir());
    assert_eq!(fs::read(tree_target.join("inner.txt")).unwrap(), b"inner");

    // The destination holds the copied items and nothing else: no stream
    // became a side file, whether named with `:` or with the U+F03A that
    // stands in for it on a 9P share.
    let mut names = Vec::new();
    let mut folders = vec![guard.0.clone()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            assert!(
                !name.contains(':') && !name.contains('\u{F03A}'),
                "side file {name:?} in {}",
                folder.display()
            );
            let path = entry.path();
            names.push(text(path.strip_prefix(&guard.0).unwrap()));
            if entry.file_type().unwrap().is_dir() {
                folders.push(path);
            }
        }
    }
    names.sort();
    assert_eq!(
        names,
        [
            "big.bin",
            "plain.txt",
            "streamy.txt",
            "tree",
            "tree\\inner.txt"
        ]
    );
    // Every source keeps its streams, byte for byte.
    for (path, streams) in [
        (&streamy, zone.as_slice()),
        (&big, big_streams.as_slice()),
        (&tree, tree_streams.as_slice()),
        (&inner, zone.as_slice()),
    ] {
        for (name, value) in streams {
            assert_eq!(
                fs::read(format!("{}:{name}", path.display())).unwrap(),
                *value,
                "{}:{name}",
                path.display()
            );
        }
    }
    fs::remove_dir_all(&guard.0).unwrap();
    assert_absent(guard.0.to_str().unwrap());
}

/// The case users meet with Linux kernel headers such as `xt_CONNMARK.h` and
/// `xt_connmark.h`: a WSL folder whose children differ only in letter case,
/// copied to Windows with the production planner (byte loop for the small
/// pair, CopyFile2 for the large pair, and a folder pair). Under skip-existing
/// the later of each pair is skipped and the copy finishes, as in 1.5.3;
/// under fail-on-existing the later one fails and the copy stops.
#[test]
#[ignore = "needs PROJECTPANE_WSL_FIXTURE_PARENT"]
fn wsl_case_only_siblings_skip_under_skip_and_stop_a_fail_copy() {
    let parent = env::var("PROJECTPANE_WSL_FIXTURE_PARENT")
        .expect("set PROJECTPANE_WSL_FIXTURE_PARENT to a folder under \\wsl.localhost");
    let child = Path::new(&parent).join(format!(
        "projectpane-case-pair-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&child).unwrap();
    let guard = RemoveOnDrop(child);
    let headers = guard.0.join("headers");
    fs::create_dir(&headers).unwrap();
    let large = pattern(COPYFILE2_MIN_BYTES as usize + 17);
    for (name, bytes) in [
        ("xt_CONNMARK.h", b"upper".to_vec()),
        ("xt_connmark.h", b"lower".to_vec()),
        ("BIG.bin", large.clone()),
        ("big.bin", large.clone()),
    ] {
        fs::write(headers.join(name), bytes).unwrap();
    }
    for name in ["Dir", "dir"] {
        fs::create_dir(headers.join(name)).unwrap();
        fs::write(headers.join(name).join("inner.txt"), name).unwrap();
    }
    assert_eq!(
        fs::read_dir(&headers).unwrap().count(),
        6,
        "the fixture needs a case-sensitive Linux folder"
    );
    let source = capture_source(headers.to_str().unwrap()).unwrap();
    for skip in [true, false] {
        let local = tempfile::tempdir().unwrap();
        let destination = capture_source(local.path().to_str().unwrap()).unwrap();
        let sink = RecordingSink::default();
        let result = copy_roots(
            &mut std::iter::once(Ok::<_, Fault>(source.clone())),
            &destination,
            None,
            skip,
            &AtomicBool::new(false),
            &sink,
        );
        let records = sink.records();
        let root = text(&Path::new(&destination.path).join("headers"));
        assert!(replay(&records, std::slice::from_ref(&root)).is_empty());
        // The outcomes of each case pair's members, by lower-case name.
        let mut pairs: HashMap<String, Vec<(ItemStatus, i32)>> = HashMap::new();
        for record in &records {
            if let Recorded::Outcome(item) = record
                && Path::new(&item.source).parent() == Some(Path::new(&source.path))
            {
                let leaf = Path::new(&item.source).file_name().unwrap();
                pairs
                    .entry(leaf.to_str().unwrap().to_lowercase())
                    .or_default()
                    .push((item.status, item.hresult));
            }
        }
        if skip {
            result.unwrap();
            assert_eq!(pairs.len(), 3, "{records:?}");
            for (name, statuses) in &pairs {
                let skipped = statuses
                    .iter()
                    .filter(|&&status| status == (ItemStatus::Skipped, 0))
                    .count();
                let changed = statuses
                    .iter()
                    .filter(|&&(status, _)| status == ItemStatus::Changed)
                    .count();
                assert_eq!(skipped, 1, "{name}: {statuses:?}");
                assert_eq!(changed + skipped, statuses.len(), "{name}: {statuses:?}");
            }
            assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
            assert_eq!(fs::read(Path::new(&root).join("big.bin")).unwrap(), large);
        } else {
            assert_eq!(result.unwrap_err().code, FaultCode::DestinationExists);
            let failed: Vec<_> = pairs
                .values()
                .flatten()
                .filter(|(status, hresult)| {
                    *status == ItemStatus::Failed && [E_FAIL, HRESULT_FILE_EXISTS].contains(hresult)
                })
                .collect();
            // Another pair's collision may already be in flight when the
            // first one stops the copy.
            assert!(!failed.is_empty(), "{records:?}");
            assert!(
                pairs
                    .values()
                    .flatten()
                    .all(|(status, _)| *status != ItemStatus::Skipped),
                "{records:?}"
            );
        }
    }
    fs::remove_dir_all(&guard.0).unwrap();
    assert_absent(guard.0.to_str().unwrap());
}
