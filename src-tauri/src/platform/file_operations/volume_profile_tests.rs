use super::volume_profile::*;
use std::{env, fs::File, fs::OpenOptions, os::windows::fs::OpenOptionsExt};

const FILE_READ_ATTRIBUTES: u32 = 0x80;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

fn profile_of(kind: VolumeKind, seek_penalty: Option<bool>) -> VolumeProfile {
    VolumeProfile {
        kind,
        serial: 1,
        seek_penalty,
    }
}

fn open_folder_handle(path: &str) -> File {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .unwrap()
}

#[test]
fn worker_table_first_match_wins() {
    use VolumeKind::*;
    let ssd = profile_of(LocalNtfs, Some(false));
    let hdd = profile_of(LocalNtfs, Some(true));
    let unknown_penalty = profile_of(LocalNtfs, None);
    let wsl = profile_of(Wsl, None);
    let other = profile_of(Other, None);
    let table = [
        (None, Some(ssd), 1),
        (Some(other), Some(ssd), 1),
        (Some(wsl), Some(other), 1),
        (Some(hdd), Some(ssd), 1),
        (Some(wsl), Some(hdd), 1),
        (Some(unknown_penalty), Some(ssd), 1),
        (Some(ssd), Some(ssd), MAX_WORKERS),
        (Some(wsl), Some(ssd), MAX_WORKERS),
        (Some(ssd), Some(wsl), MAX_WORKERS),
        (Some(wsl), Some(wsl), MAX_WORKERS),
    ];
    assert_eq!(MAX_WORKERS, 8);
    for (index, (source, destination, expected)) in table.iter().enumerate() {
        assert_eq!(
            workers(source.as_ref(), destination.as_ref()),
            *expected,
            "row {index}"
        );
    }
}

#[test]
fn copyfile2_table() {
    use VolumeKind::*;
    let ssd = profile_of(LocalNtfs, Some(false));
    let hdd = profile_of(LocalNtfs, Some(true));
    let wsl = profile_of(Wsl, None);
    let other = profile_of(Other, None);
    let table = [
        (ssd, ssd, true, true),
        (hdd, ssd, true, true),
        (wsl, ssd, false, true),
        (ssd, wsl, false, true),
        // A 9P target never gets CopyFile2 for a source that has streams.
        (ssd, wsl, true, false),
        (other, ssd, false, false),
        (ssd, other, false, false),
        (wsl, other, false, false),
    ];
    for (index, (source, destination, streams, expected)) in table.iter().enumerate() {
        assert_eq!(
            use_copyfile2(source, destination, *streams),
            *expected,
            "row {index}"
        );
    }
}

#[test]
fn volume_keys_separate_wsl_distros_and_loopback_shares() {
    assert_ne!(
        VolumeKey::new(r"\\wsl.localhost\Ubuntu\", 0),
        VolumeKey::new(r"\\wsl.localhost\Debian\", 0)
    );
    assert_ne!(
        VolumeKey::new(r"D:\", 7),
        VolumeKey::new(r"\\localhost\d$\", 7)
    );
    assert_eq!(VolumeKey::new(r"C:\", 1), VolumeKey::new(r"c:\", 1));
}

#[test]
fn volume_key_of_temp_is_its_drive_root() {
    let temp = tempfile::tempdir().unwrap();
    let canonical = std::fs::canonicalize(temp.path()).unwrap();
    let canonical = canonical.to_str().unwrap();
    let plain = canonical.strip_prefix(r"\\?\").unwrap_or(canonical);
    let key = volume_key(plain, 5).unwrap();
    assert_eq!(key.root, plain[..3].to_lowercase());
    assert_eq!(key.serial, 5);
}

#[test]
fn profile_of_temp_is_local_ntfs() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().to_str().unwrap();
    let handle = open_folder_handle(path);
    let profile = profile(path, &handle).unwrap();
    assert_eq!(profile.kind, VolumeKind::LocalNtfs);
}

#[test]
#[ignore = "needs PROJECTPANE_WSL_FIXTURE_PARENT; only opens a handle, never writes"]
fn profile_of_wsl_parent_is_wsl() {
    let parent = env::var("PROJECTPANE_WSL_FIXTURE_PARENT")
        .expect("set PROJECTPANE_WSL_FIXTURE_PARENT to a folder under \\wsl.localhost");
    let handle = open_folder_handle(&parent);
    let profile = profile(&parent, &handle).unwrap();
    assert_eq!(profile.kind, VolumeKind::Wsl);
}

#[test]
fn drive_letter_must_name_the_handles_volume() {
    assert!(letter_matches(5, Some(5)));
    assert!(!letter_matches(5, Some(6)));
    assert!(!letter_matches(5, None));
}
