//! Volume profiles for the copy engine: what kind of volume a path sits on,
//! which volume it belongs to, how many files to copy at once and whether
//! CopyFile2 is safe for a source/destination pair.
use crate::domain::Fault;
use std::os::windows::io::AsRawHandle;
use std::{fs::File, fs::OpenOptions, io, mem::size_of, os::windows::fs::OpenOptionsExt};
use windows_sys::Win32::{
    Storage::FileSystem::{
        GetDriveTypeW, GetVolumeInformationByHandleW, GetVolumeInformationW, GetVolumePathNameW,
    },
    System::{
        IO::DeviceIoControl,
        Ioctl::{
            DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery,
            STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
            StorageDeviceSeekPenaltyProperty,
        },
    },
};

const DRIVE_FIXED: u32 = 3;
const BUS_TYPE_USB: i32 = 7;
/// Upper bound for a mount-root path: the extended-length path limit.
const ROOT_BUFFER_UNITS: usize = 32768;

/// The most files that are copied at once.
pub(super) const MAX_WORKERS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VolumeKind {
    LocalNtfs,
    Wsl,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct VolumeProfile {
    pub kind: VolumeKind,
    /// The volume serial; 0 on WSL, so never classify by it.
    pub serial: u32,
    /// `None` when the device could not be asked.
    pub seek_penalty: Option<bool>,
}

/// Identifies one mounted volume: the mount root (lowercased) plus the serial.
/// The serial alone is not unique (WSL reports 0 for every distro; a loopback
/// SMB share reports the serial of the drive it shares).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct VolumeKey {
    pub root: String,
    pub serial: u32,
}

impl VolumeKey {
    pub fn new(root: &str, serial: u32) -> Self {
        Self {
            root: root.to_lowercase(),
            serial,
        }
    }
}

pub(super) fn is_wsl_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.starts_with(r"\\wsl.localhost\") || lower.starts_with(r"\\wsl$\")
}

fn drive_letter(path: &str) -> Option<char> {
    let mut chars = path.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), Some(':')) if letter.is_ascii_alphabetic() => Some(letter),
        _ => None,
    }
}

/// The serial, the flags-free file system name of the volume the handle sits
/// on. Reads from the given handle, so a path that crosses a mount point
/// describes the volume that is actually opened.
fn volume_information(handle: &File) -> Result<(u32, String), Fault> {
    let mut serial = 0u32;
    let mut name = [0u16; 261];
    // SAFETY: FFI category 8: the handle is borrowed from a live File, the
    // serial and file system name outputs are initialized, exclusively borrowed
    // and passed with their exact sizes; the other outputs are null with zero
    // sizes; the call is synchronous and nothing is retained.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            handle.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            &raw mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    if ok == 0 {
        return Err(Fault::from(io::Error::last_os_error()));
    }
    let length = name
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(name.len());
    Ok((serial, String::from_utf16_lossy(&name[..length])))
}

fn drive_type(letter: char) -> u32 {
    let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain([0]).collect();
    // SAFETY: FFI category 8: the root is a live NUL-terminated wide string
    // that outlives the call; nothing is retained.
    unsafe { GetDriveTypeW(root.as_ptr()) }
}

/// The serial of the volume mounted at the drive letter's root, or `None`
/// when it cannot be read.
fn letter_serial(letter: char) -> Option<u32> {
    let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain([0]).collect();
    let mut serial = 0u32;
    // SAFETY: FFI category 8: the root is a live NUL-terminated wide string
    // and the serial output is an initialized, exclusively borrowed local; the
    // other outputs are null with zero sizes; nothing is retained.
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            &raw mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    };
    (ok != 0).then_some(serial)
}

/// Whether the drive letter names the volume the handle opened. A path can
/// cross a folder mount point (`C:\mnt\usb\x`): the handle then sits on the
/// mounted volume while the drive type, bus and seek penalty of the letter
/// describe another one. Unknown counts as a mismatch.
pub(super) fn letter_matches(handle_serial: u32, letter_serial: Option<u32>) -> bool {
    letter_serial == Some(handle_serial)
}

/// Opens `\\.\X:` with no access, so no administrator rights are needed.
fn open_device(letter: char) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(0)
        .share_mode(3)
        .open(format!(r"\\.\{letter}:"))
}

/// Asks a storage device for one property; `output` must be 8-byte aligned.
fn query_property(device: &File, property_id: i32, output: &mut [u64]) -> bool {
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: property_id,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut returned = 0u32;
    // SAFETY: FFI category 8: the handle is borrowed from a live File, the
    // query is an initialized structure passed with its exact size, the output
    // buffer is exclusively borrowed and passed with its exact byte size, and
    // the byte count is a live local; the call is synchronous and retains nothing.
    let ok = unsafe {
        DeviceIoControl(
            device.as_raw_handle(),
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const query).cast(),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            output.as_mut_ptr().cast(),
            std::mem::size_of_val(output) as u32,
            &raw mut returned,
            std::ptr::null_mut(),
        )
    };
    ok != 0
}

