//! What "This PC" lists: drives, the network locations the user added in File
//! Explorer, and WSL distributions. Listing reads only what Windows has
//! registered: it opens no drive, contacts no server and starts no WSL
//! distribution, so it answers at once even when a network drive is dead.
//! Display information only, never authorization for a file operation.
use serde::Serialize;
use std::{collections::BTreeSet, ffi::OsString, os::windows::ffi::OsStringExt, path::Path};
use windows_sys::Win32::{
    Foundation::ERROR_SUCCESS,
    Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    },
    System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey,
        RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    },
};

/// The most network locations and WSL distributions listed, each.
const MAX_GROUP: usize = 64;

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlaceKind {
    Fixed,
    Removable,
    Optical,
    Ram,
    /// A drive letter connected to a network share, connected now or not.
    NetworkDrive,
    /// A folder added with "Add a network location" in File Explorer.
    NetworkLocation,
    Wsl,
    Unknown,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    /// The folder the place opens, such as `C:\` or `\\server\share`.
    pub path: String,
    /// `C:` for a drive, otherwise the name the user or WSL gave it.
    pub name: String,
    pub kind: PlaceKind,
    /// The share a network drive letter is connected to, when Windows remembers it.
    pub target: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct PlaceDetails {
    pub label: Option<String>,
    pub free_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn text(buffer: &[u16]) -> String {
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    OsString::from_wide(&buffer[..end])
        .to_string_lossy()
        .into_owned()
}

/// Names of the subkeys of `path`, at most `limit`.
fn subkeys(root: HKEY, path: &str, limit: usize) -> Vec<String> {
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: `path` is NUL-terminated and outlives the call; `key` receives a
    // handle that is closed below on every path.
    if unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_READ, &mut key) } != ERROR_SUCCESS {
        return Vec::new();
    }
    let mut names = Vec::new();
    for index in 0..u32::try_from(limit).unwrap_or(u32::MAX) {
        let mut name = [0u16; 256];
        let mut length = 256u32;
        // SAFETY: the open key is valid; `name` holds `length` units and the
        // optional outputs are null.
        let status = unsafe {
            RegEnumKeyExW(
                key,
                index,
                name.as_mut_ptr(),
                &mut length,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            break;
        }
        names.push(text(&name[..length as usize]));
    }
    // SAFETY: `key` was opened above and is closed exactly once.
    unsafe { RegCloseKey(key) };
    names
}

/// A string value of the registry, or `None` when it is missing, not a string or over 1,024 units.
fn string_value(root: HKEY, path: &str, value: &str) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut bytes = u32::try_from(std::mem::size_of_val(&buffer)).ok()?;
    // SAFETY: both names are NUL-terminated and outlive the call; `buffer`
    // holds `bytes` bytes, and RRF_RT_REG_SZ makes the result NUL-terminated.
    let status = unsafe {
        RegGetValueW(
            root,
            wide(path).as_ptr(),
            wide(value).as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    (status == ERROR_SUCCESS)
        .then(|| text(&buffer))
        .filter(|value| !value.is_empty())
}

/// Drive letters of `mask` (bit 0 is A) with the kind `drive_type` reports for
/// each, then the letters of `remembered` network drives that are not connected.
fn drive_places(
    mask: u32,
    mut drive_type: impl FnMut(u8) -> u32,
    remembered: &[(u8, String)],
) -> Vec<Place> {
    let target = |letter: u8| {
        remembered
            .iter()
            .find(|(drive, _)| *drive == letter)
            .map(|(_, share)| share.clone())
    };
    let place = |letter: u8, kind: PlaceKind| Place {
        path: format!("{}:\\", letter as char),
        name: format!("{}:", letter as char),
        kind,
        target: if kind == PlaceKind::NetworkDrive {
            target(letter)
        } else {
            None
        },
    };
    let mut places = Vec::new();
    for letter in b'A'..=b'Z' {
        if mask & (1 << (letter - b'A')) != 0 {
            let kind = match drive_type(letter) {
                // DRIVE_NO_ROOT_DIR: the letter has no volume.
                1 => continue,
                2 => PlaceKind::Removable,
                3 => PlaceKind::Fixed,
                4 => PlaceKind::NetworkDrive,
                5 => PlaceKind::Optical,
                6 => PlaceKind::Ram,
                _ => PlaceKind::Unknown,
            };
            places.push(place(letter, kind));
        } else if target(letter).is_some() {
            places.push(place(letter, PlaceKind::NetworkDrive));
        }
    }
    places
}

/// Network drive letters Windows reconnects at sign-in, with their shares.
fn remembered_drives() -> Vec<(u8, String)> {
    subkeys(HKEY_CURRENT_USER, "Network", 26)
        .into_iter()
        .filter_map(|name| {
            let letter = match name.as_bytes() {
                [letter] if letter.is_ascii_alphabetic() => letter.to_ascii_uppercase(),
                _ => return None,
            };
            let share = string_value(HKEY_CURRENT_USER, &format!("Network\\{name}"), "RemotePath")?;
            Some((letter, share))
        })
        .collect()
}

/// `\\wsl.localhost` exists from Windows 11; `\\wsl$` works on every version with WSL.
fn wsl_host(build: Option<u32>) -> &'static str {
    if build.is_some_and(|build| build >= 22000) {
        "wsl.localhost"
    } else {
        "wsl$"
    }
}

/// A name usable as one component of a path Windows accepts.
fn plain_component(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.ends_with([' ', '.'])
        && !name
            .chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
}

fn wsl_places(host: &str, names: impl IntoIterator<Item = String>) -> Vec<Place> {
    let mut seen = BTreeSet::new();
    names
        .into_iter()
        .filter(|name| plain_component(name) && seen.insert(name.to_lowercase()))
        .take(MAX_GROUP)
        .map(|name| Place {
            path: format!("\\\\{host}\\{name}"),
            name,
            kind: PlaceKind::Wsl,
            target: None,
        })
        .collect()
}

fn wsl_distributions() -> Vec<String> {
    const LXSS: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Lxss";
    subkeys(HKEY_CURRENT_USER, LXSS, 256)
        .into_iter()
        .filter_map(|key| {
            string_value(
                HKEY_CURRENT_USER,
                &format!("{LXSS}\\{key}"),
                "DistributionName",
            )
        })
        .collect()
}

fn windows_build() -> Option<u32> {
    string_value(
        HKEY_LOCAL_MACHINE,
        "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion",
        "CurrentBuildNumber",
    )?
    .parse()
    .ok()
}

/// Whether `path` is a folder path this app can open: a drive path or a share.
fn openable(path: &str) -> bool {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b":\\";
    let share = path.strip_prefix("\\\\").is_some_and(|rest| {
        let mut parts = rest.split('\\');
        matches!((parts.next(), parts.next()), (Some(host), Some(share)) if !host.is_empty() && !share.is_empty() && host != "?" && host != ".")
    });
    (drive || share) && path.len() <= 32_768 && !path.contains('\0')
}

/// The folders under `folder` (File Explorer's "Network Shortcuts"): each
/// network location is a folder holding `target.lnk`; a plain `.lnk` file
/// counts as well. Locations without a folder path (FTP, web) are left out.
fn network_locations(folder: &Path, resolve: impl Fn(&Path) -> Option<String>) -> Vec<Place> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut places: Vec<Place> = entries
        .filter_map(Result::ok)
        .take(MAX_GROUP * 4)
        .filter_map(|entry| {
            let path = entry.path();
            let (link, name) = if entry.file_type().ok()?.is_dir() {
                (
                    path.join("target.lnk"),
                    path.file_name()?.to_str()?.to_owned(),
                )
            } else if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
            {
                let name = path.file_stem()?.to_str()?.to_owned();
                (path, name)
            } else {
                return None;
            };
            let target = resolve(&link)?;
            let target = target.trim_end_matches('\\').to_owned();
            let target = if target.len() == 2 {
                format!("{target}\\")
            } else {
                target
            };
            openable(&target).then_some(Place {
                path: target,
                name,
                kind: PlaceKind::NetworkLocation,
                target: None,
            })
        })
        .collect();
    places.sort_by_key(|place| place.name.to_lowercase());
    places.truncate(MAX_GROUP);
    places
}

