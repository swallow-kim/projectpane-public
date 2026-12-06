//! Test-only P0 experiments, never wired into product code: journal-less
//! upper bounds (the product `copy_root` with no journal, and `CopyFile2` on
//! 1..N worker threads), and a `CopyFile2` probe of named-stream behaviour.
//!
//! The `CopyFile2` call follows the private reference engine: exactly
//! `COPY_FILE_FAIL_IF_EXISTS`, and the source handle `CopyFile2` opened is
//! checked against the captured identity at `STREAM_STARTED` of stream 1. A
//! copy whose check never ran is not kept (the target is removed).
use super::{
    bench_fixture::{self as kit, Shape, SourceSet},
    capture_source, copy_root,
    copy_scheduler::{CopySink, EnginePlan, copy_roots_with, detect_plan},
    volume_profile::VolumeKey,
};
use crate::domain::{
    Fault,
    operations::{ItemOutcome, OperationSource},
};
use serde_json::{Value, json};
use std::{
    ffi::{OsString, c_void},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    mem::{offset_of, size_of},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_HANDLE_EOF, ERROR_NO_MORE_FILES, HANDLE},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, COPY_FILE_FAIL_IF_EXISTS, COPYFILE2_CALLBACK_ERROR,
        COPYFILE2_CALLBACK_STREAM_STARTED, COPYFILE2_EXTENDED_PARAMETERS, COPYFILE2_MESSAGE,
        COPYFILE2_MESSAGE_ACTION, COPYFILE2_PROGRESS_CANCEL, COPYFILE2_PROGRESS_CONTINUE,
        CopyFile2, DELETE, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
        FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_BASIC_INFO, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO, FILE_INFO_BY_HANDLE_CLASS,
        FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_WRITE_ATTRIBUTES, FileBasicInfo,
        FileDispositionInfo, FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo, FindClose,
        FindFirstStreamW, FindNextStreamW, FindStreamInfoStandard, GetFileInformationByHandle,
        GetFileInformationByHandleEx, GetVolumeInformationByHandleW, SYNCHRONIZE,
        SetFileInformationByHandle, WIN32_FIND_STREAM_DATA,
    },
};

/// `HRESULT_FROM_WIN32(ERROR_FILE_EXISTS)`.
const FILE_EXISTS: i32 = 0x8007_0050_u32 as i32;
/// `E_CHANGED_STATE`: the copy finished without its source identity check.
const CHANGED_STATE: i32 = 0x8000_000C_u32 as i32;
const BATCH_BYTES: usize = 64 * 1024;

fn long_path(path: &str) -> Vec<u16> {
    let verbatim = match path.strip_prefix(r"\\") {
        Some(unc) => format!(r"\\?\UNC\{unc}"),
        None => format!(r"\\?\{path}"),
    };
    verbatim.encode_utf16().chain([0]).collect()
}

