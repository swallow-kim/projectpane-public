//! What is on this PC of a file that is edited on a server.
//!
//! An editor has the copy `<id>/<name>` open. Beside that folder are, as long as
//! they are needed:
//! - `<id>.sending` and then `<id>.pending`, what an upload reads, as somebody can
//!   save again while it goes on,
//! - `<id>.theirs/<name>`, what has come from the server. It only becomes the copy
//!   when it is whole and somebody knows what is in it.
//!
//! What somebody has saved can be in the copy, and in what was on its way. It goes
//! when the same is on the server for sure, when the copy has something newer, or
//! when they have thrown away this very version. So every file is removed by
//! `remove_if`, which looks at it first. Nothing else is touched: an editor can
//! have put other files beside the copy, and somebody can have worked at them.
use crate::{
    domain::{Fault, FaultCode},
    persistence::edits::{CopyStamp, Digest, EditRecord, Pending, is_id},
    platform::{
        editors::HEAD,
        file_operations::{PlannedPath, remove_if},
        worker::verbatim,
    },
};
use sha2::{Digest as _, Sha256};
use std::{
    fs::{self, DirEntry, File},
    io::{self, Read, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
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
    /// What was in the copy when it looked like this. A large one is not read
    /// again for every look at it.
    last: Arc<Mutex<Option<(CopyStamp, Digest)>>>,
}

/// What has just been fetched.
pub(super) struct Fetched {
    pub(super) stamp: CopyStamp,
    pub(super) digest: Digest,
    /// How it begins.
    pub(super) head: Vec<u8>,
}

/// What has become of a copy that somebody has thrown away.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Discarded {
    Gone,
    /// Something else is in it by now, and it stays.
    Newer,
    /// A program does not let go of it. This is in it, and nobody wants that.
    Held(Digest),
}

impl Files {
    pub(super) fn of(folder: &Path, record: &EditRecord) -> Self {
        Self {
            folder: folder.to_owned(),
            id: record.id.clone(),
            name: record.name.clone(),
            last: Arc::default(),
        }
    }

