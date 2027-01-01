//! What is on this PC of a file that is edited on a server.
//!
//! An editor has the copy `<id>/<name>` open. Beside that folder are, as long as
//! they are needed:
//! - `<id>.sending` and then `<id>.pending`, what an upload reads, as somebody can
//!   save again while it goes on,
//! - `<id>.theirs/<name>`, what the server has by now,
//! - `<id>.before`, the copy when it is about to go.
//!
//! Nothing is removed but these. An editor can have put other files beside the
//! copy, and somebody can have worked at them.
use crate::{
    domain::{Fault, FaultCode},
    persistence::edits::{CopyStamp, Digest, EditRecord},
    platform::{editors::HEAD, file_operations::PlannedPath, worker::verbatim},
    services::remote::replace::is_part_name,
};
use sha2::{Digest as _, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use tokio::task::spawn_blocking;
use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

/// How much is read at once.
const CHUNK: usize = 256 << 10;

/// Does something with files, which can take long.
pub(super) async fn on_pc<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Fault> + Send + 'static,
) -> Result<T, Fault> {
    let done = spawn_blocking(work).await;
    done.map_err(|_| Fault::new(FaultCode::IoError))?
}

/// The files of one edit.
#[derive(Clone)]
pub(super) struct Files {
    /// Of all edits.
    folder: PathBuf,
    id: String,
    name: String,
}

/// What has just been fetched.
pub(super) struct Fetched {
    pub(super) stamp: CopyStamp,
    pub(super) digest: Digest,
    /// How it begins.
    pub(super) head: Vec<u8>,
}

impl Files {
    pub(super) fn of(folder: &Path, record: &EditRecord) -> Self {
        Self {
            folder: folder.to_owned(),
            id: record.id.clone(),
            name: record.name.clone(),
        }
    }