/// `(volume, file index)` of an open handle.
fn identity(handle: HANDLE) -> Option<(u32, u64)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the caller keeps `handle` open for this synchronous query; the
    // output is initialized and exclusively borrowed; nothing is retained.
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
        return None;
    }
    Some((
        info.dwVolumeSerialNumber,
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

/// What the progress routine saw during one `CopyFile2` call.
#[derive(Default)]
struct Watch {
    expected: (u32, u64),
    checked: bool,
    changed: bool,
    /// `(stream number, stream size)` of every `STREAM_STARTED`.
    streams: Vec<(u32, u64)>,
    /// `(copy phase, stream number, HRESULT)` of every `CALLBACK_ERROR`.
    errors: Vec<(i32, u32, i32)>,
}

/// How one `CopyFile2` call ended.
struct Copy2 {
    hresult: i32,
    checked: bool,
    changed: bool,
    streams: Vec<(u32, u64)>,
    errors: Vec<(i32, u32, i32)>,
}

impl Copy2 {
    /// Copied and checked: the only result a copy keeps.
    fn kept(&self) -> bool {
        self.hresult >= 0 && self.checked
    }
}

unsafe extern "system" fn progress(
    message: *const COPYFILE2_MESSAGE,
    context: *const c_void,
) -> COPYFILE2_MESSAGE_ACTION {
    // SAFETY: CopyFile2 passes a message valid for this call and the context
    // pointer `copy_file2` gave it, which points to a live `Watch` that nothing
    // else touches while CopyFile2 runs on this thread.
    let (message, watch) = unsafe { (&*message, &mut *context.cast_mut().cast::<Watch>()) };
    match message.Type {
        COPYFILE2_CALLBACK_STREAM_STARTED => {
            // SAFETY: `Type` says `StreamStarted` is the member CopyFile2 wrote.
            let started = unsafe { message.Info.StreamStarted };
            watch
                .streams
                .push((started.dwStreamNumber, started.uliStreamSize));
            if started.dwStreamNumber == 1 {
                if identity(started.hSourceFile) != Some(watch.expected) {
                    watch.changed = true;
                    return COPYFILE2_PROGRESS_CANCEL;
                }
                watch.checked = true;
            }
            COPYFILE2_PROGRESS_CONTINUE
        }
        COPYFILE2_CALLBACK_ERROR => {
            // SAFETY: `Type` says `Error` is the member CopyFile2 wrote.
            let error = unsafe { message.Info.Error };
            watch
                .errors
                .push((error.CopyPhase, error.dwStreamNumber, error.hrFailure));
            if watch.errors.len() > 64 {
                COPYFILE2_PROGRESS_CANCEL
            } else {
                COPYFILE2_PROGRESS_CONTINUE
            }
        }
        _ => COPYFILE2_PROGRESS_CONTINUE,
    }
}

fn copy_file2(source: &str, target: &str, expected: (u32, u64)) -> Copy2 {
    let (source, target) = (long_path(source), long_path(target));
    let mut watch = Watch {
        expected,
        ..Watch::default()
    };
    let parameters = COPYFILE2_EXTENDED_PARAMETERS {
        dwSize: size_of::<COPYFILE2_EXTENDED_PARAMETERS>() as u32,
        dwCopyFlags: COPY_FILE_FAIL_IF_EXISTS,
        pfCancel: ptr::null_mut(),
        pProgressRoutine: Some(progress),
        pvCallbackContext: (&raw mut watch).cast(),
    };
    // SAFETY: both paths are NUL-terminated UTF-16 living through the call;
    // the parameters are initialized with their own size. CopyFile2 is
    // synchronous and calls `progress` on this thread only while it runs, so
    // the context pointer is used only during the call; `watch` outlives it
    // and is not touched here until CopyFile2 returns.
    let hresult = unsafe { CopyFile2(source.as_ptr(), target.as_ptr(), &parameters) };
    let copied = Copy2 {
        hresult,
        checked: watch.checked,
        changed: watch.changed,
        streams: watch.streams,
        errors: watch.errors,
    };
    if hresult >= 0 && !copied.checked {
        // Finished from a source that was never checked: not kept.
        remove_target(&target);
    }
    copied
}

/// Deletes a plain file `CopyFile2` created (NUL-terminated UTF-16 path),
/// clearing a copied read-only attribute first.
fn remove_target(target: &[u16]) -> bool {
    let path = OsString::from_wide(target.strip_suffix(&[0]).unwrap_or(target));
    let Ok(file) = OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    else {
        return false;
    };
    let Some(attributes) = attributes_of(&file) else {
        return false;
    };
    if attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return false;
    }
    if attributes & FILE_ATTRIBUTE_READONLY != 0 {
        let basic = FILE_BASIC_INFO {
            FileAttributes: match attributes & !FILE_ATTRIBUTE_READONLY {
                0 => FILE_ATTRIBUTE_NORMAL,
                rest => rest,
            },
            ..FILE_BASIC_INFO::default()
        };
        if !set_information(&file, FileBasicInfo, &basic) {
            return false;
        }
    }
    set_information(
        &file,
        FileDispositionInfo,
        &FILE_DISPOSITION_INFO { DeleteFile: true },
    )
}

fn attributes_of(file: &File) -> Option<u32> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: borrowed live handle; initialized exclusive output; nothing retained.
    (unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0)
        .then_some(info.dwFileAttributes)
}

fn set_information<T>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS, value: &T) -> bool {
    // SAFETY: borrowed live handle; the caller passes the structure `class`
    // names, initialized and with its exact size; synchronous, nothing retained.
    unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            class,
            ptr::from_ref(value).cast(),
            size_of::<T>() as u32,
        ) != 0
    }
}

