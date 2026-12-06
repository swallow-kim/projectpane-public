//! P2: folders are listed by handle and children are opened relative to the
//! pinned parent, with an identity check instead of an ancestor walk.
use super::{
    capture_source,
    child_listing::{ListedChild, Listing, by_path_fallback, open_child},
    copy_root,
    phase_probe::{Phase, Session},
    stream_copy::E_FAIL,
};
use crate::domain::{
    FaultCode,
    operations::{ItemOutcome, ItemStatus, OperationSource},
};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::AtomicBool,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
};

/// A %TEMP% folder `parent` with its canonical identity.
struct Fixture {
    _root: tempfile::TempDir,
    parent: OperationSource,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("parent");
        fs::create_dir(&parent).unwrap();
        Self {
            parent: capture_source(parent.to_str().unwrap()).unwrap(),
            _root: root,
        }
    }
    fn child(&self, name: &str) -> PathBuf {
        Path::new(&self.parent.path).join(name)
    }
    /// A test-owned parent handle that shares everything, so the test can
    /// rename and create children under it.
    fn open(&self) -> File {
        OpenOptions::new()
            .access_mode(FILE_GENERIC_READ)
            .share_mode(7)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&self.parent.path)
            .unwrap()
    }
    fn list(&self, folder: &File) -> Vec<ListedChild> {
        let mut listing = Listing::new(&self.parent.path);
        let mut children = Vec::new();
        while let Some(child) = listing.next(folder) {
            children.push(child.unwrap());
        }
        children
    }
    fn listed(&self, folder: &File, name: &str) -> ListedChild {
        self.list(folder)
            .into_iter()
            .find(|child| child.name == name)
            .unwrap()
    }
    /// A junction child `link` to a sibling folder `real` holding `sentinel`.
    fn junction(&self) -> (PathBuf, PathBuf) {
        let real = self.child("real");
        fs::create_dir(&real).unwrap();
        fs::write(real.join("sentinel"), b"retain").unwrap();
        let link = self.child("link");
        let created = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(&real)
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(created.success());
        (link, real)
    }
    /// Copies `parent` into a fresh %TEMP% target, expecting an error.
    fn copy_failing(&self) -> FailedCopy {
        let target = tempfile::tempdir().unwrap();
        let destination = capture_source(target.path().to_str().unwrap()).unwrap();
        let mut outcomes = Vec::new();
        let error = copy_root(
            &self.parent,
            &destination,
            None,
            false,
            &AtomicBool::new(false),
            |_: &[(&str, &str)]| Ok(()),
            |item: ItemOutcome| {
                outcomes.push((item.source, item.destination, item.status, item.hresult));
                Ok(())
            },
        )
        .unwrap_err();
        FailedCopy {
            code: error.code,
            outcomes,
            copied: Path::new(&destination.path).join("parent"),
            _target: target,
        }
    }
}

