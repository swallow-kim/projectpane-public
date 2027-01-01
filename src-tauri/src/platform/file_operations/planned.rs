//! Files and folders on this PC that a copy from or to a server was planned
//! with. Before their turn comes somebody can put a link in the place of one of
//! them, or of a folder above it. So each is opened first, and used only when it
//! is where it was at the plan. What is new is made in the folder that is open,
//! and not by a path.
use super::{
    child_listing::{Listing, RawChild},
    delete_tree, guarded_io,
    identity::canonical_path,
    volume_profile::is_wsl_path,
};
use crate::{
    domain::{Fault, FaultCode},
    platform::worker::verbatim,
};
use std::{
    ffi::OsString,
    fs::{self, File, Metadata, OpenOptions},
    io,
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, ERROR_USER_MAPPED_FILE,
        STATUS_ACCESS_DENIED, STATUS_DELETE_PENDING, STATUS_FILE_LOCK_CONFLICT,
        STATUS_SHARING_VIOLATION,
    },
    Storage::FileSystem::{
        DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
        FILE_LIST_DIRECTORY, FILE_NAME_NORMALIZED, FILE_NAME_OPENED, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GETFINALPATHNAMEBYHANDLE_FLAGS,
        GetFinalPathNameByHandleW, VOLUME_NAME_DOS, VOLUME_NAME_NT,
    },
};

const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
const BACKSLASH: u16 = b'\\' as u16;

/// A file or folder on this PC.
#[derive(Clone, Debug)]
pub(crate) struct PlannedPath {
    root: Arc<Root>,
    /// The way from there.
    names: Vec<String>,
}

/// Something that was chosen, or the folder that a copy goes to.
#[derive(Debug)]
struct Root {
    /// Windows takes names as they are here, also long ones.
    path: PathBuf,
    /// Where that was at the plan, without links.
    real: Vec<u16>,
    /// Another PC has it.
    is_shared: bool,
    /// Where it was in the words of that one, if it has answered.
    told: Option<Vec<u16>>,
}

/// What a folder tells about something in it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FolderEntry {
    pub(crate) name: OsString,
    /// Not when it only leads to one.
    pub(crate) is_folder: bool,
    pub(crate) is_link: bool,
    pub(crate) size: u64,
}

impl PlannedPath {
    /// Something that was chosen before, and what it is now. Its path is one
    /// without links, so a link is on the way when Windows tells another one.
    pub(crate) fn chosen(path: &Path) -> Result<(Self, FolderEntry), Fault> {
        let name = path.file_name();
        let name = name.ok_or_else(|| Fault::new(FaultCode::InvalidPath))?;
        let plain = plain(path);
        let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
        let file = open(&plain, FILE_READ_ATTRIBUTES, SHARE_ALL, flags)?;
        let shown = final_path(&file, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS)?;
        let shown = String::from_utf16(&shown).map_err(|_| Fault::new(FaultCode::InvalidPath))?;
        if path.to_str() != Some(&canonical_path(&shown)?) {
            return Err(Fault::new(FaultCode::UnsafeReparsePoint));
        }
        let about = file.metadata()?;
        let entry = FolderEntry {
            name: name.to_owned(),
            is_folder: about.is_dir(),
            is_link: about.is_symlink(),
            size: about.len(),
        };
        Ok((Self::new(plain, &file)?, entry))
    }

    /// The folder at `path`, or the one that a link there leads to.
    pub(crate) fn folder(path: &Path) -> Result<Self, Fault> {
        let plain = plain(path);
        let access = FILE_READ_ATTRIBUTES;
        let folder = open(&plain, access, SHARE_ALL, FILE_FLAG_BACKUP_SEMANTICS)?;
        if !folder.metadata()?.is_dir() {
            return Err(Fault::new(FaultCode::NotFound));
        }
        Self::new(plain, &folder)
    }