fn open_folder(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .share_mode(7)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn open_attributes(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

struct Child {
    name: String,
    file_index: u64,
    folder: bool,
}

fn read_bytes<const N: usize>(entry: &[u8], at: usize) -> io::Result<[u8; N]> {
    entry
        .get(at..at + N)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| io::Error::other("malformed directory batch"))
}

/// Lists a folder in 64 KiB `FileIdBothDirectoryInfo` batches.
fn list_by_handle(folder: &File) -> io::Result<Vec<Child>> {
    let mut storage = vec![0u64; BATCH_BYTES / 8];
    let mut children = Vec::new();
    let mut class = FileIdBothDirectoryRestartInfo;
    loop {
        // SAFETY: borrowed live handle; the 8-byte aligned buffer is
        // exclusively borrowed with its exact byte length; synchronous.
        if unsafe {
            GetFileInformationByHandleEx(
                folder.as_raw_handle(),
                class,
                storage.as_mut_ptr().cast(),
                BATCH_BYTES as u32,
            )
        } == 0
        {
            let error = io::Error::last_os_error();
            return match error.raw_os_error().map(|code| code as u32) {
                Some(ERROR_NO_MORE_FILES) => Ok(children),
                Some(ERROR_FILE_NOT_FOUND) if class == FileIdBothDirectoryRestartInfo => {
                    Ok(children)
                }
                _ => Err(error),
            };
        }
        class = FileIdBothDirectoryInfo;
        // SAFETY: the buffer is a live, initialized u64 allocation; viewing it as
        // bytes of the same length is always valid.
        let batch: &[u8] =
            unsafe { std::slice::from_raw_parts(storage.as_ptr().cast(), BATCH_BYTES) };
        let mut offset = 0usize;
        loop {
            let entry = batch
                .get(offset..)
                .ok_or_else(|| io::Error::other("malformed directory batch"))?;
            let length = u32::from_ne_bytes(read_bytes(
                entry,
                offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength),
            )?) as usize;
            let at = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
            let name: Vec<u16> = entry
                .get(at..at + length)
                .ok_or_else(|| io::Error::other("malformed directory batch"))?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&unit| u16::from_ne_bytes(unit))
                .collect();
            if name != [46] && name != [46, 46] {
                let attributes = u32::from_ne_bytes(read_bytes(
                    entry,
                    offset_of!(FILE_ID_BOTH_DIR_INFO, FileAttributes),
                )?);
                children.push(Child {
                    name: String::from_utf16(&name).map_err(io::Error::other)?,
                    file_index: u64::from_ne_bytes(read_bytes(
                        entry,
                        offset_of!(FILE_ID_BOTH_DIR_INFO, FileId),
                    )?),
                    folder: attributes & FILE_ATTRIBUTE_DIRECTORY != 0,
                });
            }
            match u32::from_ne_bytes(read_bytes(entry, 0)?) {
                0 => break,
                next => offset += next as usize,
            }
        }
    }
}

/// `read_dir` plus one handle per child for its identity.
fn list_by_open(path: &Path) -> io::Result<Vec<Child>> {
    let mut children = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let handle = open_attributes(&entry.path())?;
        let (_, file_index) = identity(handle.as_raw_handle())
            .ok_or_else(|| io::Error::other("identity unavailable"))?;
        children.push(Child {
            name: entry
                .file_name()
                .into_string()
                .map_err(|_| io::Error::other("name"))?,
            file_index,
            folder: entry.file_type()?.is_dir(),
        });
    }
    Ok(children)
}

struct Job {
    source: String,
    target: String,
    expected: (u32, u64),
}

/// Lists `source` recursively, creates every target folder (parents first)
/// under `target`, and returns the file jobs. The second value says how the
/// folders were listed.
fn plan(source: &Path, target: &Path) -> Result<(Vec<Job>, &'static str), String> {
    let root = open_folder(source).map_err(|e| e.to_string())?;
    let (volume, _) = identity(root.as_raw_handle()).ok_or("root identity")?;
    fs::create_dir(target).map_err(|e| e.to_string())?;
    let mut jobs = Vec::new();
    let mut how = "FileIdBothDirectoryInfo";
    let mut pending = vec![(source.to_path_buf(), target.to_path_buf())];
    while let Some((from, to)) = pending.pop() {
        let folder = open_folder(&from).map_err(|e| e.to_string())?;
        let children = match list_by_handle(&folder) {
            Ok(children) if children.iter().all(|child| child.file_index != 0) => children,
            _ => {
                how = "read_dir+open";
                list_by_open(&from).map_err(|e| e.to_string())?
            }
        };
        for child in children {
            let (from_child, to_child) = (from.join(&child.name), to.join(&child.name));
            if child.folder {
                fs::create_dir(&to_child).map_err(|e| e.to_string())?;
                pending.push((from_child, to_child));
            } else {
                jobs.push(Job {
                    source: from_child.to_str().ok_or("utf-8")?.to_owned(),
                    target: to_child.to_str().ok_or("utf-8")?.to_owned(),
                    expected: (volume, child.file_index),
                });
            }
        }
    }
    Ok((jobs, how))
}