    pub(super) async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self) -> Result<T, Fault> + Send + 'static,
    ) -> Result<T, Fault> {
        let files = self.clone();
        on_pc(move || work(&files)).await
    }

    /// The one that the editor has.
    pub(super) fn copy(&self) -> PathBuf {
        self.folder.join(&self.id).join(&self.name)
    }

    pub(super) fn theirs(&self) -> PathBuf {
        self.beside("theirs").join(&self.name)
    }

    fn beside(&self, what: &str) -> PathBuf {
        self.folder.join(format!("{}.{what}", self.id))
    }

    /// How the copy looks now. `None` when there is none.
    pub(super) fn look(&self) -> Result<Option<CopyStamp>, Fault> {
        match fs::metadata(self.copy()) {
            Ok(about) if about.is_file() => Ok(Some(stamp(&about))),
            Ok(_) => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Whether there is something in the copy that is not on the server, as far
    /// as `record` says. What nobody can read counts as such, and so does
    /// everything as long as nobody knows what is on the server.
    pub(super) fn is_unsent(&self, record: &EditRecord) -> bool {
        match self.look() {
            Ok(None) => false,
            _ if !record.is_settled() => true,
            Ok(Some(now)) if now == record.copy => false,
            _ => digest(&self.copy()).ok() != Some(record.digest),
        }
    }

    /// Keeps what is in the copy now for an upload. `None` when somebody is just
    /// writing it.
    pub(super) fn take(&self) -> Result<Option<(CopyStamp, Digest)>, Fault> {
        let mut copy = match File::open(self.copy()) {
            Ok(copy) => copy,
            Err(error) if is_in_use(&error) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let first = stamp(&copy.metadata()?);
        let mut sending = File::create(self.beside("sending"))?;
        let digest = match read(&mut copy, |chunk| sending.write_all(chunk)) {
            Err(error) if is_in_use(&error) => return Ok(None),
            digest => digest?,
        };
        // By now another file can have its name, too.
        let is_same = stamp(&copy.metadata()?) == first && self.look()? == Some(first);
        Ok(is_same.then_some((first, digest)))
    }

    /// What was taken goes to the server now.
    pub(super) fn send(&self) -> Result<PlannedPath, Fault> {
        fs::rename(self.beside("sending"), self.beside("pending"))?;
        PlannedPath::folder(&self.folder)?.inside(&format!("{}.pending", self.id))
    }

    /// How much was on its way when the last upload broke.
    pub(super) fn pending_size(&self) -> Option<u64> {
        Some(fs::metadata(self.beside("pending")).ok()?.len())
    }

    /// Nobody needs to know any more what was on its way.
    pub(super) fn settled(&self) {
        let _ = fs::remove_file(self.beside("pending"));
    }

    /// Where a file from the server can go, one of the two that have its name.
    /// Nothing is there after this.
    pub(super) fn place(path: &Path) -> Result<PlannedPath, Fault> {
        let parts = path
            .parent()
            .zip(path.file_name().and_then(|name| name.to_str()));
        let (folder, name) = parts.ok_or_else(|| Fault::new(FaultCode::InvalidPath))?;
        fs::create_dir_all(folder)?;
        remove(path)?;
        PlannedPath::folder(folder)?.inside(name)
    }

    /// What has come to one of these places.
    pub(super) fn fetched(path: &Path) -> Result<Fetched, Fault> {
        let mut file = File::open(path)?;
        let mut head = Vec::new();
        let digest = read(&mut file, |chunk| {
            let more = HEAD.saturating_sub(head.len()).min(chunk.len());
            head.extend_from_slice(&chunk[..more]);
            Ok(())
        })?;
        let stamp = stamp(&file.metadata()?);
        Ok(Fetched {
            stamp,
            digest,
            head,
        })
    }

    /// Whether the version of the server is what a broken write of ours can have
    /// left: parts of what was on its way, and zeros where nothing has arrived.
    pub(super) fn is_part(&self) -> Result<bool, Fault> {
        let mut theirs = File::open(self.theirs())?;
        let mut ours = match File::open(self.beside("pending")) {
            // Nobody can tell any more.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            ours => ours?,
        };
        if theirs.metadata()?.len() > ours.metadata()?.len() {
            return Ok(false);
        }
        let mut same = vec![0; CHUNK];
        let mut is_part = true;
        read(&mut theirs, |chunk| {
            let same = &mut same[..chunk.len()];
            ours.read_exact(same)?;
            let mut bytes = chunk.iter().zip(same.iter());
            is_part &= bytes.all(|(there, ours)| there == ours || *there == 0);
            Ok(())
        })?;
        Ok(is_part)
    }

    /// Removes the copy if this is what is in it. Whatever somebody saves from
    /// then on is a new file.
    pub(super) fn remove_if(&self, is: &Digest) -> Result<bool, Fault> {
        if !self.set_aside(is)? {
            return Ok(false);
        }
        self.remove_rest();
        Ok(true)
    }

    /// Puts the version of the server into the place of the copy if this is what
    /// is in that. It is not when the editor does not let go of it.
    pub(super) fn renew(&self, is: &Digest) -> Result<bool, Fault> {
        match self.set_aside(is) {
            Ok(true) => {}
            Ok(false) => return Ok(false),
            Err(fault) if [FaultCode::AccessDenied, FaultCode::IoError].contains(&fault.code) => {
                return Ok(false);
            }
            Err(fault) => return Err(fault),
        }
        // Its folder can be gone as well.
        fs::create_dir_all(self.folder.join(&self.id))?;
        let is_renewed = match rename_new(&self.theirs(), &self.copy()) {
            // Somebody has saved just now.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
            Err(error) => {
                let _ = self.put_back();
                return Err(error.into());
            }
            Ok(()) => true,
        };
        let _ = fs::remove_file(self.beside("before"));
        Ok(is_renewed)
    }

    /// Takes the copy out of its place, unless there is something else in it.
    fn set_aside(&self, is: &Digest) -> Result<bool, Fault> {
        let before = self.beside("before");
        match fs::rename(self.copy(), &before) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
            renamed => renamed?,
        }
        let now = digest(&before);
        if now == Ok(*is) {
            return Ok(true);
        }
        self.put_back()?;
        now.map(|_| false)
    }

    /// What somebody has saved meanwhile is newer.
    fn put_back(&self) -> Result<(), Fault> {
        let before = self.beside("before");
        match rename_new(&before, &self.copy()) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => remove(&before),
            renamed => Ok(renamed?),
        }
    }

    /// Removes the copy, whatever is in it. When a program does not let go of it
    /// this tells what is in there, so that it can go later.
    pub(super) fn remove(&self) -> Option<(CopyStamp, Digest)> {
        let rest = match remove(&self.copy()) {
            Ok(()) => None,
            Err(_) => self.take().ok().flatten(),
        };
        self.remove_rest();
        rest
    }

    /// Removes what is beside the copy, and its folder when nothing is in that.
    fn remove_rest(&self) {
        let _ = fs::remove_file(self.beside("sending"));
        let _ = fs::remove_file(self.beside("before"));
        let _ = fs::remove_dir(self.folder.join(&self.id));
        self.settled();
        self.close_theirs();
    }

    /// Nobody compares anything with the version of the server any more.
    pub(super) fn close_theirs(&self) {
        let _ = fs::remove_file(self.theirs());
        let _ = fs::remove_dir(self.beside("theirs"));
    }

    /// Ends what an app that has crashed was just doing.
    pub(super) fn tidy(&self, record: &EditRecord) {
        let before = self.beside("before");
        let is_taken = rename_new(&before, &self.copy())
            .is_err_and(|error| error.kind() == io::ErrorKind::AlreadyExists);
        // If it is something that nobody has sent, it stays.
        if is_taken && digest(&before) == Ok(record.digest) {
            let _ = fs::remove_file(&before);
        }
        let _ = fs::remove_file(self.beside("sending"));
        if record.pending.is_none() {
            self.settled();
        }
        self.close_theirs();
    }
}