    fn new(path: PathBuf, file: &File) -> Result<Self, Fault> {
        let real = real_path(file)?;
        let is_shared = is_shared(&real);
        let told = is_shared.then(|| told_path(file).ok()).flatten();
        let root = Arc::new(Root {
            path,
            real,
            is_shared,
            told,
        });
        let names = Vec::new();
        Ok(Self { root, names })
    }

    /// What is called `name` in this folder.
    pub(crate) fn inside(mut self, name: &str) -> Result<Self, Fault> {
        // These would be somewhere else.
        if matches!(name, "" | "." | "..") || name.contains(['\\', '/', ':', '\0']) {
            return Err(Fault::new(FaultCode::NameNotAllowed));
        }
        self.names.push(name.to_owned());
        Ok(self)
    }

    /// The folder that this is in, and its name there.
    fn above(&self) -> Result<(Self, &str), Fault> {
        let (name, names) = self
            .names
            .split_last()
            .ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
        let folder = Self {
            root: self.root.clone(),
            names: names.to_vec(),
        };
        Ok((folder, name))
    }

    fn path(&self) -> PathBuf {
        let mut path = self.root.path.clone();
        path.extend(&self.names);
        path
    }

    /// Where this is when its root is at `root`.
    fn below(&self, root: &[u16]) -> Vec<u16> {
        let mut path = root.to_vec();
        for name in &self.names {
            // A drive has one already.
            if path.last() != Some(&BACKSLASH) {
                path.push(BACKSLASH);
            }
            path.extend(name.encode_utf16());
        }
        path
    }

    /// Links are followed, and then it is not where it was.
    fn open(&self, access: u32, share: u32, flags: u32) -> Result<File, Fault> {
        let file = open(&self.path(), access, share, flags)?;
        let is_there = real_path(&file)? == self.below(&self.root.real)
            && (!self.root.is_shared || self.is_there_for_others(&file)?);
        match is_there {
            true => Ok(file),
            false => Err(Fault::new(FaultCode::UnsafeReparsePoint)),
        }
    }