/// Copies `jobs` with `CopyFile2` on `workers` threads.
fn run_jobs(jobs: &[Job], workers: usize) -> Result<(), String> {
    let next = AtomicUsize::new(0);
    let failure = Mutex::new(None::<String>);
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        for _ in 0..workers.clamp(1, jobs.len().max(1)) {
            scope.spawn(|| {
                while !stop.load(Ordering::Acquire) {
                    let Some(job) = jobs.get(next.fetch_add(1, Ordering::AcqRel)) else {
                        return;
                    };
                    let copied = copy_file2(&job.source, &job.target, job.expected);
                    let error = if !copied.kept() {
                        Some(format!(
                            "{}: hresult {:#010x}, checked {}, changed {}",
                            job.source, copied.hresult, copied.checked, copied.changed
                        ))
                    } else {
                        None
                    };
                    if let Some(error) = error {
                        stop.store(true, Ordering::Release);
                        let mut slot = failure.lock().unwrap_or_else(|p| p.into_inner());
                        slot.get_or_insert(error);
                        return;
                    }
                }
            });
        }
    });
    match failure.into_inner().unwrap_or_else(|p| p.into_inner()) {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// A `CopySink` that records nothing.
struct NoopSink;

impl CopySink for NoopSink {
    fn intents(&self, _: &[(&str, &str)]) -> Result<(), Fault> {
        Ok(())
    }
    fn outcome(&self, _: ItemOutcome) -> Result<(), Fault> {
        Ok(())
    }
    fn root_done(&self, _: u64) -> Result<(), Fault> {
        Ok(())
    }
}

/// One journal-less engine, or the product engine with a no-op sink.
#[derive(Clone, Copy)]
enum Engine {
    /// The product `copy_root`: one worker, no journal, no per-file flush.
    Stream,
    /// `CopyFile2` on N workers, no journal.
    CopyFile2(usize),
    /// The product `copy_roots` on N workers with a no-op sink, and the
    /// detected volume profiles.
    Product(usize),
}

impl Engine {
    fn parse(text: &str) -> Self {
        let (name, workers) = text.split_once(':').unwrap_or((text, "1"));
        let workers = workers.parse().expect("engine workers");
        match name {
            "stream" => Self::Stream,
            "cf2" => Self::CopyFile2(workers),
            "engine" => Self::Product(workers),
            other => panic!("unknown engine {other}"),
        }
    }

    fn label(self) -> String {
        match self {
            Self::Stream => "stream_copy:1".into(),
            Self::CopyFile2(workers) => format!("copyfile2:{workers}"),
            Self::Product(workers) => format!("engine:{workers}"),
        }
    }

    /// Copies `set` to `target/source`; returns how folders were listed.
    fn copy(self, set: &SourceSet, target: &Path) -> Result<&'static str, String> {
        match self {
            Self::Stream => {
                let source = capture_source(set.root.to_str().ok_or("utf-8")?)
                    .map_err(|e| format!("{:?}", e.code))?;
                let destination = capture_source(target.to_str().ok_or("utf-8")?)
                    .map_err(|e| format!("{:?}", e.code))?;
                copy_root(
                    &source,
                    &destination,
                    None,
                    false,
                    &AtomicBool::new(false),
                    |_: &[(&str, &str)]| Ok(()),
                    |_| Ok(()),
                )
                .map_err(|e| format!("{:?}", e.code))?;
                Ok("read_dir")
            }
            Self::CopyFile2(workers) => {
                let (jobs, how) = plan(&set.root, &target.join("source"))?;
                run_jobs(&jobs, workers)?;
                Ok(how)
            }
            Self::Product(workers) => {
                let source = capture_source(set.root.to_str().ok_or("utf-8")?)
                    .map_err(|e| format!("{:?}", e.code))?;
                let destination = capture_source(target.to_str().ok_or("utf-8")?)
                    .map_err(|e| format!("{:?}", e.code))?;
                let detected = detect_plan(&source, &destination);
                let planner = |_: &OperationSource| {
                    (
                        Some(VolumeKey::new("bench", 0)),
                        EnginePlan {
                            workers,
                            ..detected
                        },
                    )
                };
                let (result, _) = copy_roots_with(
                    &mut std::iter::once(Ok::<_, Fault>(source)),
                    &destination,
                    None,
                    false,
                    &AtomicBool::new(false),
                    &NoopSink,
                    &planner,
                );
                result.map_err(|e| format!("{:?}", e.code))?;
                Ok("handle_query")
            }
        }
    }
}