/// The folder a shortcut points to, read from the shortcut file alone: the
/// target is not looked for, so an unreachable server costs nothing.
fn shortcut_target(link: &Path) -> Option<String> {
    use windows::{
        Win32::{
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED,
                CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, STGM_READ,
            },
            UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink},
        },
        core::{HSTRING, Interface},
    };
    if !link.is_file() {
        return None;
    }
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: pairs with the successful CoInitializeEx below.
            unsafe { CoUninitialize() };
        }
    }
    // SAFETY: COM is initialized for this call and released by the guard after
    // the objects below are dropped; the buffer outlives `GetPath`.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED | COINIT_DISABLE_OLE1DDE)
            .ok()
            .ok()?;
        let _apartment = Apartment;
        let shortcut: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        shortcut
            .cast::<IPersistFile>()
            .ok()?
            .Load(&HSTRING::from(link.as_os_str()), STGM_READ)
            .ok()?;
        let mut buffer = [0u16; 1024];
        shortcut
            .GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
        Some(text(&buffer)).filter(|path| !path.is_empty())
    }
}

/// Everything "This PC" lists: drives by letter, then network locations, then WSL.
pub fn list_places() -> Vec<Place> {
    // SAFETY: takes no arguments and returns a bit mask.
    let mask = unsafe { GetLogicalDrives() };
    let drive_type = |letter: u8| {
        let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
        // SAFETY: `root` is a NUL-terminated drive root that outlives the call;
        // the call reads the drive's registered type and opens nothing.
        unsafe { GetDriveTypeW(root.as_ptr()) }
    };
    let mut places = drive_places(mask, drive_type, &remembered_drives());
    if let Some(data) = std::env::var_os("APPDATA") {
        let folder = Path::new(&data).join("Microsoft\\Windows\\Network Shortcuts");
        places.extend(network_locations(&folder, shortcut_target));
    }
    places.extend(wsl_places(wsl_host(windows_build()), wsl_distributions()));
    places
}

