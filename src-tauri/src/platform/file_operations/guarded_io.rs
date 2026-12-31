//! Native no-reparse handles. New children are created relative to a pinned
//! directory handle, with FILE_CREATE (never replace an existing name).
use super::{capture_source, identity::recheck};
use crate::domain::{EntryKind, Fault, FaultCode, operations::*};
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    mem::size_of,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::Path,
};
use windows_sys::{
    Wdk::{Foundation::OBJECT_ATTRIBUTES, Storage::FileSystem::*},
    Win32::{
        Foundation::{NTSTATUS, OBJ_CASE_INSENSITIVE, STATUS_PENDING, UNICODE_STRING},
        Storage::FileSystem::*,
        System::{
            IO::IO_STATUS_BLOCK,
            Threading::{INFINITE, WaitForSingleObject},
        },
    },
};

pub(super) fn info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION, Fault> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: borrowed live handle, initialized exclusive output.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Fault::new(FaultCode::UnsafeReparsePoint));
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_ENCRYPTED != 0 {
        return Err(Fault::new(FaultCode::UnsupportedProvider));
    }
    Ok(info)
}
pub(super) fn open(source: &OperationSource, delete: bool) -> Result<File, Fault> {
    let access = FILE_GENERIC_READ | if delete { DELETE } else { 0 };
    // Deny directory metadata/reparse mutations as well as file byte changes.
    // Creating children relative to our live directory handle stays possible.
    let sharing = FILE_SHARE_READ;
    let file = OpenOptions::new()
        .access_mode(access)
        .share_mode(sharing)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&source.path)
        .map_err(Fault::from)?;
    let value = info(&file)?;
    if value.dwVolumeSerialNumber != source.volume
        || (u64::from(value.nFileIndexHigh) << 32 | u64::from(value.nFileIndexLow))
            != source.file_index
        || (value.dwFileAttributes & 0x10 != 0) != (source.kind == EntryKind::Folder)
    {
        return Err(Fault::new(FaultCode::StaleRequest));
    }
    recheck(source)?;
    Ok(file)
}
pub(super) fn ancestors(paths: &[&Path], skip: &HashSet<String>) -> Result<Vec<File>, Fault> {
    let mut seen = skip.clone();
    let mut files = Vec::new();
    for path in paths {
        for ancestor in path.ancestors() {
            let text = ancestor
                .to_str()
                .ok_or_else(|| Fault::new(FaultCode::InvalidPath))?;
            if !seen.insert(text.to_lowercase()) {
                continue;
            }
            if seen.len() > 8192 {
                return Err(Fault::new(FaultCode::ResourceLimit));
            }
            let source = capture_source(text)?;
            files.push(open(&source, false)?);
        }
    }
    Ok(files)
}
pub(super) fn create(parent: &File, name: &str, folder: bool) -> Result<File, Fault> {
    validate_leaf_name(name)?;
    create_named(parent, &name.encode_utf16().collect::<Vec<_>>(), folder)
}

/// Makes a file that can be renamed and removed by its handle. While that is
/// open others can only read the file.
pub(super) fn create_movable(parent: &File, name: &str) -> Result<File, Fault> {
    validate_leaf_name(name)?;
    relative(
        parent,
        &name.encode_utf16().collect::<Vec<_>>(),
        FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | DELETE,
        FILE_SHARE_READ,
        FILE_CREATE,
        FILE_NON_DIRECTORY_FILE,
        status_fault,
    )
}

/// Gives `file`, which is open with DELETE access, the name `name` in the open
/// folder `parent` on the same volume. Returns the NTSTATUS of a failure.
///
/// `name` must be a single validated leaf.
pub(super) fn rename(file: &File, parent: &File, name: &[u16]) -> Result<(), NTSTATUS> {
    let length = size_of::<FILE_RENAME_INFORMATION>() + name.len() * 2;
    let mut storage = vec![0u64; length.div_ceil(8)];
    let pointer = storage.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
    let mut io = IO_STATUS_BLOCK::default();
    // SAFETY: aligned initialized buffer and UTF-16 tail; live synchronous handles.
    // Zero ReplaceIfExists gives atomic no-clobber. RootDirectory + one leaf cannot
    // follow a replacement target path. Rename cannot cross a volume; no fallback.
    let status = unsafe {
        (*pointer).RootDirectory = parent.as_raw_handle();
        (*pointer).FileNameLength = (name.len() * 2) as u32;
        std::ptr::copy_nonoverlapping(name.as_ptr(), (*pointer).FileName.as_mut_ptr(), name.len());
        let status = NtSetInformationFile(
            file.as_raw_handle(),
            &mut io,
            pointer.cast(),
            length as u32,
            FileRenameInformation,
        );
        if status == STATUS_PENDING {
            WaitForSingleObject(file.as_raw_handle(), INFINITE);
            io.Anonymous.Status
        } else {
            status
        }
    };
    match status {
        0 => Ok(()),
        status => Err(status),
    }
}