/// Journal-less upper bounds for one set. Run by hand:
/// - `PROJECTPANE_COPY_BENCH_ROOT`: existing target base (fresh child per run)
/// - `PROJECTPANE_COPY_BENCH_SOURCE_ROOT`: existing source base (default: target base)
/// - `PROJECTPANE_COPY_BENCH_COUNT` (600), `_SIZE` (4096), `_SHAPE` (`flat`/`tree`), `_RUNS` (3)
/// - `PROJECTPANE_COPY_BENCH_ENGINES`: comma list of `stream`, `cf2:<n>`, `engine:<n>`
///
/// Engines alternate within each run so cache and order effects spread evenly.
#[test]
#[ignore = "requires explicit PROJECTPANE_COPY_BENCH_ROOT synthetic storage base"]
fn copy_upper_bound_p0_benchmark() {
    let base = kit::env_base("PROJECTPANE_COPY_BENCH_ROOT").expect("PROJECTPANE_COPY_BENCH_ROOT");
    let source_base =
        kit::env_base("PROJECTPANE_COPY_BENCH_SOURCE_ROOT").unwrap_or_else(|| base.clone());
    let count = kit::env_number("PROJECTPANE_COPY_BENCH_COUNT", 600).clamp(1, 4096) as usize;
    let size = kit::env_number("PROJECTPANE_COPY_BENCH_SIZE", 4096);
    let runs = kit::env_number("PROJECTPANE_COPY_BENCH_RUNS", 3).clamp(1, 9) as usize;
    let shape = Shape::from_env(
        std::env::var("PROJECTPANE_COPY_BENCH_SHAPE")
            .ok()
            .as_deref(),
    );
    let engines: Vec<Engine> = std::env::var("PROJECTPANE_COPY_BENCH_ENGINES")
        .unwrap_or_else(|_| "stream,cf2:1,cf2:8".into())
        .split(',')
        .map(Engine::parse)
        .collect();
    let target_fixture = tempfile::Builder::new()
        .prefix("pp-p0-bound-target-")
        .tempdir_in(&base)
        .expect("target fixture");
    let source_fixture = tempfile::Builder::new()
        .prefix("pp-p0-bound-source-")
        .tempdir_in(&source_base)
        .expect("source fixture");
    let result = (|| -> Result<Value, String> {
        let set = kit::create_source(source_fixture.path(), shape, count, size, 0x5030_0B0D)
            .map_err(|e| e.to_string())?;
        let mut times = vec![Vec::new(); engines.len()];
        let mut listing = vec![""; engines.len()];
        for run in 1..=runs {
            for (slot, engine) in engines.iter().enumerate() {
                let target = target_fixture
                    .path()
                    .join(format!("run{run:02}-engine{slot:02}"));
                fs::create_dir(&target).map_err(|e| e.to_string())?;
                kit::settle();
                let timer = Instant::now();
                listing[slot] = engine.copy(&set, &target)?;
                times[slot].push(timer.elapsed().as_secs_f64() * 1000.0);
                kit::verify_tree(&set, &target.join("source"))
                    .map_err(|error| format!("{}: {error}", engine.label()))?;
            }
        }
        let results: Vec<Value> = engines
            .iter()
            .enumerate()
            .map(|(slot, engine)| {
                let median = kit::median(&times[slot]);
                json!({
                    "engine": engine.label(),
                    "listing": listing[slot],
                    "runs_ms": times[slot],
                    "median_ms": median,
                    "median_ms_per_file": median / count as f64,
                    "median_mib_per_s": set.bytes as f64 / 1048576.0 / (median / 1000.0),
                    "sha256": "PASS",
                })
            })
            .collect();
        Ok(json!({
            "schema": 1,
            "benchmark": "copy_upper_bound_p0",
            "shape": shape.name(),
            "files": count,
            "folders_below_root": set.folders.len(),
            "file_bytes": size,
            "total_bytes": set.bytes,
            "source_base": kit::redact(&source_base),
            "target_base": kit::redact(&base),
            "timing_scope": "engine call only (listing, folder creation and file copies); no journal; SHA-256 verification excluded",
            "folder_metadata": "stream_copy applies folder times/attributes; the CopyFile2 runs create folders with defaults",
            "settle_ms_before_each_run": kit::env_number("PROJECTPANE_COPY_BENCH_SETTLE_MS", 0),
            "results": results,
        }))
    })();
    match result {
        Ok(report) => println!("P0-JSON {report}"),
        Err(error) => {
            let target = target_fixture.keep();
            let source = source_fixture.keep();
            panic!("P0 upper bound failed: {error}; preserved fixtures: {source:?}, {target:?}");
        }
    }
}