/// Removes what an app that has crashed was just fetching, for all edits. No
/// editor has ever seen one of these files.
pub(super) fn remove_parts(folder: &Path) {
    let entries = |folder: &Path| fs::read_dir(folder).into_iter().flatten().flatten();
    for edit in entries(folder) {
        // Not through a link.
        if !edit.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        for file in entries(&edit.path()) {
            if is_part_name(&file.file_name().to_string_lossy()) {
                let _ = fs::remove_file(file.path());
            }
        }
        // This only works when nothing is in it.
        let _ = fs::remove_dir(edit.path());
    }
}

fn stamp(about: &fs::Metadata) -> CopyStamp {
    CopyStamp {
        size: about.file_size(),
        modified: about.last_write_time(),
    }
}

/// Whether a program has the file open and lets nobody else read it.
fn is_in_use(error: &io::Error) -> bool {
    // ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION.
    matches!(error.raw_os_error(), Some(32 | 33))
}

fn digest(path: &Path) -> Result<Digest, Fault> {
    Ok(read(&mut File::open(path)?, |_| Ok(()))?)
}

/// Gives all that is in a file to `each`, and tells its digest.
fn read(file: &mut File, mut each: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<Digest> {
    let mut hash = Sha256::new();
    let mut chunk = vec![0; CHUNK];
    loop {
        match file.read(&mut chunk) {
            Ok(0) => return Ok(Digest(hash.finalize().into())),
            Ok(read) => {
                hash.update(&chunk[..read]);
                each(&chunk[..read])?;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// Removes a file if there is one.
fn remove(path: &Path) -> Result<(), Fault> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// Gives a file another name that nothing may have.
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let wide = |path: &Path| -> io::Result<Vec<u16>> {
        let path = verbatim(path).ok_or(io::ErrorKind::InvalidInput)?;
        Ok(path.into_iter().chain([0]).collect())
    };
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: both end with a NUL and live until it returns.
    match unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domain::remote::RemotePath, persistence::edits::Pending,
        services::remote::replace::part_name,
    };
    use std::{
        fs::OpenOptions,
        os::windows::fs::OpenOptionsExt,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::{Duration, SystemTime},
    };
    use tempfile::{TempDir, tempdir};

    /// The digest of some content.
    fn of(content: impl AsRef<[u8]>) -> Digest {
        Digest(Sha256::digest(content).into())
    }

    /// A copy with this in it, as it came from the server.
    fn files(content: &str) -> (TempDir, Files, EditRecord) {
        let root = tempdir().unwrap();
        let mut record = EditRecord {
            id: "00000000-0000-4000-8000-000000000001".into(),
            path: RemotePath::parse("sftp://web/srv/a.txt").unwrap().unwrap(),
            address: String::new(),
            name: "a.txt".into(),
            place: of(""),
            size: None,
            mtime: None,
            digest: of(content),
            is_broken: false,
            copy: CopyStamp {
                size: 0,
                modified: 0,
            },
            uploaded_at_ms: None,
            pending: None,
            ended_at_ms: None,
        };
        let files = Files::of(root.path(), &record);
        Files::place(&files.copy()).unwrap();
        fs::write(files.copy(), content).unwrap();
        // It has the time of the file on the server. Whoever saves something else
        // right after this would not get another one otherwise.
        let copy = OpenOptions::new().write(true).open(files.copy());
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        copy.unwrap().set_modified(time).unwrap();
        record.copy = files.look().unwrap().unwrap();
        (root, files, record)
    }

    fn all_in(root: &TempDir) -> Vec<String> {
        let entries = fs::read_dir(root.path()).unwrap();
        let name = |entry: io::Result<fs::DirEntry>| entry.unwrap().file_name();
        let mut names: Vec<_> = entries.map(name).collect();
        names.sort();
        let names = names.into_iter().map(|name| name.into_string().unwrap());
        names.collect()
    }

    fn alone(path: &Path) -> File {
        let mut options = OpenOptions::new();
        options.write(true).share_mode(0).open(path).unwrap()
    }

    #[test]
    fn what_is_sent_is_what_was_in_the_copy_at_that_moment() {
        let (_root, files, record) = files("first");
        let taken = files.take().unwrap();
        assert_eq!(taken, Some((record.copy, of("first"))));
        fs::write(files.copy(), "second").unwrap();

        let sent = files.send().unwrap();
        assert_eq!(files.pending_size(), Some(5));
        let mut content = String::new();
        let mut sent = sent.read().unwrap();
        sent.read_to_string(&mut content).unwrap();
        assert_eq!(content, "first");
        drop(sent);
        files.settled();
        assert_eq!(files.pending_size(), None);
    }

    /// An editor saves over and over while the copy is read.
    #[test]
    fn what_is_sent_is_never_of_two_saves() {
        let (_root, files, _) = files("");
        let (copy, is_over) = (files.copy(), Arc::new(AtomicBool::new(false)));
        let ends = is_over.clone();
        let editor = thread::spawn(move || {
            for version in (1..=u8::MAX).cycle() {
                if ends.load(Ordering::Relaxed) {
                    return;
                }
                // Each has its own length and its own content.
                let content = vec![version; 4 * CHUNK + usize::from(version)];
                fs::write(&copy, content).unwrap();
                thread::sleep(Duration::from_millis(5));
            }
        });
        for _ in 0..25 {
            if files.take().unwrap().is_some() {
                let sent = fs::read(files.beside("sending")).unwrap();
                let first = sent.first().copied().unwrap_or_default();
                assert!(sent == vec![first; sent.len()], "a part of each of two");
            }
        }
        is_over.store(true, Ordering::Relaxed);
        editor.join().unwrap();
    }

    #[test]
    fn a_copy_that_a_program_has_alone_is_not_taken() {
        let (_root, files, record) = files("first");
        let editor = alone(&files.copy());
        assert_eq!(files.take().unwrap(), None);
        // Nobody can say that there is nothing new in it.
        let is_looked_at = EditRecord {
            copy: CopyStamp {
                size: 1,
                modified: 1,
            },
            ..record.clone()
        };
        assert!(files.is_unsent(&is_looked_at));
        drop(editor);
        assert!(!files.is_unsent(&is_looked_at));
        // Excel lets others open it, but not read all of it.
        let mut options = OpenOptions::new();
        let excel = options.write(true).open(files.copy()).unwrap();
        excel.lock().unwrap();
        assert_eq!(files.take().unwrap(), None);
        drop(excel);
        fs::remove_file(files.copy()).unwrap();
        assert_eq!(files.take().unwrap_err().code, FaultCode::NotFound);
        assert!(!files.is_unsent(&record));
    }

    #[test]
    fn a_copy_with_something_new_is_not_removed() {
        let (root, files, record) = files("first");
        fs::write(files.copy(), "other").unwrap();
        assert!(files.is_unsent(&record));
        assert_eq!(files.remove_if(&record.digest), Ok(false));
        assert_eq!(fs::read(files.copy()).unwrap(), b"other");
        assert_eq!(all_in(&root), [&*record.id]);

        assert_eq!(files.remove_if(&of("other")), Ok(true));
        assert_eq!(all_in(&root), [""; 0]);
        // It is gone already.
        assert_eq!(files.remove_if(&of("other")), Ok(true));
    }

    #[test]
    fn a_copy_that_a_program_does_not_let_go_of_stays() {
        let (root, files, record) = files("first");
        fs::write(files.place_of_theirs(), "theirs").unwrap();
        let editor = alone(&files.copy());
        files.remove_if(&record.digest).unwrap_err();
        assert_eq!(files.renew(&record.digest), Ok(false));
        drop(editor);
        assert_eq!(fs::read(files.copy()).unwrap(), b"first");
        assert!(!all_in(&root).iter().any(|name| name.ends_with(".before")));
    }

    /// Word keeps a document open like this. Nobody wants what is in it.
    #[test]
    fn what_stays_of_a_discarded_copy_is_known_later() {
        let (_root, files, mut record) = files("first");
        fs::write(files.copy(), "unwanted").unwrap();
        let mut options = OpenOptions::new();
        let word = options.read(true).share_mode(1).open(files.copy());
        let (copy, digest) = files.remove().unwrap();
        drop(word);
        assert_eq!(digest, of("unwanted"));
        (record.copy, record.digest) = (copy, digest);
        assert!(!files.is_unsent(&record));
        assert_eq!(files.remove_if(&record.digest), Ok(true));
        assert!(!files.copy().exists());
    }

    /// The end of an upload is not known, or it broke in the middle.
    #[test]
    fn a_copy_is_unsent_as_long_as_nobody_knows_what_is_on_the_server() {
        let (_root, files, mut record) = files("first");
        assert!(!files.is_unsent(&record));
        record.pending = Some(Pending {
            digest: of("second"),
            is_partly: false,
        });
        assert!(files.is_unsent(&record));
    }

    /// Such as a copy of the editor itself, or one under another name.
    #[test]
    fn other_files_beside_the_copy_are_left_alone() {
        let (root, files, record) = files("first");
        let other = files.copy().with_file_name("b.txt");
        fs::write(&other, "x").unwrap();
        assert_eq!(files.remove(), None);
        assert_eq!(fs::read(&other).unwrap(), b"x");
        assert_eq!(all_in(&root), [&*record.id]);
    }

    /// Editors and people give files names of their own.
    #[test]
    fn only_what_was_never_whole_is_removed_at_the_start() {
        let (root, files, record) = files("first");
        let part = part_name().unwrap();
        let folder = files.copy().with_file_name("");
        for name in [&*part, "b.txt", ".projectpane-notes.part"] {
            fs::write(folder.join(name), "x").unwrap();
        }
        fs::write(files.place_of_theirs().with_file_name(&part), "x").unwrap();
        remove_parts(root.path());
        let left = ["a.txt", "b.txt", ".projectpane-notes.part"];
        assert!(left.iter().all(|name| folder.join(name).exists()));
        assert!(!folder.join(&part).exists());
        assert_eq!(all_in(&root), [&*record.id]);
    }

    #[test]
    fn the_version_of_the_server_only_replaces_a_copy_without_anything_new() {
        let (_root, files, record) = files("first");
        fs::write(files.place_of_theirs(), "theirs").unwrap();
        fs::write(files.copy(), "mine").unwrap();
        assert_eq!(files.renew(&record.digest), Ok(false));
        assert_eq!(fs::read(files.copy()).unwrap(), b"mine");

        fs::write(files.copy(), "first").unwrap();
        assert_eq!(files.renew(&record.digest), Ok(true));
        assert_eq!(fs::read(files.copy()).unwrap(), b"theirs");

        // Somebody has removed it.
        fs::write(files.place_of_theirs(), "newer").unwrap();
        fs::remove_file(files.copy()).unwrap();
        assert_eq!(files.renew(&of("theirs")), Ok(true));
        assert_eq!(fs::read(files.copy()).unwrap(), b"newer");
    }

    #[test]
    fn a_rest_of_a_write_is_told_from_something_else() {
        let (_root, files, _) = files("one two three");
        files.take().unwrap();
        files.send().unwrap();
        for (theirs, is_part) in [
            (&b""[..], true),
            (b"one ", true),
            (b"\0\0\0\0two ", true),
            (b"one two three", true),
            (b"one two three ", false),
            (b"two ", false),
            (b"one\0TWO", false),
        ] {
            fs::write(files.place_of_theirs(), theirs).unwrap();
            assert_eq!(files.is_part(), Ok(is_part), "{theirs:?}");
        }
        // Something on this PC has removed what was on its way.
        fs::write(files.place_of_theirs(), "one ").unwrap();
        files.settled();
        assert_eq!(files.is_part(), Ok(false));
    }

    #[test]
    fn nothing_is_lost_when_the_app_crashes_while_it_removes_a_copy() {
        // Nobody had looked yet at what is in it.
        let (root, files, record) = files("new");
        let before = files.beside("before");
        fs::rename(files.copy(), &before).unwrap();
        for what in ["sending", "pending"] {
            fs::write(files.beside(what), "x").unwrap();
        }
        fs::write(files.place_of_theirs(), "x").unwrap();
        files.tidy(&record);
        assert_eq!(fs::read(files.copy()).unwrap(), b"new");
        assert_eq!(all_in(&root), [&*record.id]);

        // An editor has made it again, and the older one is on the server.
        fs::write(&before, "new").unwrap();
        fs::write(files.copy(), "newer").unwrap();
        files.tidy(&record);
        assert_eq!(fs::read(files.copy()).unwrap(), b"newer");
        assert_eq!(all_in(&root), [&*record.id]);

        // It is not.
        fs::write(&before, "other").unwrap();
        files.tidy(&record);
        assert_eq!(fs::read(files.copy()).unwrap(), b"newer");
        assert_eq!(fs::read(&before).unwrap(), b"other");
    }

    impl Files {
        fn place_of_theirs(&self) -> PathBuf {
            Self::place(&self.theirs()).unwrap();
            self.theirs()
        }
    }
}