/// A failed `copy_root`: its error, its outcomes as (source, destination,
/// status, HRESULT), and where `parent` was copied to.
struct FailedCopy {
    code: FaultCode,
    outcomes: Vec<(String, Option<String>, ItemStatus, i32)>,
    copied: PathBuf,
    _target: tempfile::TempDir,
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

#[test]
fn listing_returns_every_child_once_with_its_file_id() {
    let f = Fixture::new();
    for n in 0..3000 {
        fs::write(f.child(&format!("file-{n:04}.txt")), b"x").unwrap();
    }
    for name in ["folder-a", "folder-b"] {
        fs::create_dir(f.child(name)).unwrap();
    }
    let folder = f.open();
    let children = f.list(&folder);
    let names: HashSet<String> = children.iter().map(|child| child.name.clone()).collect();
    assert_eq!(names.len(), children.len(), "a child was listed twice");
    let expected: HashSet<String> = fs::read_dir(&f.parent.path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(expected.len(), 3002);
    assert_eq!(names, expected);
    for child in &children {
        let captured = capture_source(f.child(&child.name).to_str().unwrap()).unwrap();
        assert_eq!(child.file_id, captured.file_index, "{}", child.name);
        assert_eq!(
            child.attributes & FILE_ATTRIBUTE_DIRECTORY != 0,
            child.name.starts_with("folder-"),
            "{}",
            child.name
        );
    }
}

#[test]
fn open_child_rejects_a_swapped_child() {
    let f = Fixture::new();
    fs::write(f.child("a.txt"), b"original").unwrap();
    let folder = f.open();
    let listed = f.listed(&folder, "a.txt");
    fs::rename(f.child("a.txt"), f.child("a.old")).unwrap();
    fs::write(f.child("a.txt"), b"replacement").unwrap();
    assert_eq!(
        open_child(&folder, &f.parent, &listed).unwrap_err().code,
        FaultCode::StaleRequest
    );
}

#[test]
fn reparse_children_fail_like_capture_source() {
    let f = Fixture::new();
    let (link, real) = f.junction();
    let folder = f.open();
    let listed = f.listed(&folder, "link");
    let opened = open_child(&folder, &f.parent, &listed).unwrap_err().code;
    let captured = capture_source(link.to_str().unwrap()).unwrap_err().code;
    assert_eq!(opened, captured);
    assert_eq!(opened, FaultCode::UnsafeReparsePoint);
    assert_eq!(fs::read(real.join("sentinel")).unwrap(), b"retain");
}

/// The junction analog of the ignored symbolic-link test: the exact child is
/// reported and never followed.
#[test]
fn copy_root_reports_a_junction_child_without_following_it() {
    let f = Fixture::new();
    let (link, real) = f.junction();
    let run = f.copy_failing();
    assert_eq!(run.code, FaultCode::UnsafeReparsePoint);
    assert_eq!(run.outcomes.len(), 2);
    assert_eq!(run.outcomes[0].2, ItemStatus::Changed);
    assert_eq!(
        run.outcomes[1],
        (
            text(&link),
            Some(text(&run.copied.join("link"))),
            ItemStatus::Failed,
            E_FAIL
        )
    );
    assert!(!run.copied.join("link").exists());
    assert_eq!(fs::read(real.join("sentinel")).unwrap(), b"retain");
}

#[test]
fn zero_file_id_opens_by_path() {
    let f = Fixture::new();
    fs::write(f.child("a.txt"), b"bytes").unwrap();
    let folder = f.open();
    let child = ListedChild {
        name: "a.txt".to_owned(),
        file_id: 0,
        attributes: FILE_ATTRIBUTE_ARCHIVE,
        size: 5,
    };
    let (source, _pin) = open_child(&folder, &f.parent, &child).unwrap();
    assert_eq!(
        source,
        capture_source(f.child("a.txt").to_str().unwrap()).unwrap()
    );
}

/// Creates a child whose name Win32 path parsing would rewrite, through the
/// extended namespace.
fn write_raw(parent: &str, name: &[u16]) {
    let mut path: Vec<u16> = format!(r"\\?\{parent}\").encode_utf16().collect();
    path.extend_from_slice(name);
    fs::write(OsString::from_wide(&path), b"x").unwrap();
}

#[test]
fn listing_rejects_invalid_and_non_utf16_names() {
    let reserved: Vec<u16> = "aux.txt".encode_utf16().collect();
    let trailing_space: Vec<u16> = "a ".encode_utf16().collect();
    let lone_surrogate = [u16::from(b'a'), 0xd800];
    for name in [&reserved[..], &trailing_space, &lone_surrogate] {
        let f = Fixture::new();
        write_raw(&f.parent.path, name);
        let folder = f.open();
        let mut listing = Listing::new(&f.parent.path);
        assert_eq!(
            listing.next(&folder).unwrap().unwrap_err().code,
            FaultCode::InvalidPath,
            "{name:?}"
        );
        assert!(listing.next(&folder).is_none(), "an error ends the listing");
    }
}

#[test]
fn a_listing_error_reports_its_folder_as_unknown() {
    let f = Fixture::new();
    write_raw(
        &f.parent.path,
        &"aux.txt".encode_utf16().collect::<Vec<_>>(),
    );
    let run = f.copy_failing();
    assert_eq!(run.code, FaultCode::InvalidPath);
    let folder = |status, hresult| {
        (
            f.parent.path.clone(),
            Some(text(&run.copied)),
            status,
            hresult,
        )
    };
    // The folder was created, then its listing failed as `read_dir` used to.
    assert_eq!(
        run.outcomes,
        vec![
            folder(ItemStatus::Changed, 0),
            folder(ItemStatus::Unknown, E_FAIL)
        ]
    );
    assert!(run.copied.is_dir());
}

#[test]
fn listing_classes_fall_back_only_for_unsupported_errors() {
    for code in [1, 50, 87] {
        assert!(by_path_fallback(code), "{code}");
    }
    for code in [5, 2] {
        assert!(!by_path_fallback(code), "{code}");
    }
}

#[test]
fn ntfs_children_open_relative_to_the_pinned_parent() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let destination = root.path().join("destination");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&destination).unwrap();
    for n in 0..50 {
        fs::write(source.join(format!("{n}.txt")), b"bytes").unwrap();
    }
    let source = capture_source(source.to_str().unwrap()).unwrap();
    let destination = capture_source(destination.to_str().unwrap()).unwrap();
    let session = Session::start();
    copy_root(
        &source,
        &destination,
        None,
        false,
        &AtomicBool::new(false),
        |_: &[(&str, &str)]| Ok(()),
        |_| Ok(()),
    )
    .unwrap();
    let totals = session.finish();
    let calls = |phase: Phase| {
        totals
            .iter()
            .find(|total| total.phase == phase)
            .unwrap()
            .calls
    };
    assert_eq!(calls(Phase::CaptureChild), 0);
    // The root and its 50 children were all opened.
    assert!(calls(Phase::OpenSource) >= 51);
    assert_eq!(
        fs::read(Path::new(&destination.path).join("source").join("49.txt")).unwrap(),
        b"bytes"
    );
}