/// `FILE_BASIC_INFO` of a path, opened for attributes only.
fn basic_of(path: &Path) -> Result<FILE_BASIC_INFO, String> {
    let file = open_attributes(path).map_err(|e| format!("open {:?}", e.raw_os_error()))?;
    let mut basic = FILE_BASIC_INFO::default();
    // SAFETY: borrowed live handle; initialized exclusive fixed-size output.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            (&raw mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    } == 0
    {
        return Err(format!("{:?}", io::Error::last_os_error().raw_os_error()));
    }
    Ok(basic)
}

fn basic_json(basic: &FILE_BASIC_INFO) -> Value {
    json!({
        "creation": basic.CreationTime,
        "last_write": basic.LastWriteTime,
        "last_access": basic.LastAccessTime,
        "change": basic.ChangeTime,
        "attributes": format!("{:#x}", basic.FileAttributes),
    })
}

/// Every stream `FindFirstStreamW` lists for `path`: `(name, size)`.
fn streams_of(path: &Path) -> Result<Vec<(String, i64)>, String> {
    let wide = long_path(path.to_str().ok_or("utf-8")?);
    let mut data = WIN32_FIND_STREAM_DATA::default();
    // SAFETY: NUL-terminated path living through the call; exclusive
    // fixed-size output; nothing retained.
    let handle = unsafe {
        FindFirstStreamW(
            wide.as_ptr(),
            FindStreamInfoStandard,
            (&raw mut data).cast(),
            0,
        )
    };
    if handle == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        return Err(format!(
            "FindFirstStreamW error {:?}",
            io::Error::last_os_error().raw_os_error()
        ));
    }
    let mut streams = Vec::new();
    let outcome = loop {
        let end = data
            .cStreamName
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(data.cStreamName.len());
        streams.push((
            String::from_utf16_lossy(&data.cStreamName[..end]),
            data.StreamSize,
        ));
        // SAFETY: live enumeration handle; exclusive fixed-size output.
        if unsafe { FindNextStreamW(handle, (&raw mut data).cast()) } == 0 {
            let error = io::Error::last_os_error();
            break if error.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) {
                Ok(streams)
            } else {
                Err(format!("FindNextStreamW error {:?}", error.raw_os_error()))
            };
        }
    };
    // SAFETY: closes the uniquely owned successful enumeration handle.
    unsafe { FindClose(handle) };
    outcome
}

/// `(file system name, has FILE_NAMED_STREAMS)` of the volume holding `path`.
fn volume_of(path: &Path) -> Value {
    let Ok(folder) = open_folder(path) else {
        return json!({"error": "open"});
    };
    let mut name = [0u16; 64];
    let mut flags = 0u32;
    // SAFETY: borrowed live handle; the flags and name outputs are initialized,
    // exclusively borrowed and passed with their exact sizes; others are null.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            folder.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut flags,
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    let end = name.iter().position(|&u| u == 0).unwrap_or(name.len());
    json!({
        "ok": ok != 0,
        "fs_name": String::from_utf16_lossy(&name[..end]),
        "named_streams": flags & 0x0004_0000 != 0,
    })
}

const ZONE: &[u8] = b"[ZoneTransfer]\r\nZoneId=3\r\n";
const UNICODE_STREAM: &str = "\u{d55c}\u{ae00}\u{c2a4}\u{d2b8}\u{b9bc}-\u{3b1}";

