//! Windows' small icon and type name for a file extension or for folders.
//! The Shell answers as if an item of that type existed, so nothing is read
//! from disk and no path ever reaches this module.
use super::OleApartment;
use crate::domain::{Fault, FaultCode};
use serde::Serialize;
use std::{
    mem::size_of,
    sync::{Mutex, PoisonError},
    time::Duration,
};
use windows::Win32::{
    Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC,
    },
    UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO},
};
use windows_sys::Win32::{
    Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL},
    UI::Shell::{
        SHFILEINFOW, SHGFI_ICON, SHGFI_SMALLICON, SHGFI_TYPENAME, SHGFI_USEFILEATTRIBUTES,
        SHGetFileInfoW,
    },
};

/// The most keys one request may carry.
pub const MAX_ICON_KEYS: usize = 64;
/// The longest extension a key may name, after its dot.
const MAX_EXTENSION: usize = 32;
/// The key for folders. Every other key is a lower-case `.ext`.
const FOLDER_KEY: &str = "folder";
/// No small icon is larger than this at any display scale.
const MAX_ICON_SIDE: i32 = 256;
/// The Shell builds its icon lists on first use, and a call that races the
/// build gets the type name without an icon. Requests from this module take
/// turns, and a batch asks again for a missing icon up to this many times in
/// all, in case another part of the process was the one building the lists.
const ICON_RETRIES: u32 = 4;
const ICON_RETRY_WAIT: Duration = Duration::from_millis(25);
static SHELL_ICONS: Mutex<()> = Mutex::new(());

/// One file type's small icon as straight-alpha RGBA rows, top row first.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileIcon {
    pub key: String,
    pub type_name: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Accepts at most 64 keys, each `folder` or a dot and 1-32 of `[a-z0-9._-]`.
pub fn validate_keys(keys: &[String]) -> Result<(), Fault> {
    if keys.len() > MAX_ICON_KEYS || !keys.iter().all(|key| valid_key(key)) {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    Ok(())
}

fn valid_key(key: &str) -> bool {
    key == FOLDER_KEY
        || key.strip_prefix('.').is_some_and(|extension| {
            (1..=MAX_EXTENSION).contains(&extension.len())
                && extension
                    .bytes()
                    .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
        })
}

/// The icon and type name of each key. A key Windows cannot draw is left out.
pub fn file_icons(keys: &[String]) -> Result<Vec<FileIcon>, Fault> {
    validate_keys(keys)?;
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let _turn = SHELL_ICONS.lock().unwrap_or_else(PoisonError::into_inner);
    // The Shell needs COM on the calling thread.
    let _ole = OleApartment::new()?;
    let mut retries = ICON_RETRIES;
    let mut icons = Vec::with_capacity(keys.len());
    for key in keys {
        let mut lookup = file_icon(key);
        while matches!(lookup, Lookup::NoIconYet) && retries > 0 {
            retries -= 1;
            std::thread::sleep(ICON_RETRY_WAIT);
            lookup = file_icon(key);
        }
        if let Lookup::Drawn(icon) = lookup {
            icons.push(icon);
        }
    }
    Ok(icons)
}

enum Lookup {
    Drawn(FileIcon),
    /// The type is known but the icon lists were still being built.
    NoIconYet,
    Failed,
}

fn file_icon(key: &str) -> Lookup {
    let attributes = if key == FOLDER_KEY {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    let name: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
    let mut info = SHFILEINFOW::default();
    // SAFETY: `name` is NUL-terminated and outlives the call, and `info` is a
    // writable SHFILEINFOW of the size passed. SHGFI_USEFILEATTRIBUTES makes the
    // Shell answer from the name and attributes alone, without the disk.
    let found = unsafe {
        SHGetFileInfoW(
            name.as_ptr(),
            attributes,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_SMALLICON | SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES,
        )
    };
    // The caller owns any icon handed back, found or not.
    let icon = OwnedIcon(HICON(info.hIcon));
    if found == 0 {
        return Lookup::Failed;
    }
    if icon.0.is_invalid() {
        return Lookup::NoIconYet;
    }
    match icon_rgba(icon.0) {
        Ok((width, height, rgba)) => Lookup::Drawn(FileIcon {
            key: key.to_owned(),
            type_name: wide_text(&info.szTypeName),
            width,
            height,
            rgba,
        }),
        Err(_) => Lookup::Failed,
    }
}

fn wide_text(text: &[u16]) -> String {
    let end = text
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

/// Reads an icon's colour bitmap as RGBA. An icon without an alpha channel
/// takes its transparency from the mask.
fn icon_rgba(icon: HICON) -> Result<(u32, u32, Vec<u8>), Fault> {
    let failed = || Fault::new(FaultCode::IoError);
    let mut info = ICONINFO::default();
    // SAFETY: `icon` is a live icon handle owned by the caller and `info` is a
    // writable ICONINFO.
    unsafe { GetIconInfo(icon, &mut info) }.map_err(|_| failed())?;
    // GetIconInfo creates both bitmaps for the caller; the guards delete them.
    let mask = OwnedBitmap(info.hbmMask);
    let color = OwnedBitmap(info.hbmColor);
    if color.0.is_invalid() {
        return Err(failed());
    }
    let mut bitmap = BITMAP::default();
    // SAFETY: `color.0` is a bitmap handle and `bitmap` is a writable BITMAP of
    // the size passed.
    let written = unsafe {
        GetObjectW(
            color.0.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut bitmap).cast()),
        )
    };
    let (width, height) = (bitmap.bmWidth, bitmap.bmHeight);
    if written == 0
        || !(1..=MAX_ICON_SIDE).contains(&width)
        || !(1..=MAX_ICON_SIDE).contains(&height)
    {
        return Err(failed());
    }
    let dc = MemoryDc::new()?;
    let mut pixels = dib_pixels(dc.0, color.0, width, height)?;
    if pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) {
        if mask.0.is_invalid() {
            return Err(failed());
        }
        // A clear mask bit (black) is a pixel that shows.
        let shape = dib_pixels(dc.0, mask.0, width, height)?;
        for (pixel, bit) in pixels
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(shape.as_chunks::<4>().0)
        {
            pixel[3] = if bit[..3] == [0, 0, 0] { u8::MAX } else { 0 };
        }
    }
    // GDI rows are BGRA.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok((width as u32, height as u32, pixels))
}

