//! What a program or DLL says about itself.
use super::activation::wide;
use std::{ffi::OsStr, path::Path, ptr};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

pub(crate) struct VersionInfo(Vec<u8>);

impl VersionInfo {
    /// Nothing where the file has none or is not there.
    pub(crate) fn read(path: &Path) -> Option<Self> {
        let path = wide(path.as_os_str());
        // SAFETY: the path is NUL-terminated and the unused handle output may be null.
        let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), ptr::null_mut()) };
        if size == 0 {
            return None;
        }
        let mut information = vec![0u8; size as usize];
        // SAFETY: the path is NUL-terminated and the buffer holds the `size` bytes
        // passed with it.
        let read =
            unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, information.as_mut_ptr().cast()) };
        (read != 0).then_some(Self(information))
    }

    /// The text of this name, such as `ProductName`, in every language it may
    /// be written in. The one the file names comes first.
    pub(crate) fn texts(&self, name: &str) -> impl Iterator<Item = String> {
        let own = self
            .value(r"\VarFileInfo\Translation")
            .and_then(|units| Some((*units.first()?, *units.get(1)?)));
        // English in Unicode or Windows' code page, where the list is missing or wrong.
        let usual = [(0x0409, 0x04b0), (0x0409, 0x04e4), (0, 0x04b0)];
        let languages = own.into_iter().chain(usual);
        languages.filter_map(move |(language, code_page)| {
            let units = self.value(&format!(
                r"\StringFileInfo\{language:04x}{code_page:04x}\{name}"
            ))?;
            let end = units.iter().position(|&unit| unit == 0);
            let end = end.unwrap_or(units.len());
            Some(String::from_utf16_lossy(&units[..end]))
        })
    }

    /// The value at `block` as UTF-16 units, or as pairs of them for the
    /// translations.
    fn value(&self, block: &str) -> Option<Vec<u16>> {
        let block = wide(OsStr::new(block));
        let mut value = ptr::null_mut();
        let mut length = 0u32;
        // SAFETY: the buffer was filled by GetFileVersionInfoW, the block name
        // is NUL-terminated and both outputs outlive the call.
        let found = unsafe {
            VerQueryValueW(
                self.0.as_ptr().cast(),
                block.as_ptr(),
                &mut value,
                &mut length,
            )
        };
        let start = (value as usize).checked_sub(self.0.as_ptr() as usize)?;
        // A text's length is in units, that of the translations in bytes; the
        // slice ends with the information in either case.
        let bytes = self.0.get(start..)?;
        (found != 0 && length > 0).then(|| {
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .take(length as usize)
                .map(|unit| u16::from_le_bytes(*unit))
                .collect()
        })
    }
}