/// `Some(true)` for a rotating disk. `None` when the device cannot be asked.
fn seek_penalty(letter: char) -> Option<bool> {
    let device = open_device(letter).ok()?;
    let mut output = [0u64; 8];
    if !query_property(&device, StorageDeviceSeekPenaltyProperty, &mut output) {
        return None;
    }
    // SAFETY: FFI category 8: the buffer is 8-byte aligned, larger than the
    // descriptor, and the successful query filled it; the read is a copy.
    let descriptor = unsafe { *output.as_ptr().cast::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() };
    Some(descriptor.IncursSeekPenalty)
}

/// Whether the device sits on a USB bus. A device that cannot be asked counts
/// as USB: a volume whose bus is unknown is conservatively not `LocalNtfs`.
fn is_usb_or_unknown_bus(letter: char) -> bool {
    let Ok(device) = open_device(letter) else {
        return true;
    };
    let mut output = [0u64; 128];
    if !query_property(&device, StorageDeviceProperty, &mut output) {
        return true;
    }
    // SAFETY: FFI category 8: the buffer is 8-byte aligned, larger than the
    // descriptor header, and the successful query filled it; the read is a copy.
    let descriptor = unsafe { *output.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>() };
    descriptor.BusType == BUS_TYPE_USB
}

/// Classifies the volume that `handle` (opened from `path`) sits on.
pub(super) fn profile(path: &str, handle: &File) -> Result<VolumeProfile, Fault> {
    let (serial, file_system) = volume_information(handle)?;
    if is_wsl_path(path) {
        return Ok(VolumeProfile {
            kind: VolumeKind::Wsl,
            serial,
            seek_penalty: None,
        });
    }
    let Some(letter) = drive_letter(path) else {
        return Ok(VolumeProfile {
            kind: VolumeKind::Other,
            serial,
            seek_penalty: None,
        });
    };
    if !letter_matches(serial, letter_serial(letter)) {
        // The letter's device facts would describe a different volume, so
        // none of them may classify this one.
        return Ok(VolumeProfile {
            kind: VolumeKind::Other,
            serial,
            seek_penalty: None,
        });
    }
    let local_ntfs = drive_type(letter) == DRIVE_FIXED
        && file_system == "NTFS"
        && !is_usb_or_unknown_bus(letter);
    Ok(VolumeProfile {
        kind: if local_ntfs {
            VolumeKind::LocalNtfs
        } else {
            VolumeKind::Other
        },
        serial,
        seek_penalty: seek_penalty(letter),
    })
}

/// The extended-length form of a path: `\\?\C:\x` or `\\?\UNC\server\share\x`.
fn extended_form(path: &str) -> String {
    if path.starts_with(r"\\?\") {
        path.to_owned()
    } else if let Some(unc) = path.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{unc}")
    } else {
        format!(r"\\?\{path}")
    }
}

/// The inverse of `extended_form`.
fn plain_form(path: &str) -> String {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(plain) = path.strip_prefix(r"\\?\") {
        plain.to_owned()
    } else {
        path.to_owned()
    }
}

/// The key of the volume `path` sits on: its mount root plus the serial.
pub(super) fn volume_key(path: &str, serial: u32) -> Result<VolumeKey, Fault> {
    let extended: Vec<u16> = extended_form(path).encode_utf16().chain([0]).collect();
    let mut root = vec![0u16; ROOT_BUFFER_UNITS];
    // SAFETY: FFI category 8: the path is a live NUL-terminated wide string
    // that outlives the call, and the output buffer is exclusively borrowed and
    // passed with its exact length in UTF-16 units; nothing is retained.
    let ok = unsafe { GetVolumePathNameW(extended.as_ptr(), root.as_mut_ptr(), root.len() as u32) };
    if ok == 0 {
        return Err(Fault::from(io::Error::last_os_error()));
    }
    let length = root
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(root.len());
    let root = String::from_utf16_lossy(&root[..length]);
    Ok(VolumeKey::new(&plain_form(&root), serial))
}

/// How many files to copy at once for a volume pair; `None` means detection
/// failed. The first matching rule wins.
pub(super) fn workers(
    source: Option<&VolumeProfile>,
    destination: Option<&VolumeProfile>,
) -> usize {
    let (Some(source), Some(destination)) = (source, destination) else {
        return 1;
    };
    let sides = [source, destination];
    if sides.iter().any(|side| side.kind == VolumeKind::Other) {
        return 1;
    }
    // A rotating disk, or a local volume whose device could not be asked.
    if sides
        .iter()
        .any(|side| side.kind == VolumeKind::LocalNtfs && side.seek_penalty != Some(false))
    {
        return 1;
    }
    MAX_WORKERS
}

/// Whether CopyFile2 may copy between the pair. A 9P target (WSL) cannot store
/// alternate streams (CopyFile2 would leave each as a `name:stream` side
/// file), so it only gets CopyFile2 for a source without them. Apart from the
/// pair, `prepare_entry` keeps off CopyFile2 every entry whose streams the
/// destination cannot store; the byte loop copies it without them.
pub(super) fn use_copyfile2(
    source: &VolumeProfile,
    destination: &VolumeProfile,
    source_has_streams: bool,
) -> bool {
    use VolumeKind::{LocalNtfs, Wsl};
    match (source.kind, destination.kind) {
        (LocalNtfs, LocalNtfs) | (Wsl, LocalNtfs) => true,
        (LocalNtfs | Wsl, Wsl) => !source_has_streams,
        _ => false,
    }
}
