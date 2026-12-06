//! P2: folders are listed by handle and children are opened relative to the
//! pinned parent, with an identity check instead of an ancestor walk.
use super::{
    capture_source,
    child_listing::{FAIL_FIRST_QUERY, ListedChild, Listing, by_path_fallback, open_child},
    copy_root,
    phase_probe::{Phase, Session},
    stream_copy::E_FAIL,
};
use crate::domain::{
    Fault, FaultCode,
    operations::{ItemOutcome, ItemStatus, OperationSource},
};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs::{self, File, OpenOptions},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, atomic::AtomicBool},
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
    /// Copies `parent` into a fresh %TEMP% target, logging every intent slice
    /// and outcome in order.
    fn copy(&self) -> Run {
        let target = tempfile::tempdir().unwrap();
        let destination = capture_source(target.path().to_str().unwrap()).unwrap();
        let events = Mutex::new(Vec::new());
        let result = copy_root(
            &self.parent,
            &destination,
            None,
            false,
            &AtomicBool::new(false),
            |slice: &[(&str, &str)]| {
                let pairs = slice
                    .iter()
                    .map(|&(source, target)| (source.to_owned(), target.to_owned()))
                    .collect();
                events.lock().unwrap().push(Event::Intents(pairs));
                Ok(())
            },
            |item: ItemOutcome| {
                events.lock().unwrap().push(Event::Outcome((
                    item.source,
                    item.destination,
                    item.status,
                    item.hresult,
                )));
                Ok(())
            },
        );
        Run {
            result,
            events: events.into_inner().unwrap(),
            copied: Path::new(&destination.path).join("parent"),
            _target: target,
        }
    }
}

/// An outcome as (source, destination, status, HRESULT).
type Reported = (String, Option<String>, ItemStatus, i32);

enum Event {
    Intents(Vec<(String, String)>),
    Outcome(Reported),
}

/// One `copy_root` of `parent`: its result, its callbacks in order, and where
/// `parent` was copied to.
struct Run {
    result: Result<(), Fault>,
    events: Vec<Event>,
    copied: PathBuf,
    _target: tempfile::TempDir,
}
impl Run {
    fn code(&self) -> FaultCode {
        self.result.as_ref().unwrap_err().code
    }
    fn outcomes(&self) -> Vec<Reported> {
        self.events
            .iter()
            .filter_map(|event| match event {
                Event::Outcome(outcome) => Some(outcome.clone()),
                Event::Intents(_) => None,
            })
            .collect()
    }
    /// Pairs outcomes with intents as the journal reader does: an outcome
    /// takes a pending intent with its exact pair, and one with none must be
    /// Skipped or Failed. So every Changed or Unknown outcome follows an
    /// `on_intents` slice naming it, and no intent is answered twice.
    fn assert_paired(&self) {
        let mut pending: HashMap<(String, String), usize> = HashMap::new();
        for event in &self.events {
            match event {
                Event::Intents(pairs) => {
                    for pair in pairs {
                        *pending.entry(pair.clone()).or_default() += 1;
                    }
                }
                Event::Outcome((source, destination, status, _)) => {
                    let open = destination.as_ref().and_then(|destination| {
                        pending
                            .get_mut(&(source.clone(), destination.clone()))
                            .filter(|count| **count > 0)
                    });
                    match open {
                        Some(count) => *count -= 1,
                        None => assert!(
                            matches!(status, ItemStatus::Skipped | ItemStatus::Failed),
                            "intent-less {status:?} outcome for {source}"
                        ),
                    }
                }
            }
        }
    }
}