    pub(super) async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self) -> Result<T, Fault> + Send + 'static,
    ) -> Result<T, Fault> {
        let files = self.clone();
        on_pc(move || work(&files)).await
    }

    /// Removes what has come from the server.
    pub(super) async fn close(&self) {
        let close = |files: &Self| {
            files.close_theirs();
            Ok(())
        };
        let _ = self.run(close).await;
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

    fn last(&self) -> MutexGuard<'_, Option<(CopyStamp, Digest)>> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How the copy looks now. `None` when there is none.
    pub(super) fn look(&self) -> Result<Option<CopyStamp>, Fault> {
        look(&self.copy())
    }

    /// Whether there is something here that is not on the server, as far as
    /// `record` says. What nobody can read counts as such.
    pub(super) fn is_unsent(&self, record: &EditRecord) -> bool {
        match self.look() {
            Ok(Some(now)) => {
                let content = match self.known(now) {
                    None if now == record.copy && record.is_settled() => return false,
                    None => self.read(now, |_| Ok(())).ok().flatten(),
                    known => known,
                };
                content.is_none_or(|content| !record.may_lose(&content))
            }
            // It can be the only one that is whole.
            Ok(None) => !is_known(&self.beside("pending"), record),
            Err(_) => true,
        }
    }

    /// The same for somebody who does not wait until a large copy is read. So a
    /// save without a change can count until then.
    pub(super) fn seems_unsent(&self, record: &EditRecord, now: Option<CopyStamp>) -> bool {
        let Some(now) = now else {
            return self.is_unsent(record);
        };
        match self.known(now) {
            Some(content) => !record.may_lose(&content),
            None => now != record.copy || !record.is_settled(),
        }
    }

    /// What was in the copy when somebody has read it last, if it still looks the
    /// same.
    fn known(&self, now: CopyStamp) -> Option<Digest> {
        let last = *self.last();
        last.and_then(|(last, content)| (last == now).then_some(content))
    }

    /// Keeps what is in the copy for an upload, if it still looks like `seen`.
    /// `None` when somebody is just writing it, or lets nobody read it.
    pub(super) fn take(&self, seen: CopyStamp) -> Result<Option<Digest>, Fault> {
        if self.look()? != Some(seen) {
            return Ok(None);
        }
        let mut sending = File::create(self.beside("sending"))?;
        self.read(seen, |chunk| sending.write_all(chunk))
    }

    fn read(
        &self,
        seen: CopyStamp,
        each: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<Option<Digest>, Fault> {
        let mut copy = match File::open(self.copy()) {
            Err(error) if is_in_use(&error) => return Ok(None),
            copy => copy?,
        };
        // By the end another file can have its name, too.
        let is_it = |copy: &File| -> Result<bool, Fault> {
            Ok(stamp(&copy.metadata()?) == seen && self.look()? == Some(seen))
        };
        if !is_it(&copy)? {
            return Ok(None);
        }
        let content = match read(&mut copy, each) {
            Err(error) if is_in_use(&error) => return Ok(None),
            content => content?,
        };
        if !is_it(&copy)? {
            return Ok(None);
        }
        *self.last() = Some((seen, content));
        Ok(Some(content))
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

    /// Removes what was on its way, unless it is still needed: to know what is on
    /// the server, or because there is no copy.
    pub(super) fn settled(&self, record: &EditRecord) {
        if !record.is_settled() {
            return;
        }
        let has_copy = matches!(self.look(), Ok(Some(now)) if now.size > 0);
        let _ = remove_if(&self.beside("pending"), |file| {
            Ok(has_copy || record.may_lose(&read(file, |_| Ok(()))?))
        });
    }

    /// Where a file from the server can go. Nothing is there after this.
    pub(super) fn place(&self) -> Result<PlannedPath, Fault> {
        let folder = self.beside("theirs");
        fs::create_dir_all(&folder)?;
        remove(&self.theirs())?;
        PlannedPath::folder(&folder)?.inside(&self.name)
    }

    /// What has come there.
    pub(super) fn fetched(&self) -> Result<Fetched, Fault> {
        let mut file = File::open(self.theirs())?;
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

    /// Somebody looks at it beside the copy. Nothing that they wrote into it
    /// would go anywhere.
    pub(super) fn protect_theirs(&self) -> Result<(), Fault> {
        let mut permissions = fs::metadata(self.theirs())?.permissions();
        permissions.set_readonly(true);
        Ok(fs::set_permissions(self.theirs(), permissions)?)
    }

    /// Whether the version of the server is what a broken write of ours can have
    /// left, that has sent so much at once. Each `piece` of what was on its way is
    /// there, or nothing of it, and then there are zeros if another one came after
    /// it. Only the last one can have been cut off.
    pub(super) fn is_part(&self, piece: u64) -> Result<bool, Fault> {
        let mut theirs = File::open(self.theirs())?;
        let mut ours = match File::open(self.beside("pending")) {
            // Nobody can tell any more.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            ours => ours?,
        };
        let length = theirs.metadata()?.len();
        // No server has ever got more at once.
        if length > ours.metadata()?.len() || !(1..=1 << 20).contains(&piece) {
            return Ok(false);
        }
        let [mut there, mut sent] = [(); 2].map(|()| vec![0; piece as usize]);
        let mut at = 0;
        while at < length {
            let size = piece.min(length - at);
            let (there, sent) = (&mut there[..size as usize], &mut sent[..size as usize]);
            theirs.read_exact(there)?;
            ours.read_exact(sent)?;
            at += size;
            let has_not_come = at < length && there.iter().all(|byte| *byte == 0);
            if there != sent && !has_not_come {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Removes the copy and all that belongs to it when nobody needs what is in
    /// it. Whatever somebody saves from then on is a new file.
    pub(super) fn remove_if_known(&self, record: &EditRecord) -> Result<bool, Fault> {
        self.settled(record);
        let may_go = |file: &mut File| Ok(record.may_lose(&read(file, |_| Ok(()))?));
        if !remove_if(&self.beside("pending"), may_go)? || !self.remove_copy(record)? {
            return Ok(false);
        }
        self.remove_rest();
        Ok(true)
    }

    fn remove_copy(&self, record: &EditRecord) -> Result<bool, Fault> {
        remove_if(&self.copy(), |file| {
            let content = read(file, |_| Ok(()))?;
            // It can look like the one of the last upload without being that.
            *self.last() = Some((stamp(&file.metadata()?), content));
            Ok(record.may_lose(&content))
        })
    }

    /// Removes the copy when it still looks like `version`, which somebody does
    /// not want to have any more.
    pub(super) fn discard(&self, version: Option<CopyStamp>) -> Result<Discarded, Fault> {
        let is_it = |file: &mut File| Ok(Some(stamp(&file.metadata()?)) == version);
        let discarded = match remove_if(&self.copy(), is_it) {
            Ok(true) => Discarded::Gone,
            Ok(false) => return Ok(Discarded::Newer),
            Err(_) if self.look()? != version => return Ok(Discarded::Newer),
            Err(fault) => {
                let version = version.ok_or(fault)?;
                let content = match self.known(version) {
                    None => self.read(version, |_| Ok(()))?,
                    known => known,
                };
                Discarded::Held(content.ok_or_else(|| Fault::new(FaultCode::Busy))?)
            }
        };
        self.remove_rest();
        Ok(discarded)
    }

    /// Removes what is beside the copy, and its folder when nothing is in that.
    fn remove_rest(&self) {
        for what in ["sending", "pending"] {
            let _ = remove(&self.beside(what));
        }
        self.close_theirs();
        let _ = fs::remove_dir(self.folder.join(&self.id));
    }

    /// Nobody compares anything with the version of the server any more.
    pub(super) fn close_theirs(&self) {
        empty(&self.beside("theirs"));
    }

    /// Lets what has come from the server become the copy. Fails to do so when
    /// there is one, as somebody has just saved it.
    pub(super) fn install(&self) -> Result<bool, Fault> {
        let is_new = self.make_copy(&self.theirs())?;
        self.close_theirs();
        Ok(is_new)
    }

    /// Nothing is replaced for that.
    fn make_copy(&self, from: &Path) -> Result<bool, Fault> {
        // Somebody can have removed this folder, too.
        fs::create_dir_all(self.folder.join(&self.id))?;
        let is_new = put_new(from, &self.copy())?;
        if is_new {
            // It can look like the one before it.
            *self.last() = None;
        }
        Ok(is_new)
    }

    /// The same for a copy that is there, if nobody needs what is in that. An
    /// editor can also keep it.
    pub(super) fn renew(&self, record: &EditRecord) -> Result<bool, Fault> {
        match self.remove_copy(record) {
            Ok(true) => self.install(),
            Err(fault) if ![FaultCode::AccessDenied, FaultCode::IoError].contains(&fault.code) => {
                Err(fault)
            }
            _ => Ok(false),
        }
    }

    /// Makes the copy again from what was on its way when it is gone and nobody
    /// can be sure that the server has this.
    pub(super) fn restore(&self, record: &EditRecord) -> Result<(), Fault> {
        let pending = self.beside("pending");
        if self.look()?.is_some() || is_known(&pending, record) {
            return Ok(());
        }
        // It still tells whose the half of a file on the server is.
        let sending = self.beside("sending");
        fs::copy(&pending, &sending)?;
        self.make_copy(&sending)?;
        Ok(())
    }

    /// Ends what an app that is gone was just doing with these files.
    pub(super) fn tidy(&self, record: &EditRecord) -> Result<(), Fault> {
        self.close_theirs();
        self.restore(record)?;
        if self.look()?.is_some() {
            let _ = remove(&self.beside("sending"));
        }
        self.settled(record);
        Ok(())
    }

    /// For a `record` that is not the newest one. Nobody knows what has come to
    /// the server since then, or what was saved.
    pub(super) fn doubt(&self, record: &mut EditRecord) {
        if record.pending.is_none() {
            let digest = digest(&self.beside("pending")).unwrap_or(record.digest);
            let piece = None;
            record.pending = Some(Pending { digest, piece });
        }
    }
}

/// The files that somebody can have saved and of which nothing is written down,
/// by their way from `folder`. `records` are all that are known. What is known to
/// come from a server is removed.
pub(super) fn find_lost(folder: &Path, records: &[EditRecord]) -> Vec<PathBuf> {
    let mut lost = Vec::new();
    for entry in entries(folder) {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let (id, what) = match name.split_once('.') {
            Some((id, what)) => (id, what),
            None => (&*name, ""),
        };
        let record = records.iter().find(|record| record.id == id);
        // Not through a link.
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        match what {
            _ if !is_id(id) => {}
            "theirs" if is_folder && record.is_none() => empty(&entry.path()),
            "" if is_folder && record.is_none() => {
                lost.extend(
                    entries(&entry.path()).map(|file| Path::new(id).join(file.file_name())),
                );
                // Only when nothing is in it.
                let _ = fs::remove_dir(entry.path());
            }
            // Whatever is in the folder is newer.
            "sending" | "pending"
                if entries(&folder.join(id)).next().is_none()
                    && !record.is_some_and(|record| is_known(&entry.path(), record)) =>
            {
                lost.push(name.into());
            }
            _ => {}
        }
    }
    lost
}

/// Whether nobody needs what is in a file, or there is none.
fn is_known(path: &Path, record: &EditRecord) -> bool {
    match digest(path) {
        Ok(digest) => record.may_lose(&digest),
        Err(fault) => fault.code == FaultCode::NotFound,
    }
}

fn entries(folder: &Path) -> impl Iterator<Item = DirEntry> + use<> {
    fs::read_dir(folder).into_iter().flatten().flatten()
}

/// Removes a folder with files from a server.
fn empty(folder: &Path) {
    for file in entries(folder) {
        let _ = remove(&file.path());
    }
    let _ = fs::remove_dir(folder);
}

/// How a file looks now. `None` when there is none.
pub(super) fn look(path: &Path) -> Result<Option<CopyStamp>, Fault> {
    match fs::metadata(path) {
        Ok(about) if about.is_file() => Ok(Some(stamp(&about))),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Removes one of the files that `find_lost` has found, as somebody has thrown it
/// away, when it still looks like `version`. What was on its way to the server with
/// the same in it goes as well. Tells what there is to show instead of it, or
/// `None` when it looks differently.
pub(super) fn discard(
    folder: &Path,
    name: &Path,
    version: CopyStamp,
) -> Result<Option<Vec<PathBuf>>, Fault> {
    let mut unwanted = None;
    let is_gone = remove_if(&folder.join(name), |file| {
        let is_it = stamp(&file.metadata()?) == version;
        if is_it {
            unwanted = Some(read(file, |_| Ok(()))?);
        }
        Ok(is_it)
    })?;
    if !is_gone {
        return Ok(None);
    }
    let first = name.iter().next().unwrap_or_default().to_string_lossy();
    let id = first.split('.').next().unwrap_or_default();
    let is_unwanted = |file: &mut File| Ok(Some(read(file, |_| Ok(()))?) == unwanted);
    let mut left = ["sending", "pending"]
        .map(|what| PathBuf::from(format!("{id}.{what}")))
        .to_vec();
    left.retain(|name| remove_if(&folder.join(name), is_unwanted) != Ok(true));
    // Only when nothing is in it.
    let _ = fs::remove_dir(folder.join(id));
    if entries(&folder.join(id)).next().is_some() {
        left.clear();
    }
    Ok(Some(left))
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

/// Removes a file of our own, or one that somebody has thrown away.
fn remove(path: &Path) -> Result<(), Fault> {
    remove_if(path, |_| Ok(true)).map(drop)
}

/// Gives a file another name if nothing has that.
fn put_new(from: &Path, to: &Path) -> Result<bool, Fault> {
    let wide = |path: &Path| -> io::Result<Vec<u16>> {
        let path = verbatim(path).ok_or(io::ErrorKind::InvalidInput)?;
        Ok(path.into_iter().chain([0]).collect())
    };
    let names = (wide(from)?, wide(to)?);
    // SAFETY: both end with a NUL and live until it returns.
    if unsafe { MoveFileExW(names.0.as_ptr(), names.1.as_ptr(), 0) } != 0 {
        return Ok(true);
    }
    match io::Error::last_os_error() {
        error if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        error => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::remote::RemotePath;
    use std::{
        fs::OpenOptions,
        os::windows::fs::OpenOptionsExt,
        sync::atomic::{AtomicBool, Ordering},
        thread,
        time::{Duration, Instant, SystemTime},
    };
    use tempfile::{TempDir, tempdir};

    const ID: &str = "00000000-0000-4000-8000-000000000001";

    /// The digest of some content.
    fn of(content: impl AsRef<[u8]>) -> Digest {
        Digest(Sha256::digest(content).into())
    }

    /// A copy with this in it, as it came from the server.
    fn files(content: &str) -> (TempDir, Files, EditRecord) {
        let root = tempdir().unwrap();
        let mut record = EditRecord {
            id: ID.into(),
            path: RemotePath::parse("sftp://web/srv/a.txt").unwrap().unwrap(),
            address: String::new(),
            name: "a.txt".into(),
            to: None,
            place: of(""),
            size: None,
            mtime: None,
            digest: of(content),
            is_broken: false,
            copy: CopyStamp {
                size: 0,
                modified: 0,
            },
            unwanted: None,
            uploaded_at_ms: None,
            pending: None,
            ended_at_ms: None,
        };
        let files = Files::of(root.path(), &record);
        files.fetch(content);
        // It has the time of the file on the server. Whoever saves something else
        // right after this would not get another one otherwise.
        set_time(&files.theirs(), 1_600_000_000);
        assert_eq!(files.install(), Ok(true));
        record.copy = files.look().unwrap().unwrap();
        (root, files, record)
    }

    fn set_time(path: &Path, seconds: u64) {
        let file = OpenOptions::new().write(true).open(path).unwrap();
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
        file.set_modified(time).unwrap();
    }

    fn all_in(root: &TempDir) -> Vec<String> {
        let entries = entries(root.path());
        let names = entries.map(|entry| entry.file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }

    fn alone(path: &Path) -> File {
        let mut options = OpenOptions::new();
        options.write(true).share_mode(0).open(path).unwrap()
    }

    /// Word keeps a document open like this.
    fn held(path: &Path) -> File {
        let mut options = OpenOptions::new();
        options.read(true).share_mode(1).open(path).unwrap()
    }

    impl Files {
        /// This has come from the server.
        fn fetch(&self, content: impl AsRef<[u8]>) {
            self.place().unwrap();
            fs::write(self.theirs(), content).unwrap();
        }

        /// This goes to the server.
        fn sends(&self, content: impl AsRef<[u8]>) {
            fs::write(self.copy(), content).unwrap();
            let now = self.look().unwrap().unwrap();
            self.take(now).unwrap().unwrap();
            self.send().unwrap();
        }

        fn pending(&self) -> Option<Vec<u8>> {
            fs::read(self.beside("pending")).ok()
        }
    }

    /// Nobody knows what has become of an upload of this.
    fn unheard(record: &EditRecord, content: &str) -> EditRecord {
        let (digest, piece) = (of(content), None);
        EditRecord {
            pending: Some(Pending { digest, piece }),
            ..record.clone()
        }
    }

    /// Whoever wants to remove something has to ask what is in it.
    #[test]
    fn nothing_goes_but_by_the_functions_that_look_at_it() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
        let source = |file: &str| {
            let source = fs::read_to_string(format!("{folder}/{file}")).unwrap();
            let source: String = source.split_whitespace().collect();
            let source = source.split("#[cfg(test)]modtests{").next();
            source.unwrap().to_owned()
        };
        let here = source("services/remote/edit_copies.rs");
        assert_eq!(here.matches("=>remove_if(path,|_|Ok(true))").count(), 0);
        assert_eq!(here.matches("remove_if(path,|_|Ok(true))").count(), 1);
        for file in ["edit_copies", "edit_upload", "edits"] {
            let source = source(&format!("services/remote/{file}.rs"));
            for request in ["remove_file(", "remove_dir_all(", "fs::write("] {
                assert!(!source.contains(request), "{request} in {file}");
            }
        }
    }

    #[test]
    fn what_is_sent_is_what_was_in_the_copy_at_that_moment() {
        let (_root, files, record) = files("first");
        assert_eq!(files.take(record.copy), Ok(Some(of("first"))));
        fs::write(files.copy(), "second").unwrap();

        let sent = files.send().unwrap();
        assert_eq!(files.pending_size(), Some(5));
        let mut content = String::new();
        let mut sent = sent.read().unwrap();
        sent.read_to_string(&mut content).unwrap();
        assert_eq!(content, "first");
        drop(sent);
        files.settled(&record);
        assert_eq!(files.pending_size(), None);
    }

    /// Somebody has saved again since the look at it.
    #[test]
    fn only_what_was_seen_is_taken() {
        let (_root, files, record) = files("first");
        fs::write(files.copy(), "").unwrap();
        assert_eq!(files.take(record.copy), Ok(None));
        fs::remove_file(files.copy()).unwrap();
        assert_eq!(files.take(record.copy), Ok(None));
    }

    /// An editor saves over and over while the copy is read.
    #[test]
    fn what_is_sent_is_never_of_two_saves() {
        let (_root, files, _) = files("");
        let (copy, is_over) = (files.copy(), Arc::new(AtomicBool::new(false)));
        // Each has its own length and its own content.
        let save = |version: u8| vec![version; CHUNK + usize::from(version)];
        let ends = is_over.clone();
        let editor = thread::spawn(move || {
            for version in (1..=u8::MAX).cycle() {
                if ends.load(Ordering::Relaxed) {
                    return;
                }
                fs::write(&copy, save(version)).unwrap();
                // Some follow at once, and others leave the time to read it.
                thread::sleep(Duration::from_millis(u64::from(version % 8) * 40));
            }
        });
        let begun = Instant::now();
        let (mut taken, mut refused) = (0, 0);
        // Both have to happen, or this would say nothing.
        while taken < 5 || refused < 5 {
            assert!(begun.elapsed() < Duration::from_secs(60), "{taken}");
            let now = files.look().unwrap().unwrap();
            let Some(digest) = files.take(now).unwrap() else {
                refused += 1;
                continue;
            };
            let sent = fs::read(files.beside("sending")).unwrap();
            assert_eq!((sent.len() as u64, of(&sent)), (now.size, digest));
            // It can have been emptied for the next one.
            if let Some(version) = sent.first() {
                assert!(sent == save(*version), "a part of each of two");
                taken += 1;
            }
        }
        is_over.store(true, Ordering::Relaxed);
        editor.join().unwrap();
    }

    #[test]
    fn a_copy_that_a_program_has_alone_is_not_taken() {
        let (_root, files, record) = files("first");
        fs::write(files.copy(), "other").unwrap();
        let now = files.look().unwrap().unwrap();
        let editor = alone(&files.copy());
        assert_eq!(files.take(now), Ok(None));
        // Nobody can say that there is nothing new in it.
        assert!(files.is_unsent(&record));
        drop(editor);
        // Excel lets others open it, but not read all of it.
        let mut options = OpenOptions::new();
        let excel = options.write(true).open(files.copy()).unwrap();
        excel.lock().unwrap();
        assert_eq!(files.take(now), Ok(None));
        drop(excel);
        assert_eq!(files.take(now), Ok(Some(of("other"))));
    }

    /// The closing app looks at it all the time, and it can be large.
    #[test]
    fn a_copy_is_read_once_for_all_looks_at_it() {
        let (_root, files, record) = files("first");
        // The same content, with another time.
        set_time(&files.copy(), 1_700_000_000);
        let now = files.look().unwrap();
        assert!(files.seems_unsent(&record, now));
        assert!(!files.is_unsent(&record));
        assert!(!files.seems_unsent(&record, now));
        // Nobody can read it now.
        let _editor = alone(&files.copy());
        assert!(!files.is_unsent(&record));
    }

    #[test]
    fn a_copy_with_something_new_is_not_removed() {
        let (root, files, record) = files("first");
        fs::write(files.copy(), "other").unwrap();
        assert!(files.is_unsent(&record));
        assert_eq!(files.remove_if_known(&record), Ok(false));
        assert_eq!(fs::read(files.copy()).unwrap(), b"other");
        assert_eq!(all_in(&root), [ID]);

        // By then it is there, but nobody knows whether it is whole.
        let (digest, is_broken) = (of("other"), true);
        let mut sent = EditRecord {
            digest,
            is_broken,
            ..record
        };
        assert!(files.is_unsent(&sent));
        assert_eq!(files.remove_if_known(&sent), Ok(false));
        sent.settle();
        assert_eq!(files.remove_if_known(&sent), Ok(true));
        assert_eq!(all_in(&root), [""; 0]);
        // It is gone already.
        assert_eq!(files.remove_if_known(&sent), Ok(true));
    }

    /// Some programs keep the time of a file, and its size can be the same.
    #[test]
    fn a_copy_that_only_looks_the_same_is_not_removed() {
        let (_root, files, record) = files("first");
        fs::write(files.copy(), "other").unwrap();
        set_time(&files.copy(), 1_600_000_000);
        assert_eq!(files.look(), Ok(Some(record.copy)));
        assert_eq!(files.remove_if_known(&record), Ok(false));
        // From now on it counts as what it is.
        assert!(files.is_unsent(&record));
        assert!(files.seems_unsent(&record, Some(record.copy)));
        files.fetch("theirs");
        assert_eq!(files.renew(&record), Ok(false));
        assert_eq!(fs::read(files.copy()).unwrap(), b"other");
    }

    /// Somebody has changed it on the server within the same second.
    #[test]
    fn a_fetched_copy_is_not_taken_for_the_one_before_it() {
        let (_root, files, mut record) = files("first");
        assert_eq!(files.take(record.copy), Ok(Some(of("first"))));
        files.fetch("other");
        set_time(&files.theirs(), 1_600_000_000);
        assert_eq!(files.renew(&record), Ok(true));
        assert_eq!(files.look(), Ok(Some(record.copy)));
        record.digest = of("other");
        assert!(!files.is_unsent(&record));
        assert!(!files.seems_unsent(&record, Some(record.copy)));
        assert_eq!(files.remove_if_known(&record), Ok(true));
    }

    #[test]
    fn a_copy_that_a_program_does_not_let_go_of_stays() {
        let (_root, files, record) = files("first");
        files.fetch("theirs");
        for open in [alone, held] {
            let editor = open(&files.copy());
            files.remove_if_known(&record).unwrap_err();
            assert_eq!(files.renew(&record), Ok(false));
            drop(editor);
        }
        assert_eq!(fs::read(files.copy()).unwrap(), b"first");
    }

    #[test]
    fn what_stays_of_a_discarded_copy_is_known_later() {
        let (root, files, mut record) = files("first");
        files.sends("unwanted");
        let version = files.look().unwrap();
        let word = held(&files.copy());
        let Ok(Discarded::Held(content)) = files.discard(version) else {
            panic!("it is gone");
        };
        drop(word);
        assert_eq!(content, of("unwanted"));
        record.unwanted = Some(content);
        assert!(!files.is_unsent(&record));
        assert_eq!(files.remove_if_known(&record), Ok(true));
        assert_eq!(all_in(&root), [""; 0]);
    }

    /// The person has only seen the one before it.
    #[test]
    fn a_save_after_the_question_is_not_discarded() {
        let (_root, files, _) = files("first");
        fs::write(files.copy(), "unwanted").unwrap();
        let version = files.look().unwrap();
        fs::write(files.copy(), "somebody needs this").unwrap();
        assert_eq!(files.discard(version), Ok(Discarded::Newer));
        // There was none at all.
        assert_eq!(files.discard(None), Ok(Discarded::Newer));
        // And while it is saved.
        let editor = alone(&files.copy());
        assert_eq!(files.discard(version), Ok(Discarded::Newer));
        let now = files.look().unwrap();
        files.discard(now).unwrap_err();
        drop(editor);
        assert_eq!(files.discard(now), Ok(Discarded::Gone));
        assert!(!files.copy().exists());
    }

    /// The end of an upload is not known, or it broke in the middle.
    #[test]
    fn a_copy_is_unsent_as_long_as_nobody_knows_what_is_on_the_server() {
        let (_root, files, record) = files("first");
        assert!(!files.is_unsent(&record));
        let record = unheard(&record, "second");
        assert!(files.is_unsent(&record));
        assert_eq!(files.remove_if_known(&record), Ok(false));
    }

    /// Such as a copy of the editor itself, or one under another name.
    #[test]
    fn other_files_beside_the_copy_are_left_alone() {
        let (root, files, record) = files("first");
        for name in ["b.txt", ".projectpane-0123456789abcdef.part"] {
            fs::write(files.copy().with_file_name(name), "x").unwrap();
        }
        files.tidy(&record).unwrap();
        assert_eq!(files.remove_if_known(&record), Ok(true));
        let folder = root.path().join(ID);
        assert_eq!(entries(&folder).count(), 2);
        // Somebody knows whose they are.
        assert_eq!(find_lost(root.path(), &[record]), Vec::<PathBuf>::new());
        assert_eq!(entries(&folder).count(), 2);
    }

    /// The list of edits is gone, and only these files are there.
    #[test]
    fn files_of_which_nothing_is_written_down_are_found() {
        let (root, files, _) = files("first");
        files.sends("second");
        files.fetch("theirs");
        let other = ID.replace('1', "2");
        for what in ["pending", "sending"] {
            fs::write(root.path().join(format!("{other}.{what}")), "x").unwrap();
        }
        fs::create_dir(root.path().join(ID.replace('1', "3"))).unwrap();
        for name in ["index.json", "index.json.damaged-1"] {
            fs::write(root.path().join(name), "x").unwrap();
        }

        let mut lost = find_lost(root.path(), &[]);

        lost.sort();
        let copy = Path::new(ID).join("a.txt");
        let beside = ["pending", "sending"].map(|what| format!("{other}.{what}").into());
        assert_eq!(lost, [&[copy][..], &beside].concat());
        // What has come from a server is there still, and so is an empty folder
        // in no need of anybody.
        assert!(!files.theirs().exists());
        assert!(!root.path().join(ID.replace('1', "3")).exists());
        assert_eq!(fs::read(files.copy()).unwrap(), b"second");
    }

    /// Nobody has seen what was on its way.
    #[test]
    fn only_what_somebody_has_seen_goes_with_a_discarded_file() {
        let (root, files, _) = files("first");
        files.sends("second");
        let beside = files.copy().with_file_name("b.txt");
        fs::write(&beside, "of the editor").unwrap();
        fs::write(files.copy(), "third, and longer").unwrap();
        let copy = Path::new(ID).join("a.txt");
        let discard = |name: &Path, version| discard(root.path(), name, version);

        let version = files.look().unwrap().unwrap();
        fs::write(files.copy(), "of another program").unwrap();
        assert_eq!(discard(&copy, version), Ok(None));
        let version = files.look().unwrap().unwrap();
        // Something newer is in the folder still.
        assert_eq!(discard(&copy, version), Ok(Some(Vec::new())));
        assert!(!files.copy().exists());
        let version = look(&beside).unwrap().unwrap();
        let pending = PathBuf::from(format!("{ID}.pending"));
        let beside = Path::new(ID).join("b.txt");
        assert_eq!(discard(&beside, version), Ok(Some(vec![pending.clone()])));
        assert_eq!(all_in(&root), [format!("{ID}.pending")]);
        let version = look(&root.path().join(&pending)).unwrap().unwrap();
        assert_eq!(discard(&pending, version), Ok(Some(Vec::new())));
        assert_eq!(all_in(&root), Vec::<String>::new());
    }

    #[test]
    fn what_was_on_its_way_goes_with_a_discarded_file_that_is_the_same() {
        let (root, files, _) = files("first");
        files.sends("second");
        fs::copy(files.beside("pending"), files.beside("sending")).unwrap();
        let version = files.look().unwrap().unwrap();

        let left = discard(root.path(), &Path::new(ID).join("a.txt"), version);

        assert_eq!(left, Ok(Some(Vec::new())));
        assert_eq!(all_in(&root), Vec::<String>::new());
    }

    #[test]
    fn the_version_of_the_server_only_replaces_a_copy_without_anything_new() {
        let (root, files, mut record) = files("first");
        files.fetch("theirs");
        fs::write(files.copy(), "mine").unwrap();
        assert_eq!(files.renew(&record), Ok(false));
        assert_eq!(fs::read(files.copy()).unwrap(), b"mine");

        fs::write(files.copy(), "first").unwrap();
        assert_eq!(files.renew(&record), Ok(true));
        assert_eq!(fs::read(files.copy()).unwrap(), b"theirs");
        assert_eq!(all_in(&root), [ID]);

        // Somebody has removed it, and its folder.
        record.digest = of("theirs");
        files.fetch("newer");
        fs::remove_dir_all(files.copy().parent().unwrap()).unwrap();
        assert_eq!(files.renew(&record), Ok(true));
        assert_eq!(fs::read(files.copy()).unwrap(), b"newer");
        // Somebody has saved just now.
        files.fetch("still newer");
        assert_eq!(files.install(), Ok(false));
        assert_eq!(fs::read(files.copy()).unwrap(), b"newer");
    }

    #[test]
    fn a_rest_of_a_write_is_told_from_something_else() {
        let (_root, files, record) = files("");
        // It is sent four bytes at a time.
        files.sends("one two three.");
        for (theirs, is_part) in [
            (&b""[..], true),
            (b"on", true),
            (b"one ", true),
            (b"\0\0\0\0two ", true),
            (b"\0\0\0\0two \0\0\0\0e.", true),
            (b"one two three.", true),
            (b"one two three. ", false),
            (b"two ", false),
            (b"one TWO ", false),
            // Nothing comes after these, so nobody can have sent that.
            (b"\0\0\0\0", false),
            (b"one \0\0", false),
            (b"one two \0\0\0\0", false),
            // No piece begins or ends there.
            (b"\0\0e two ", false),
            (b"one \0\0o thr", false),
        ] {
            files.fetch(theirs);
            assert_eq!(files.is_part(4), Ok(is_part), "{theirs:?}");
        }
        files.fetch("one ");
        for piece in [0, u64::MAX] {
            assert_eq!(files.is_part(piece), Ok(false));
        }
        // Something on this PC has removed what was on its way.
        files.settled(&record);
        assert_eq!(files.pending(), None);
        assert_eq!(files.is_part(4), Ok(false));
    }

    /// Somebody, or a virus scanner, has removed the copy.
    #[test]
    fn what_was_on_its_way_becomes_the_copy_when_that_is_gone() {
        let (root, files, record) = files("first");
        files.sends("second");
        fs::remove_dir_all(files.copy().parent().unwrap()).unwrap();
        let broken = unheard(&record, "second");
        // The upload has changed nothing, or nobody knows, or it broke.
        for record in [&record, &broken] {
            files.settled(record);
            assert_eq!(files.pending().unwrap(), b"second");
            assert!(files.is_unsent(record));
            assert_eq!(files.remove_if_known(record), Ok(false));
        }

        files.tidy(&broken).unwrap();

        assert_eq!(fs::read(files.copy()).unwrap(), b"second");
        // It is still needed to tell whose the half on the server is.
        assert_eq!(files.pending().unwrap(), b"second");
        files.tidy(&record).unwrap();
        assert_eq!(files.pending(), None);
        assert!(files.is_unsent(&record));

        // It has arrived, and that is known.
        files.sends("second");
        fs::remove_dir_all(files.copy().parent().unwrap()).unwrap();
        let digest = of("second");
        let sent = EditRecord { digest, ..record };
        assert!(!files.is_unsent(&sent));
        files.tidy(&sent).unwrap();
        assert!(!files.copy().exists());
        assert_eq!(files.remove_if_known(&sent), Ok(true));
        assert_eq!(all_in(&root), [""; 0]);
    }

    #[test]
    fn nothing_but_the_copy_stays_of_an_app_that_is_gone() {
        let (root, files, record) = files("first");
        files.sends("second");
        fs::write(files.beside("sending"), "x").unwrap();
        files.fetch("x");
        let part = files.theirs().with_file_name("x.part");
        fs::write(part, "x").unwrap();
        files.protect_theirs().unwrap();

        files.tidy(&record).unwrap();

        assert_eq!(fs::read(files.copy()).unwrap(), b"second");
        assert_eq!(all_in(&root), [ID]);
    }

    /// Nobody can write into it by mistake, and it goes all the same.
    #[test]
    fn what_is_shown_beside_the_copy_is_not_edited() {
        let (root, files, _) = files("first");
        files.fetch("theirs");
        files.protect_theirs().unwrap();
        fs::write(files.theirs(), "mine").unwrap_err();
        files.place().unwrap();
        files.fetch("newer");
        files.protect_theirs().unwrap();
        files.close_theirs();
        assert_eq!(all_in(&root), [ID]);
    }

    #[test]
    fn an_older_list_makes_no_copy_go() {
        let (_root, files, record) = files("first");
        let mut old = record.clone();
        files.doubt(&mut old);
        assert!(files.is_unsent(&old));
        assert_eq!(files.remove_if_known(&old), Ok(false));
        // What was on its way is what can be there by now.
        files.sends("second");
        let mut old = record.clone();
        files.doubt(&mut old);
        assert_eq!(old.pending.unwrap().digest, of("second"));
        // It says so itself.
        let mut older = unheard(&record, "third");
        files.doubt(&mut older);
        assert_eq!(older.pending.unwrap().digest, of("third"));
    }
}