/// Copies a bitmap out as top-down 32-bit rows.
fn dib_pixels(dc: HDC, bitmap: HBITMAP, width: i32, height: i32) -> Result<Vec<u8>, Fault> {
    let mut format = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative: the first row is the top one.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0_u8; width as usize * height as usize * 4];
    // SAFETY: `pixels` holds exactly the `height` rows of `width` 32-bit pixels
    // that `format` describes, so GDI writes inside it; 32-bit BI_RGB output has
    // no colour table to overflow `format`. The icon's bitmaps are not selected
    // into any DC.
    let lines = unsafe {
        GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut format,
            DIB_RGB_COLORS,
        )
    };
    if lines != height {
        return Err(Fault::new(FaultCode::IoError));
    }
    Ok(pixels)
}

struct OwnedIcon(HICON);
impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the icon was created for its owner (by SHGetFileInfoW,
            // or CreateIconIndirect in a test), which destroys it exactly
            // once, here.
            let _ = unsafe { DestroyIcon(self.0) };
        }
    }
}

struct OwnedBitmap(HBITMAP);
impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the bitmap was created for its owner (by GetIconInfo,
            // or CreateBitmap in a test), which deletes it exactly once, here;
            // it is not selected into any DC.
            let _ = unsafe { DeleteObject(self.0.into()) };
        }
    }
}