/// Permit exactly one named $DATA stream, never a relative/absolute path.
pub(super) fn validate_stream_name(name: &[u16]) -> Result<(), Fault> {
    const SUFFIX: &[u16] = &[58, 36, 68, 65, 84, 65]; // :$DATA
    if name.len() <= SUFFIX.len() + 1
        || name[0] != 58
        || !name.ends_with(SUFFIX)
        || name[1..name.len() - SUFFIX.len()]
            .iter()
            .any(|c| matches!(*c, 0 | 47 | 58 | 92))
    {
        return Err(Fault::new(FaultCode::InvalidPath));
    }
    Ok(())
}

/// FILE_CREATE refuses a stream introduced by another writer. Relative parent
/// resolution and the primary deny-delete handle bind the owned basename.
pub(super) fn create_stream(
    parent: &File,
    primary: &File,
    leaf: &str,
    stream: &[u16],
) -> Result<File, Fault> {
    validate_leaf_name(leaf)?;
    validate_stream_name(stream)?;
    let expected = info(primary)?;
    let name: Vec<u16> = leaf.encode_utf16().chain(stream.iter().copied()).collect();
    let created = create_named(parent, &name, false)?;
    let actual = info(&created)?;
    if actual.dwVolumeSerialNumber != expected.dwVolumeSerialNumber
        || actual.nFileIndexHigh != expected.nFileIndexHigh
        || actual.nFileIndexLow != expected.nFileIndexLow
    {
        return Err(Fault::new(FaultCode::StaleRequest));
    }
    Ok(created)
}

fn create_named(parent: &File, name: &[u16], folder: bool) -> Result<File, Fault> {
    // FILE_CREATE atomically refuses existing entries.
    relative(
        parent,
        name,
        FILE_GENERIC_READ | FILE_WRITE_ATTRIBUTES | if folder { 0 } else { FILE_GENERIC_WRITE },
        FILE_SHARE_READ,
        FILE_CREATE,
        if folder {
            FILE_DIRECTORY_FILE
        } else {
            FILE_NON_DIRECTORY_FILE
        },
        status_fault,
    )
}

/// Opens the existing entry `name` directly under `parent`, never following a
/// reparse point. `SYNCHRONIZE` is always added: NtCreateFile refuses
/// synchronous I/O without it.
///
/// `name` must be a single validated leaf. `FILE_OPEN_REPARSE_POINT` protects
/// only the final path component: a `\` or `/` would make NtCreateFile resolve
/// intermediate components and follow their reparse points, a `:` would open
/// an alternate data stream, and an empty name would open `parent` itself. Such
/// a name fails with `InvalidPath` before NtCreateFile is called.
pub(super) fn open_named(
    parent: &File,
    name: &[u16],
    access: u32,
    share: u32,
) -> Result<File, Fault> {
    // `\`, `/` and `:`.
    if name.is_empty() || name.iter().any(|unit| matches!(*unit, 92 | 47 | 58)) {
        return Err(Fault::new(FaultCode::InvalidPath));
    }
    relative(
        parent,
        name,
        access | SYNCHRONIZE,
        share,
        FILE_OPEN,
        FILE_OPEN_FOR_BACKUP_INTENT,
        |status| match status {
            // STATUS_OBJECT_NAME_NOT_FOUND, STATUS_OBJECT_PATH_NOT_FOUND
            0xc0000034 | 0xc000003a => Fault::new(FaultCode::NotFound),
            status => status_fault(status),
        },
    )
}

pub(super) fn status_fault(status: u32) -> Fault {
    Fault::new(match status {
        0xc0000035 => FaultCode::DestinationExists,
        0xc00000bb | 0xc0000010 | 0xc0000002 => FaultCode::UnsupportedProvider,
        0xc0000022 => FaultCode::AccessDenied,
        _ => FaultCode::IoError,
    })
}

/// One synchronous NtCreateFile of `name` relative to `parent` that never
/// follows a reparse point. `fault` maps a failing NTSTATUS.
fn relative(
    parent: &File,
    name: &[u16],
    access: u32,
    share: u32,
    disposition: u32,
    options: u32,
    fault: impl FnOnce(u32) -> Fault,
) -> Result<File, Fault> {
    if name.len() > 32767 {
        return Err(Fault::new(FaultCode::ResourceLimit));
    }
    let mut name = name.to_vec();
    let text = UNICODE_STRING {
        Length: (name.len() * 2) as u16,
        MaximumLength: (name.len() * 2) as u16,
        Buffer: name.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &text,
        Attributes: OBJ_CASE_INSENSITIVE,
        ..Default::default()
    };
    let mut io = IO_STATUS_BLOCK::default();
    let mut handle = std::ptr::null_mut();
    // SAFETY: synchronous call; the borrowed parent handle, the owned UTF-16
    // name buffer (at most 32767 units, so its byte length fits u16), `text` and
    // `attributes` all outlive it and nothing retains them. Resolution starts at
    // the parent, and FILE_OPEN_REPARSE_POINT never follows a reparse point.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &attributes,
            &mut io,
            std::ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            share,
            disposition,
            FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT | options,
            std::ptr::null(),
            0,
        )
    };
    if status < 0 {
        return Err(fault(status as u32));
    }
    // SAFETY: successful NtCreateFile transfers one unique owned handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}