/// The volume name and space of a drive root such as `C:\`. This asks the
/// drive itself, so a dead network drive can take long: call it off the UI
/// path and under a time limit. `None` for anything but a drive root.
pub fn place_details(path: &str) -> Option<PlaceDetails> {
    let bytes = path.as_bytes();
    if bytes.len() != 3 || !bytes[0].is_ascii_alphabetic() || &bytes[1..] != b":\\" {
        return None;
    }
    let root = wide(path);
    let mut label = [0u16; 261];
    // SAFETY: `root` is NUL-terminated; `label` holds the stated count and the
    // outputs that are not wanted are null with zero lengths.
    let named = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    } != 0;
    let (mut total, mut free) = (0u64, 0u64);
    // SAFETY: `root` is NUL-terminated and both outputs are live u64s.
    let sized =
        unsafe { GetDiskFreeSpaceExW(root.as_ptr(), std::ptr::null_mut(), &mut total, &mut free) }
            != 0;
    Some(PlaceDetails {
        label: named
            .then(|| text(&label))
            .filter(|label| !label.is_empty()),
        free_bytes: sized.then_some(free),
        total_bytes: sized.then_some(total),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drives_follow_the_mask_and_remembered_network_letters() {
        // A (no volume), C fixed, E optical, Z network and connected; Y remembered only.
        let mask = 1 | (1 << 2) | (1 << 4) | (1 << 25);
        let types = |letter: u8| match letter {
            b'A' => 1,
            b'C' => 3,
            b'E' => 5,
            b'Z' => 4,
            _ => 0,
        };
        let remembered = [
            (b'Y', "\\\\nas\\media".to_owned()),
            (b'Z', "\\\\nas\\work".to_owned()),
        ];
        let places = drive_places(mask, types, &remembered);
        let seen: Vec<_> = places
            .iter()
            .map(|place| (place.path.as_str(), place.kind, place.target.as_deref()))
            .collect();
        assert_eq!(
            seen,
            [
                ("C:\\", PlaceKind::Fixed, None),
                ("E:\\", PlaceKind::Optical, None),
                ("Y:\\", PlaceKind::NetworkDrive, Some("\\\\nas\\media")),
                ("Z:\\", PlaceKind::NetworkDrive, Some("\\\\nas\\work")),
            ]
        );
        assert_eq!(places[0].name, "C:");
    }

    #[test]
    fn wsl_places_use_the_host_of_the_windows_version_and_skip_odd_names() {
        assert_eq!(wsl_host(Some(19045)), "wsl$");
        assert_eq!(wsl_host(Some(22631)), "wsl.localhost");
        assert_eq!(wsl_host(None), "wsl$");
        let names = ["Ubuntu", "ubuntu", "bad\\name", "", "Debian"].map(str::to_owned);
        let places = wsl_places("wsl$", names);
        let paths: Vec<_> = places.iter().map(|place| place.path.as_str()).collect();
        assert_eq!(paths, ["\\\\wsl$\\Ubuntu", "\\\\wsl$\\Debian"]);
        assert!(places.iter().all(|place| place.kind == PlaceKind::Wsl));
    }

    #[test]
    fn network_locations_keep_folder_targets_and_drop_the_rest() {
        let root = tempfile::tempdir().unwrap();
        for name in ["Team share", "Web site", "Broken"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        std::fs::write(root.path().join("Plain.lnk"), b"").unwrap();
        std::fs::write(root.path().join("notes.txt"), b"").unwrap();
        let resolve = |link: &Path| {
            let parent = link.parent()?.file_name()?.to_str()?.to_owned();
            match parent.as_str() {
                "Team share" => Some("\\\\server\\team\\".to_owned()),
                "Web site" => Some("https://example.com/files".to_owned()),
                "Broken" => None,
                _ => Some("D:".to_owned()),
            }
        };
        let places = network_locations(root.path(), resolve);
        let seen: Vec<_> = places
            .iter()
            .map(|place| (place.name.as_str(), place.path.as_str()))
            .collect();
        assert_eq!(
            seen,
            [("Plain", "D:\\"), ("Team share", "\\\\server\\team")]
        );
        assert!(network_locations(&root.path().join("missing"), resolve).is_empty());
    }

    #[test]
    fn a_shortcut_file_gives_its_folder_without_looking_for_it() {
        use windows::{
            Win32::{
                System::Com::{
                    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                    CoUninitialize, IPersistFile,
                },
                UI::Shell::{IShellLinkW, ShellLink},
            },
            core::{HSTRING, Interface},
        };
        let root = tempfile::tempdir().unwrap();
        let link = root.path().join("target.lnk");
        // The folder is removed after the shortcut is written: reading the
        // shortcut must not need its target.
        let folder = root.path().join("gone");
        std::fs::create_dir(&folder).unwrap();
        let target = folder.to_str().unwrap();
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            {
                let shortcut: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                shortcut.SetPath(&HSTRING::from(target)).unwrap();
                shortcut
                    .cast::<IPersistFile>()
                    .unwrap()
                    .Save(&HSTRING::from(link.as_os_str()), true)
                    .unwrap();
            }
            CoUninitialize();
        }
        std::fs::remove_dir(&folder).unwrap();
        let started = std::time::Instant::now();
        assert_eq!(shortcut_target(&link).as_deref(), Some(target));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(shortcut_target(&root.path().join("none.lnk")), None);
    }

    #[test]
    fn details_exist_only_for_drive_roots() {
        assert_eq!(place_details("\\\\server\\share"), None);
        assert_eq!(place_details("C:\\Windows"), None);
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let details = place_details(&format!("{system}\\")).unwrap();
        assert!(details.total_bytes.is_some_and(|total| total > 0));
        assert!(details.free_bytes <= details.total_bytes);
    }

    #[test]
    fn the_live_list_starts_with_the_system_drive_among_the_drives() {
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let places = list_places();
        assert!(
            places
                .iter()
                .any(|place| place.path == format!("{system}\\"))
        );
    }
}