/// A by-path open counts `CaptureChild` in the process-wide phase recorder.
/// Holding its session keeps `ntfs_children_open_relative_to_the_pinned_parent`
/// from counting another test's opens.
fn by_path_opens() -> Session {
    Session::start()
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
    let run = f.copy();
    assert_eq!(run.code(), FaultCode::UnsafeReparsePoint);
    run.assert_paired();
    let outcomes = run.outcomes();
    assert_eq!(outcomes.len(), 2);
    assert_eq!(outcomes[0].2, ItemStatus::Changed);
    assert_eq!(
        outcomes[1],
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
    let _recorder = by_path_opens();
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
fn listing_rejects_only_non_utf16_names() {
    // Leaf-name rules are checked when the child is opened, not while listing.
    for name in ["aux.txt", "a "] {
        let f = Fixture::new();
        write_raw(&f.parent.path, &name.encode_utf16().collect::<Vec<_>>());
        let folder = f.open();
        let listed: Vec<String> = f.list(&folder).into_iter().map(|c| c.name).collect();
        assert_eq!(listed, vec![name.to_owned()]);
    }
    let f = Fixture::new();
    write_raw(&f.parent.path, &[u16::from(b'a'), 0xd800]);
    let folder = f.open();
    let mut listing = Listing::new(&f.parent.path);
    assert_eq!(
        listing.next(&folder).unwrap().unwrap_err().code,
        FaultCode::InvalidPath
    );
    assert!(listing.next(&folder).is_none(), "an error ends the listing");
}

#[test]
fn invalid_child_name_is_reported_on_the_child() {
    let f = Fixture::new();
    fs::write(f.child("a.txt"), b"a").unwrap();
    write_raw(&f.parent.path, &"b.".encode_utf16().collect::<Vec<_>>());
    let run = f.copy();
    assert_eq!(run.code(), FaultCode::InvalidPath);
    run.assert_paired();
    let outcomes = run.outcomes();
    assert!(outcomes.contains(&(
        text(&f.child("b.")),
        Some(text(&run.copied.join("b."))),
        ItemStatus::Failed,
        E_FAIL
    )));
    let folder: Vec<_> = outcomes
        .iter()
        .filter(|outcome| outcome.0 == f.parent.path)
        .collect();
    assert_eq!(
        folder,
        vec![&(
            f.parent.path.clone(),
            Some(text(&run.copied)),
            ItemStatus::Changed,
            0
        )]
    );
}

#[test]
fn first_query_failure_fails_the_folder_on_its_own_intent() {
    let f = Fixture::new();
    fs::write(f.child("a.txt"), b"a").unwrap();
    FAIL_FIRST_QUERY.set(Some(5)); // ERROR_ACCESS_DENIED
    let run = f.copy();
    FAIL_FIRST_QUERY.set(None);
    assert_eq!(run.code(), FaultCode::AccessDenied);
    run.assert_paired();
    // Today's failed `read_dir`: the created folder is Unknown on its own intent.
    assert_eq!(
        run.outcomes(),
        vec![(
            f.parent.path.clone(),
            Some(text(&run.copied)),
            ItemStatus::Unknown,
            E_FAIL
        )]
    );
    assert!(run.copied.is_dir());
    assert!(!run.copied.join("a.txt").exists());
}

#[test]
fn unsupported_first_query_lists_by_path() {
    let f = Fixture::new();
    for name in ["a.txt", "b.txt"] {
        fs::write(f.child(name), name.as_bytes()).unwrap();
    }
    fs::create_dir(f.child("c")).unwrap();
    let folder = f.open();
    FAIL_FIRST_QUERY.set(Some(50)); // ERROR_NOT_SUPPORTED
    let children = f.list(&folder);
    FAIL_FIRST_QUERY.set(None);
    let names: Vec<&str> = children.iter().map(|child| child.name.as_str()).collect();
    assert_eq!(names, ["a.txt", "b.txt", "c"]);
    assert!(children.iter().all(|child| child.file_id == 0));
    assert_eq!(children[0].size, 5);
    assert_ne!(children[2].attributes & FILE_ATTRIBUTE_DIRECTORY, 0);
    let _recorder = by_path_opens();
    let (source, _pin) = open_child(&folder, &f.parent, &children[0]).unwrap();
    assert_eq!(
        source,
        capture_source(f.child("a.txt").to_str().unwrap()).unwrap()
    );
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