/// Writes one probe source: `body` bytes and the named streams, then fixed
/// times and attributes (last, since writing a stream changes the times).
fn probe_source(path: &Path, body: &[u8], streams: bool) -> io::Result<()> {
    fs::File::create_new(path)?.write_all(body)?;
    if streams {
        fs::write(format!("{}:Zone.Identifier", path.display()), ZONE)?;
        fs::write(
            format!("{}:{UNICODE_STREAM}", path.display()),
            vec![0x5A; 333],
        )?;
    }
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
        .share_mode(7)
        .open(path)?;
    let basic = FILE_BASIC_INFO {
        CreationTime: 132_000_000_000_000_000,
        LastAccessTime: 132_000_000_020_000_000,
        LastWriteTime: 132_000_000_010_000_000,
        ChangeTime: 0,
        FileAttributes: FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_ARCHIVE,
    };
    if !set_information(&file, FileBasicInfo, &basic) {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn stream_contents_match(source: &Path, target: &Path, streams: bool) -> Value {
    if !streams {
        return Value::Null;
    }
    let mut result = serde_json::Map::new();
    for name in ["Zone.Identifier", UNICODE_STREAM] {
        let read = |path: &Path| fs::read(format!("{}:{name}", path.display()));
        let value = match (read(source), read(target)) {
            (Ok(a), Ok(b)) => json!(a == b),
            (_, Err(error)) => json!(format!("target read error {:?}", error.raw_os_error())),
            (Err(error), _) => json!(format!("source read error {:?}", error.raw_os_error())),
        };
        result.insert(name.into(), value);
    }
    Value::Object(result)
}

fn same_basic(a: &FILE_BASIC_INFO, b: &FILE_BASIC_INFO) -> Value {
    json!({
        "creation": a.CreationTime == b.CreationTime,
        "last_write": a.LastWriteTime == b.LastWriteTime,
        "attributes": a.FileAttributes == b.FileAttributes,
    })
}

fn probe_target(source_dir: &Path, base: &Path) -> Result<Value, String> {
    let fixture = tempfile::Builder::new()
        .prefix("pp-p0-ads-target-")
        .tempdir_in(base)
        .map_err(|e| e.to_string())?;
    let (cf2_dir, sc_dir) = (fixture.path().join("cf2"), fixture.path().join("sc"));
    fs::create_dir(&cf2_dir).map_err(|e| e.to_string())?;
    fs::create_dir(&sc_dir).map_err(|e| e.to_string())?;
    let sc_destination = capture_source(sc_dir.to_str().ok_or("utf-8")?)
        .map_err(|e| format!("capture destination {:?}", e.code))?;
    let mut cases = Vec::new();
    for (name, streams) in [
        ("regular-with-streams.txt", true),
        ("empty-body-with-streams.txt", true),
        ("empty-no-streams.txt", false),
    ] {
        let source = source_dir.join(name);
        let source_basic = basic_of(&source)?;
        let captured = capture_source(source.to_str().ok_or("utf-8")?)
            .map_err(|e| format!("capture source {:?}", e.code))?;
        let source_streams = streams_of(&source)?;

        let cf2_target = cf2_dir.join(name);
        let copied = copy_file2(
            source.to_str().ok_or("utf-8")?,
            cf2_target.to_str().ok_or("utf-8")?,
            (captured.volume, captured.file_index),
        );
        let remains = cf2_target.exists();
        let cf2_basic = remains.then(|| basic_of(&cf2_target)).transpose()?;
        let cf2 = json!({
            "hresult": format!("{:#010x}", copied.hresult),
            "identity_checked": copied.checked,
            "identity_changed": copied.changed,
            "fail_closed_removed": copied.hresult >= 0 && !copied.checked,
            "target_remains": remains,
            "stream_started": copied.streams.iter().map(|(n, s)| json!({"stream": n, "size": s})).collect::<Vec<_>>(),
            "stream_started_count": copied.streams.len(),
            "callback_errors": copied.errors.iter().map(|(phase, n, hr)| json!({"phase": phase, "stream": n, "hresult": format!("{:#010x}", hr)})).collect::<Vec<_>>(),
            "target_streams": if remains { json!(streams_of(&cf2_target)) } else { Value::Null },
            "body_sha256_equal": if remains {
                json!(kit::sha256_file(&source).ok() == kit::sha256_file(&cf2_target).ok())
            } else { Value::Null },
            "named_stream_bytes_equal": if remains { stream_contents_match(&source, &cf2_target, streams) } else { Value::Null },
            "basic": cf2_basic.as_ref().map(basic_json),
            "same_as_source": cf2_basic.as_ref().map(|b| same_basic(b, &source_basic)),
        });

        let sc_result = copy_root(
            &captured,
            &sc_destination,
            None,
            false,
            &AtomicBool::new(false),
            |_: &[(&str, &str)]| Ok(()),
            |_| Ok(()),
        );
        let sc_target = sc_dir.join(name);
        let sc_basic = sc_target
            .exists()
            .then(|| basic_of(&sc_target))
            .transpose()?;
        let sc = json!({
            "result": match &sc_result { Ok(()) => "Ok".to_owned(), Err(e) => format!("{:?}", e.code) },
            "target_remains": sc_target.exists(),
            "target_streams": if sc_target.exists() { json!(streams_of(&sc_target)) } else { Value::Null },
            "basic": sc_basic.as_ref().map(basic_json),
            "same_as_source": sc_basic.as_ref().map(|b| same_basic(b, &source_basic)),
        });
        let cf2_vs_sc = match (&cf2_basic, &sc_basic) {
            (Some(a), Some(b)) => same_basic(a, b),
            _ => Value::Null,
        };
        cases.push(json!({
            "source": name,
            "source_streams": source_streams,
            "source_basic": basic_json(&source_basic),
            "copyfile2": cf2,
            "stream_copy": sc,
            "copyfile2_equals_stream_copy_apply_basic": cf2_vs_sc,
        }));
    }
    // What a directory listing shows next to the copies: a provider without
    // named streams may have taken `name:stream` as another file name.
    let entries = |dir: &Path| -> Value {
        match fs::read_dir(dir) {
            Ok(list) => {
                let mut names: Vec<String> = list
                    .filter_map(Result::ok)
                    .map(|entry| {
                        // Private-use characters (how a provider may map `:`) made visible.
                        entry
                            .file_name()
                            .to_string_lossy()
                            .chars()
                            .map(|c| match c {
                                '\u{e000}'..='\u{f8ff}' => format!("<U+{:04X}>", c as u32),
                                c => c.to_string(),
                            })
                            .collect::<String>()
                    })
                    .collect();
                names.sort();
                json!(names)
            }
            Err(error) => json!(format!("read_dir error {:?}", error.raw_os_error())),
        }
    };
    let record = json!({
        "target_base": kit::redact(base),
        "volume": volume_of(fixture.path()),
        "copyfile2_folder_entries": entries(&cf2_dir),
        "stream_copy_folder_entries": entries(&sc_dir),
        "cases": cases,
    });
    fixture.close().map_err(|e| format!("cleanup {e}"))?;
    Ok(record)
}

/// `CopyFile2` with exactly `COPY_FILE_FAIL_IF_EXISTS` against named streams.
/// Run by hand:
/// - `PROJECTPANE_PROBE_SOURCE_ROOT`: existing local NTFS base for the sources
/// - `PROJECTPANE_PROBE_TARGETS`: `;`-separated existing target bases
#[test]
#[ignore = "requires explicit PROJECTPANE_PROBE_* fixture roots"]
fn copyfile2_named_stream_p0_probe() {
    let source_base = kit::env_base("PROJECTPANE_PROBE_SOURCE_ROOT").expect("source root");
    let targets: Vec<PathBuf> = std::env::var("PROJECTPANE_PROBE_TARGETS")
        .expect("PROJECTPANE_PROBE_TARGETS")
        .split(';')
        .filter(|root| !root.is_empty())
        .map(PathBuf::from)
        .collect();
    let source_fixture = tempfile::Builder::new()
        .prefix("pp-p0-ads-source-")
        .tempdir_in(&source_base)
        .expect("source fixture");
    let source_dir = source_fixture.path();
    let body: Vec<u8> = (0..2000u32).map(|n| (n * 7 % 251) as u8).collect();
    probe_source(&source_dir.join("regular-with-streams.txt"), &body, true).unwrap();
    probe_source(&source_dir.join("empty-body-with-streams.txt"), &[], true).unwrap();
    probe_source(&source_dir.join("empty-no-streams.txt"), &[], false).unwrap();
    let records: Vec<Value> = targets
        .iter()
        .map(|base| {
            probe_target(source_dir, base)
                .unwrap_or_else(|error| json!({"target_base": kit::redact(base), "error": error}))
        })
        .collect();
    let report = json!({
        "schema": 1,
        "probe": "copyfile2_named_streams_p0",
        "flags": "COPY_FILE_FAIL_IF_EXISTS",
        "source_base": kit::redact(&source_base),
        "source_attributes_set": format!("{:#x}", FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_ARCHIVE),
        "unicode_stream_name": UNICODE_STREAM,
        "changed_state_hresult": format!("{CHANGED_STATE:#010x}"),
        "file_exists_hresult": format!("{FILE_EXISTS:#010x}"),
        "records": records,
    });
    println!("P0-JSON {report}");
}