struct MemoryDc(HDC);
impl MemoryDc {
    fn new() -> Result<Self, Fault> {
        // SAFETY: creates a memory DC compatible with the screen; the guard
        // deletes it.
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            return Err(Fault::new(FaultCode::IoError));
        }
        Ok(Self(dc))
    }
}
impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: the DC came from CreateCompatibleDC above, has nothing
        // selected into it, and is deleted exactly once, here.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn assert_drawn(icon: &FileIcon) {
        assert!(icon.width > 0 && icon.height > 0);
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
        assert!(
            icon.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[3] != 0),
            "every pixel is transparent"
        );
        assert!(!icon.type_name.is_empty());
    }

    #[test]
    fn txt_icon_has_pixels() {
        let icons = file_icons(&keys(&[".txt"])).unwrap();
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].key, ".txt");
        assert_drawn(&icons[0]);
    }

    #[test]
    fn folder_key_is_supported() {
        let icons = file_icons(&keys(&["folder"])).unwrap();
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].key, "folder");
        assert_drawn(&icons[0]);
    }

    #[test]
    fn bad_keys_are_rejected() {
        let long = format!(".{}", "a".repeat(33));
        for bad in [
            "../x", "", ".", "txt", ".TXT", ".a b", ".한글", "folder2", ".txt\0", &long,
        ] {
            assert_eq!(
                file_icons(&keys(&[bad])).unwrap_err().code,
                FaultCode::InvalidRequest,
                "{bad:?}"
            );
        }
        // One bad key fails the whole request.
        assert_eq!(
            file_icons(&keys(&[".txt", "../x"])).unwrap_err().code,
            FaultCode::InvalidRequest
        );
        let many: Vec<String> = (0..65).map(|index| format!(".e{index}")).collect();
        assert_eq!(
            file_icons(&many).unwrap_err().code,
            FaultCode::InvalidRequest
        );
        // The limits themselves are allowed.
        assert!(file_icons(&many[..64]).is_ok());
        assert!(file_icons(&[format!(".{}", "a".repeat(32))]).is_ok());
        assert!(file_icons(&keys(&[".tar-gz_1.x"])).is_ok());
    }

    #[test]
    fn the_wire_shape_is_camel_case() {
        let icon = FileIcon {
            key: ".txt".into(),
            type_name: "Text Document".into(),
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 4],
        };
        assert_eq!(
            serde_json::to_value(&icon).unwrap(),
            serde_json::json!({ "key": ".txt", "typeName": "Text Document", "width": 1, "height": 1, "rgba": [1, 2, 3, 4] })
        );
    }

    #[test]
    fn requests_at_the_same_time_all_get_icons() {
        // The Shell fills its icon lists on first use. Run alone, in a fresh
        // test process, these requests start while that is still under way.
        let start = std::sync::Arc::new(std::sync::Barrier::new(4));
        let threads: Vec<_> = (0..4)
            .map(|thread| {
                let start = std::sync::Arc::clone(&start);
                std::thread::spawn(move || {
                    let keys: Vec<String> = match thread {
                        0 => keys(&[".txt"]),
                        1 => keys(&["folder"]),
                        _ => (0..64).map(|index| format!(".t{thread}x{index}")).collect(),
                    };
                    start.wait();
                    let icons = file_icons(&keys).unwrap();
                    let drawn: Vec<&str> = icons.iter().map(|icon| icon.key.as_str()).collect();
                    let missing: Vec<&String> = keys
                        .iter()
                        .filter(|key| !drawn.contains(&key.as_str()))
                        .collect();
                    assert!(missing.is_empty(), "no icon for {missing:?}");
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
    }

    #[test]
    fn an_icon_missed_while_another_caller_builds_the_lists_is_asked_again() {
        // Other Shell users in the process do not take turns with this module.
        let start = std::sync::Arc::new(std::sync::Barrier::new(3));
        let others: Vec<_> = (0..2)
            .map(|other| {
                let start = std::sync::Arc::clone(&start);
                std::thread::spawn(move || {
                    let _ole = OleApartment::new().unwrap();
                    let name: Vec<u16> = format!(".other{other}")
                        .encode_utf16()
                        .chain(Some(0))
                        .collect();
                    let mut info = SHFILEINFOW::default();
                    start.wait();
                    // SAFETY: as in `file_icon`; the guard destroys the icon.
                    unsafe {
                        SHGetFileInfoW(
                            name.as_ptr(),
                            FILE_ATTRIBUTE_NORMAL,
                            &mut info,
                            size_of::<SHFILEINFOW>() as u32,
                            SHGFI_ICON | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES,
                        )
                    };
                    drop(OwnedIcon(HICON(info.hIcon)));
                })
            })
            .collect();
        start.wait();
        let icons = file_icons(&keys(&[".txt"])).unwrap();
        for other in others {
            other.join().unwrap();
        }
        assert_eq!(icons.len(), 1);
        assert_drawn(&icons[0]);
    }

    #[test]
    fn an_icon_without_alpha_takes_its_shape_from_the_mask() {
        use windows::{
            Win32::{Graphics::Gdi::CreateBitmap, UI::WindowsAndMessaging::CreateIconIndirect},
            core::BOOL,
        };
        // Two BGRA pixels, both with alpha 0.
        let color_bits: [u8; 8] = [10, 20, 30, 0, 40, 50, 60, 0];
        // Monochrome rows are padded to 16 bits: the first pixel shows, the second does not.
        let mask_bits: [u8; 2] = [0b0100_0000, 0];
        // SAFETY: each buffer holds the one row the bitmap's size and depth describe.
        let color =
            OwnedBitmap(unsafe { CreateBitmap(2, 1, 1, 32, Some(color_bits.as_ptr().cast())) });
        // SAFETY: as above.
        let mask =
            OwnedBitmap(unsafe { CreateBitmap(2, 1, 1, 1, Some(mask_bits.as_ptr().cast())) });
        assert!(!color.0.is_invalid() && !mask.0.is_invalid());
        let info = ICONINFO {
            fIcon: BOOL(1),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask.0,
            hbmColor: color.0,
        };
        // SAFETY: both bitmaps are live; the icon keeps its own copies.
        let icon = OwnedIcon(unsafe { CreateIconIndirect(&info) }.unwrap());
        let (width, height, rgba) = icon_rgba(icon.0).unwrap();
        assert_eq!((width, height), (2, 1));
        assert_eq!(rgba, [30, 20, 10, 255, 60, 50, 40, 0]);
    }
}