    /// The PC that shares a folder follows the links in it, and `real_path` only
    /// gives the path that it was asked for. So that one has to tell it too.
    fn is_there_for_others(&self, file: &File) -> Result<bool, Fault> {
        let mut path = self.root.path.clone();
        if let Some(root) = &self.root.told {
            if told_path(file).is_ok_and(|path| path == self.below(root)) {
                return Ok(true);
            }
            // It can have other words for the names below the root.
            let (access, flags) = (FILE_READ_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS);
            if told_path(&open(&path, access, SHARE_ALL, flags)?)? != *root {
                return Ok(false);
            }
        }
        for name in &self.names {
            path.push(name);
            if fs::symlink_metadata(&path)?.is_symlink() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Opens the folder. As long as it is open nobody can move or remove it, or
    /// one of those above it.
    fn hold(&self) -> Result<File, Fault> {
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        self.open(FILE_LIST_DIRECTORY, share, FILE_FLAG_BACKUP_SEMANTICS)
    }

    /// Opens the file. Others may still change it.
    pub(crate) fn read(&self) -> Result<File, Fault> {
        self.open(FILE_GENERIC_READ, SHARE_ALL, 0)
    }

    /// What is in the folder.
    pub(crate) fn entries(
        &self,
    ) -> Result<impl Iterator<Item = Result<FolderEntry, Fault>> + use<>, Fault> {
        let folder = self.hold()?;
        let path = self.path();
        let path = path.to_str();
        let mut listing = Listing::new(path.ok_or_else(|| Fault::new(FaultCode::InvalidPath))?);
        Ok(std::iter::from_fn(move || {
            Some(listing.next_raw(&folder)?.map(FolderEntry::from))
        }))
    }

    /// What has this name now. That may be somewhere else, so it only says
    /// whether the name is free.
    pub(crate) fn about(&self) -> io::Result<Metadata> {
        fs::symlink_metadata(self.path())
    }

    /// Makes this folder. Fails when something has its name.
    pub(crate) fn make_folder(&self) -> Result<(), Fault> {
        let (above, name) = self.above()?;
        guarded_io::create(&above.hold()?, name, true)?;
        Ok(())
    }

    /// Makes a file with the name `part` in the same folder. It gets the name of
    /// this one when it is whole.
    pub(crate) fn begin(&self, part: &str) -> Result<NewFile, Fault> {
        let (above, name) = self.above()?;
        let folder = above.hold()?;
        Ok(NewFile {
            file: guarded_io::create_movable(&folder, part)?,
            folder,
            name: name.encode_utf16().collect(),
            is_over: false,
        })
    }
}

/// A file that is not whole yet, and is removed with this. As long as it is open
/// nobody else can change, move or remove it, or the folders that it is in.
pub(crate) struct NewFile {
    file: File,
    folder: File,
    name: Vec<u16>,
    /// It has its name, or is gone.
    is_over: bool,
}

impl NewFile {
    /// The file, to fill it.
    pub(crate) fn file(&self) -> Result<File, Fault> {
        Ok(self.file.try_clone()?)
    }

    /// Gives it its name, as long as `go_on` allows it. Fails when something has
    /// that.
    pub(crate) fn end(&mut self, go_on: impl Fn() -> Result<(), Fault>) -> Result<(), Fault> {
        insist(go_on, || {
            let renamed = guarded_io::rename(&self.file, &self.folder, &self.name);
            renamed.map_err(|status| {
                let may_pass = matches!(
                    status,
                    STATUS_ACCESS_DENIED
                        | STATUS_DELETE_PENDING
                        | STATUS_FILE_LOCK_CONFLICT
                        | STATUS_SHARING_VIOLATION
                );
                (guarded_io::status_fault(status.cast_unsigned()), may_pass)
            })
        })?;
        self.is_over = true;
        Ok(())
    }

    /// Removes it. Whoever only drops this does not hear that it is still there.
    pub(crate) fn remove(mut self) -> Result<(), Fault> {
        insist(|| Ok(()), || remove_open(&self.file).map_err(may_pass))?;
        self.is_over = true;
        Ok(())
    }
}

/// Removes the file at `path` when `may_go` says so, which gets it to read what
/// is in it. Nobody can write into it from then on. Tells whether it is gone, or
/// was before, and fails as long as a program has it open for more than reading.
pub(crate) fn remove_if(
    path: &Path,
    mut may_go: impl FnMut(&mut File) -> io::Result<bool>,
) -> Result<bool, Fault> {
    let mut open = OpenOptions::new();
    open.access_mode(FILE_GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ)
        // A link would go itself, and not what it leads to.
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    let mut remove = || {
        let mut file = match open.open(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
            file => file?,
        };
        let goes = !file.metadata()?.file_type().is_symlink() && may_go(&mut file)?;
        if goes {
            remove_open(&file)?;
        }
        Ok(goes)
    };
    insist(|| Ok(()), || remove().map_err(may_pass))
}

fn remove_open(file: &File) -> io::Result<()> {
    delete_tree::remove(file, 0).map_err(|hresult| {
        let code = hresult.cast_unsigned() & 0xffff;
        io::Error::from_raw_os_error(code.cast_signed())
    })
}

/// Whether a file can perhaps be removed in a moment.
fn may_pass(error: io::Error) -> (Fault, bool) {
    let code = error.raw_os_error().map(i32::cast_unsigned);
    let may_pass = matches!(
        code,
        Some(
            ERROR_ACCESS_DENIED
                | ERROR_LOCK_VIOLATION
                | ERROR_SHARING_VIOLATION
                | ERROR_USER_MAPPED_FILE
        )
    );
    (error.into(), may_pass)
}

/// Tries something again that has failed, when that may be over in a moment. A
/// virus scanner can be in the way. `go_on` is asked before each time.
fn insist<T>(
    go_on: impl Fn() -> Result<(), Fault>,
    mut attempt: impl FnMut() -> Result<T, (Fault, bool)>,
) -> Result<T, Fault> {
    let mut number = 1;
    loop {
        go_on()?;
        match attempt() {
            Ok(done) => return Ok(done),
            Err((_, true)) if number < 4 => {
                thread::sleep(Duration::from_millis(15 * number));
                number += 1;
            }
            Err((fault, _)) => return Err(fault),
        }
    }
}

impl Drop for NewFile {
    fn drop(&mut self) {
        if !self.is_over {
            let _ = delete_tree::remove(&self.file, 0);
        }
    }
}

impl From<RawChild> for FolderEntry {
    fn from(child: RawChild) -> Self {
        Self {
            is_folder: child.is_folder() && !child.is_link,
            is_link: child.is_link,
            name: child.name,
            size: child.size,
        }
    }
}

fn plain(path: &Path) -> PathBuf {
    verbatim(path).map_or_else(|| path.to_owned(), |path| OsString::from_wide(&path).into())
}

fn open(path: &Path, access: u32, share: u32, flags: u32) -> Result<File, Fault> {
    let mut options = OpenOptions::new();
    options.access_mode(access).share_mode(share);
    Ok(options.custom_flags(flags).open(path)?)
}

/// Where an open file is, without links on the way. It is told in the words of
/// the path that it was opened by, so the same path always gives the same.
fn real_path(file: &File) -> Result<Vec<u16>, Fault> {
    final_path(file, FILE_NAME_OPENED | VOLUME_NAME_NT)
}

/// The same in the words of whoever has it. On a local drive that is slower, and
/// needs more rights.
fn told_path(file: &File) -> Result<Vec<u16>, Fault> {
    final_path(file, FILE_NAME_NORMALIZED | VOLUME_NAME_NT)
}

/// Whether another PC has what is at this path. WSL is none: there Windows
/// follows no links.
fn is_shared(real: &[u16]) -> bool {
    let real = String::from_utf16_lossy(real);
    let path = real.strip_prefix(r"\Device\Mup\");
    path.is_some_and(|path| !is_wsl_path(&format!(r"\\{path}")))
}

fn final_path(file: &File, flags: GETFINALPATHNAMEBYHANDLE_FLAGS) -> Result<Vec<u16>, Fault> {
    let mut path = vec![0; 512];
    loop {
        // SAFETY: FFI category 8: the handle is borrowed from a live File. The
        // output buffer is initialized and exclusively borrowed, and its exact
        // length fits u32; the call is synchronous and nothing is retained.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                path.as_mut_ptr(),
                path.len() as u32,
                flags,
            )
        } as usize;
        match length {
            // Nobody can say whether it is the right one.
            0 => return Err(Fault::new(FaultCode::UnsupportedProvider)),
            length if length < path.len() => {
                path.truncate(length);
                return Ok(path);
            }
            length => path.resize(length, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, io::Read, os::windows::ffi::OsStrExt, process::Command};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    /// A new folder, and its path without links.
    fn folder() -> (tempfile::TempDir, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let path = fs::canonicalize(folder.path()).unwrap();
        let path = canonical_path(path.to_str().unwrap()).unwrap().into();
        (folder, path)
    }

    fn junction(path: &Path, target: &Path) {
        let mut make = Command::new("cmd");
        let made = make.args(["/c", "mklink", "/J"]).arg(path).arg(target);
        assert!(made.output().unwrap().status.success());
    }

    fn names(folder: &PlannedPath) -> Vec<OsString> {
        let entries = folder.entries().unwrap();
        let mut names: Vec<_> = entries.map(|entry| entry.unwrap().name).collect();
        names.sort();
        names
    }

    /// The names of old programs, when the drive has them. Else the path itself.
    fn short(path: &Path) -> PathBuf {
        let long: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut short = vec![0; 1024];
        // SAFETY: both buffers are initialized, and the first ends with NUL.
        let length = unsafe { GetShortPathNameW(long.as_ptr(), short.as_mut_ptr(), 1024) };
        assert!(length > 0);
        OsString::from_wide(&short[..length as usize]).into()
    }

    #[test]
    fn a_folder_stays_the_same_however_its_path_is_written() {
        let (_folder, top) = folder();
        let long = top.join("a folder with a long name");
        fs::create_dir_all(long.join("another long name")).unwrap();
        fs::write(long.join("another long name/a.txt"), "x").unwrap();
        let text = long.to_str().unwrap();
        let ways = [
            text.into(),
            short(&long),
            text.to_uppercase().into(),
            format!(r"{text}\").into(),
            format!(r"{text}\..\{}", "a folder with a long name").into(),
            format!(r"\\?\{text}").into(),
        ];
        for way in ways {
            let folder = PlannedPath::folder(&way).unwrap();
            let folder = folder.inside("another long name").unwrap();

            assert_eq!(names(&folder), ["a.txt"], "{way:?}");
            assert!(folder.clone().inside("a.txt").unwrap().read().is_ok());
            let made = folder.inside("new").unwrap();
            made.make_folder().unwrap();
            fs::remove_dir(long.join("another long name/new")).unwrap();
        }
    }

    /// Nobody else shares a folder here, so this PC answers as if it did.
    #[test]
    fn a_link_that_another_pc_follows_is_noticed() {
        let (_folder, top) = folder();
        let at = |path: &str| top.join(path.replace('/', r"\"));
        for path in ["work/site/logs", "other/logs", "another/site/logs"] {
            fs::create_dir_all(at(path)).unwrap();
        }
        let about = |path: &Path| {
            let (access, flags) = (FILE_READ_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS);
            open(path, access, SHARE_ALL, flags).unwrap()
        };
        let shared = |path: &str, names: &[&str], is_told: bool| {
            let path = at(path);
            let root = Root {
                real: Vec::new(),
                is_shared: true,
                told: is_told.then(|| told_path(&about(&path)).unwrap()),
                path,
            };
            PlannedPath {
                root: Arc::new(root),
                names: names.iter().map(|&name| name.to_owned()).collect(),
            }
        };
        let is_there = |folder: &PlannedPath| {
            let file = about(&folder.path());
            folder.is_there_for_others(&file).unwrap()
        };
        let put_a_link = |path: &str, target: &str| {
            fs::rename(at(path), at("away")).unwrap();
            junction(&at(path), &at(target));
        };
        let take_it_away = |path: &str| {
            fs::remove_dir(at(path)).unwrap();
            fs::rename(at("away"), at(path)).unwrap();
        };

        // Not every one tells where something is.
        for is_told in [true, false] {
            let logs = shared("work", &["site", "logs"], is_told);
            assert!(is_there(&logs), "{is_told}");
            // And it can have other words for a name.
            let others = shared("work", &["SITE", "logs"], is_told);
            assert!(is_there(&others), "{is_told}");

            put_a_link("work/site", "other");
            assert!(!is_there(&logs), "{is_told}");
            assert!(!is_there(&others), "{is_told}");
            take_it_away("work/site");
        }

        // The chosen folder is another one then.
        let logs = shared("work/site", &["logs"], true);
        assert!(is_there(&logs));
        put_a_link("work", "another");
        assert!(!is_there(&logs));
        take_it_away("work");
    }

    #[test]
    fn a_folder_of_another_pc_is_known_by_its_path() {
        for (path, is_one) in [
            (r"\Device\Mup\nas\photos\2026", true),
            (r"\Device\Mup\wsl.localhost\Ubuntu\home", false),
            (r"\Device\Mup\wsl$\Ubuntu\home", false),
            (r"\Device\HarddiskVolume3\photos", false),
        ] {
            let text: Vec<_> = path.encode_utf16().collect();
            assert_eq!(is_shared(&text), is_one, "{path}");
        }
    }

    #[test]
    fn a_whole_drive_is_a_folder_too() {
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let drive = PlannedPath::folder(windows.parent().unwrap()).unwrap();
        let name = windows.file_name().unwrap().to_str().unwrap();

        let windows = drive.inside(name).unwrap();

        assert!(names(&windows).iter().any(|name| name == "System32"));
    }

    #[test]
    fn a_folder_tells_what_its_entries_are() {
        let (_folder, top) = folder();
        fs::create_dir(top.join("folder")).unwrap();
        fs::write(top.join("file.txt"), "12345").unwrap();
        junction(&top.join("link"), &top.join("folder"));
        let no_text = OsString::from_wide(&[0xd800, u16::from(b'z')]);
        fs::write(top.join(&no_text), "x").unwrap();
        let entry = |name: &str, is_folder, is_link, size| FolderEntry {
            name: name.into(),
            is_folder,
            is_link,
            size,
        };

        let entries = PlannedPath::folder(&top).unwrap().entries().unwrap();
        let mut entries: Vec<_> = entries.map(Result::unwrap).collect();

        entries.sort_by(|one, other| one.name.cmp(&other.name));
        let last = entries.pop().unwrap();
        assert_eq!((last.name, last.size), (no_text, 1));
        let wanted = [
            entry("file.txt", false, false, 5),
            entry("folder", true, false, 0),
            entry("link", false, true, 0),
        ];
        assert_eq!(entries, wanted);
        for wanted in wanted {
            let chosen = PlannedPath::chosen(&top.join(&wanted.name));
            assert_eq!(chosen.unwrap().1, wanted);
        }
    }

    /// Somebody chooses it, and only after that the copy is planned.
    #[test]
    fn what_was_chosen_is_not_looked_for_behind_a_new_link() {
        let (_folder, top) = folder();
        for name in ["work", "private"] {
            fs::create_dir(top.join(name)).unwrap();
            fs::write(top.join(name).join("a.txt"), name).unwrap();
        }
        let chosen = top.join("work/a.txt");
        let chosen = PathBuf::from(chosen.to_str().unwrap().replace('/', r"\"));
        assert!(PlannedPath::chosen(&chosen).is_ok());

        fs::rename(top.join("work"), top.join("away")).unwrap();
        junction(&top.join("work"), &top.join("private"));

        let fault = PlannedPath::chosen(&chosen).unwrap_err();
        assert_eq!(fault.code, FaultCode::UnsafeReparsePoint);
    }

    #[test]
    fn a_new_file_replaces_nothing_and_leaves_nothing_behind() {
        let (_folder, top) = folder();
        fs::write(top.join("taken.txt"), "mine").unwrap();
        fs::create_dir(top.join("folder")).unwrap();
        let folder = PlannedPath::folder(&top).unwrap();
        for name in ["taken.txt", "folder"] {
            let mut file = folder.clone().inside(name).unwrap().begin("part").unwrap();
            assert!(top.join("part").exists());

            let fault = file.end(|| Ok(())).unwrap_err();

            assert_eq!(fault.code, FaultCode::DestinationExists);
            file.remove().unwrap();
            assert_eq!(names(&folder), ["folder", "taken.txt"]);
        }
        assert_eq!(fs::read(top.join("taken.txt")).unwrap(), b"mine");
        drop(folder.clone().inside("a.txt").unwrap().begin("part"));
        assert_eq!(names(&folder), ["folder", "taken.txt"]);
        let file = folder.clone().inside("a.txt").unwrap().begin("part");
        file.unwrap().end(|| Ok(())).unwrap();
        assert_eq!(names(&folder), ["a.txt", "folder", "taken.txt"]);
    }

    /// Whoever has made it has to tell where it is then.
    #[test]
    fn a_new_file_that_cannot_be_removed_is_not_taken_for_removed() {
        let (_folder, top) = folder();
        let target = PlannedPath::folder(&top).unwrap().inside("a.txt");
        let mut new = target.unwrap().begin("part").unwrap();
        // No version of Windows lets somebody remove it who may only read it.
        new.file = File::open(top.join("part")).unwrap();

        let removed = new.remove();

        assert_eq!(removed, Err(Fault::new(FaultCode::AccessDenied)));
        assert!(top.join("part").exists());
    }

    #[test]
    fn a_file_only_goes_when_what_is_in_it_may() {
        let (_folder, top) = folder();
        let path = top.join("a.txt");
        let has = |content: &'static str| {
            move |file: &mut File| {
                let mut is = String::new();
                file.read_to_string(&mut is)?;
                Ok(is == content)
            }
        };
        fs::write(&path, "new").unwrap();
        assert_eq!(remove_if(&path, has("old")), Ok(false));
        assert!(path.exists());

        // Nobody can write into it between the look and its end.
        let write = |file: &mut File| {
            OpenOptions::new().write(true).open(&path).unwrap_err();
            has("new")(file)
        };
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
        assert_eq!(remove_if(&path, write), Ok(true));
        assert!(!path.exists());
        assert_eq!(remove_if(&path, has("new")), Ok(true));
        assert_eq!(remove_if(&top.join("b/a.txt"), has("new")), Ok(true));
    }

    #[test]
    fn a_file_does_not_go_while_somebody_writes_it() {
        let (_folder, top) = folder();
        let path = top.join("a.txt");
        fs::write(&path, "a").unwrap();
        let writer = OpenOptions::new().append(true).open(&path).unwrap();
        remove_if(&path, |_| Ok(true)).unwrap_err();
        drop(writer);
        assert_eq!(remove_if(&path, |_| Ok(true)), Ok(true));
    }

    /// Nobody knows who has put it there.
    #[test]
    fn a_link_in_the_place_of_a_file_stays_with_what_it_leads_to() {
        let (_folder, top) = folder();
        fs::create_dir(top.join("folder")).unwrap();
        fs::write(top.join("folder/a.txt"), "a").unwrap();
        junction(&top.join("link"), &top.join("folder"));
        assert!(!matches!(
            remove_if(&top.join("link"), |_| Ok(true)),
            Ok(true)
        ));
        assert!(top.join("link/a.txt").exists());
    }

    #[test]
    fn nothing_is_tried_again_after_a_cancel() {
        let tried = Cell::new(0);
        let busy = || -> Result<(), _> {
            tried.set(tried.get() + 1);
            Err((Fault::new(FaultCode::Busy), true))
        };
        let go_on = || match tried.get() {
            0 | 1 => Ok(()),
            _ => Err(Fault::new(FaultCode::Cancelled)),
        };

        let given_up = insist(|| Ok(()), busy);
        assert_eq!(given_up, Err(Fault::new(FaultCode::Busy)));
        assert_eq!(tried.take(), 4);
        let cancelled = insist(go_on, busy);
        assert_eq!(cancelled, Err(Fault::new(FaultCode::Cancelled)));
        assert_eq!(tried.get(), 2);
    }

    #[test]
    fn a_name_never_leads_out_of_its_folder() {
        let (_folder, top) = folder();
        let folder = PlannedPath::folder(&top).unwrap();
        for name in ["", ".", "..", "a/b", r"a\b", "a:b", r"C:\x", "a\0"] {
            let fault = folder.clone().inside(name).unwrap_err();
            assert_eq!(fault.code, FaultCode::NameNotAllowed, "{name}");
        }
        assert!(folder.clone().inside("a.").is_ok());
        assert_eq!(
            folder.make_folder().unwrap_err().code,
            FaultCode::InvalidRequest
        );
    }
}
