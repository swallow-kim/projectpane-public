//! What the app asks a server, and what its answers mean here.
use super::logins::Session;
use crate::{
    domain::{EntryKind, Fault, FaultCode},
    platform::worker::{RemoteRow, RemoteStat},
};
use russh_sftp::{
    client::error::Error,
    protocol::{File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, StatusCode},
};
use std::{
    collections::HashMap,
    mem,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::{
    runtime,
    sync::{OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
};

/// Extensions of OpenSSH, by which a server copies files itself, puts one file
/// in the place of another, and gives a file a second name.
pub(super) const COPY_DATA: &str = "copy-data";
pub(super) const POSIX_RENAME: &str = "posix-rename@openssh.com";
pub(super) const HARDLINK: &str = "hardlink@openssh.com";
/// Servers with this one do one thing after the other, and never replace a file
/// by the usual way to rename one.
pub(super) const FSYNC: &str = "fsync@openssh.com";
pub(super) const STATVFS: &str = "statvfs@openssh.com";

/// As many files and folders fit into a job at once.
pub(super) const MOST: usize = 500_000;
/// After as many answers without a new name a folder has no end.
pub(super) const IN_VAIN: usize = 16;

pub(super) fn fault(error: Error) -> Fault {
    Fault::new(match error {
        Error::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => FaultCode::NotFound,
            StatusCode::PermissionDenied => FaultCode::AccessDenied,
            StatusCode::OpUnsupported => FaultCode::UnsupportedProvider,
            StatusCode::NoConnection | StatusCode::ConnectionLost => FaultCode::RemoteDisconnected,
            // That is no answer to a question.
            StatusCode::Ok => FaultCode::ProtocolError,
            StatusCode::Eof | StatusCode::Failure | StatusCode::BadMessage => FaultCode::IoError,
        },
        Error::Timeout => FaultCode::Timeout,
        Error::Limited(_) => FaultCode::PayloadLimit,
        Error::UnexpectedPacket => FaultCode::ProtocolError,
        // The client says both when the connection is gone.
        Error::IO(_) | Error::UnexpectedBehavior(_) => FaultCode::RemoteDisconnected,
    })
}

/// Whether the server has clearly not done what it was asked for. After anything
/// else nobody knows.
pub(super) fn is_refusal(error: &Error) -> bool {
    match error {
        Error::Status(status) => !matches!(
            status.status_code,
            // The first two are no answers to a request that changes something.
            StatusCode::Ok
                | StatusCode::Eof
                | StatusCode::NoConnection
                | StatusCode::ConnectionLost
        ),
        // The client has not even sent it.
        Error::Limited(_) => true,
        Error::IO(_) | Error::Timeout | Error::UnexpectedPacket | Error::UnexpectedBehavior(_) => {
            false
        }
    }
}

/// The same for the name that something new should get.
pub(super) fn about_name(error: Error) -> Fault {
    match &error {
        // It is too long, or this disk has no such names.
        Error::Status(status) if status.status_code == StatusCode::BadMessage => {
            Fault::new(FaultCode::NameNotAllowed)
        }
        _ => fault(error),
    }
}

/// Whether it is about more than the request that failed.
pub(super) fn is_about_all(fault: &Fault) -> bool {
    matches!(
        fault.code,
        FaultCode::RemoteDisconnected | FaultCode::Timeout
    )
}

pub(super) fn row(file: File) -> RemoteRow {
    let mut stat = stat(&file.attrs);
    if file.attrs.permissions.unwrap_or_default() & TYPE == 0 {
        // Some servers only tell it in the line for people.
        stat.kind = match file.longname.bytes().next() {
            Some(b'd') => EntryKind::Folder,
            Some(b'-') => EntryKind::File,
            Some(b'l') => EntryKind::Link,
            _ => EntryKind::Unknown,
        };
    }
    RemoteRow {
        name: file.filename.into_bytes(),
        stat,
    }
}

pub(super) fn stat(attributes: &FileAttributes) -> RemoteStat {
    RemoteStat {
        kind: kind(attributes.permissions.unwrap_or_default()),
        // There is always a bit for what it is, so this one says nothing.
        mode: attributes.permissions.filter(|mode| *mode != 0),
        size: attributes.size,
        modified: attributes.mtime,
    }
}

/// Whether it is a file. Some servers do not tell what it is.
pub(super) fn is_file(attributes: &FileAttributes) -> bool {
    let mode = attributes.permissions.unwrap_or_default();
    mode & TYPE == 0 || kind(mode) == EntryKind::File
}

/// What a link says about where it leads.
pub(super) fn text(answer: Name) -> Result<SftpString, Fault> {
    let text = answer.files.into_iter().next().map(|file| file.filename);
    text.ok_or_else(|| Fault::new(FaultCode::ProtocolError))
}

/// The bits of the permissions that tell the type.
const TYPE: u32 = 0o170_000;

fn kind(mode: u32) -> EntryKind {
    match mode & TYPE {
        0o040_000 => EntryKind::Folder,
        0o100_000 => EntryKind::File,
        0o120_000 => EntryKind::Link,
        _ => EntryKind::Unknown,
    }
}

/// There is nothing more to read.
fn is_end(error: &Error) -> bool {
    matches!(error, Error::Status(status) if status.status_code == StatusCode::Eof)
}

/// A folder or a file that is open on the server until this is dropped.
pub(super) struct Opened {
    pub(super) session: Arc<Session>,
    path: SftpString,
    handle: SftpHandle,
    is_closed: AtomicBool,
    is_changed: AtomicBool,
    /// Who owns it, when the server has told that.
    owner: Mutex<Option<(u32, u32)>>,
}

impl Opened {
    pub(super) async fn folder(
        session: Arc<Session>,
        path: impl Into<SftpString>,
    ) -> Result<Self, Fault> {
        let (asked, path) = (session.clone(), path.into());
        let folder = path.clone();
        let open = async move { asked.sftp.opendir(folder).await.map_err(fault) };
        Self::when(session, path, open).await
    }

    /// Opens a file to read it.
    pub(super) async fn file(
        session: Arc<Session>,
        path: impl Into<SftpString>,
    ) -> Result<Self, Fault> {
        let (asked, path) = (session.clone(), path.into());
        let file = path.clone();
        let open = async move {
            let (read, nothing) = (OpenFlags::READ, FileAttributes::empty());
            asked.sftp.open(file, read, nothing).await.map_err(fault)
        };
        Self::when(session, path, open).await
    }

    /// This can be given up at any time. The server may still open it then, and
    /// it is closed at once.
    pub(super) async fn when<E: From<Fault> + Send + 'static>(
        session: Arc<Session>,
        path: SftpString,
        open: impl Future<Output = Result<Handle, E>> + Send + 'static,
    ) -> Result<Self, E> {
        let opening = tokio::spawn(async move {
            let handle = open.await?.handle;
            Ok(Self {
                session,
                path,
                handle,
                is_closed: AtomicBool::new(false),
                is_changed: AtomicBool::new(false),
                owner: Mutex::default(),
            })
        });
        let gone = |_| E::from(Fault::new(FaultCode::Cancelled));
        opening.await.map_err(gone)?
    }

    /// The next names in a folder, in no order, or `None` at the end. Some
    /// servers tell that by an answer without any.
    async fn names(&self) -> Result<Option<Vec<File>>, Fault> {
        match self.session.sftp.readdir(self.handle.clone()).await {
            Ok(names) => Ok(Some(names.files).filter(|files| !files.is_empty())),
            Err(error) if is_end(&error) => Ok(None),
            Err(error) => Err(fault(error)),
        }
    }

    /// Fails when nobody may know what is in a folder. OpenSSH leaves out all
    /// that it may not ask about, so it seems to be empty.
    async fn may_enter(&self) -> Result<(), Fault> {
        let itself = self.session.sftp.lstat(self.path.join(".")).await;
        match itself.map_err(fault) {
            Err(fault) if fault.code == FaultCode::AccessDenied => Err(fault),
            Err(fault) if is_about_all(&fault) => Err(fault),
            _ => Ok(()),
        }
    }

    /// Up to `length` bytes of a file, from `at` on, or `None` at the end. Some
    /// servers give fewer than there are.
    pub(super) async fn read(&self, at: u64, length: u64) -> Result<Option<Vec<u8>>, Fault> {
        let handle = self.handle.clone();
        match self.session.sftp.read(handle, at, length as u32).await {
            Ok(data) if data.data.len() as u64 > length => {
                Err(Fault::new(FaultCode::ProtocolError))
            }
            Ok(data) => Ok(Some(data.data)),
            Err(error) if is_end(&error) => Ok(None),
            Err(error) => Err(fault(error)),
        }
    }

    pub(super) fn handle(&self) -> SftpHandle {
        self.handle.clone()
    }

    /// From now on something may have been written into it.
    pub(super) fn begins_to_change(&self) {
        self.is_changed.store(true, Ordering::Relaxed);
    }

    /// Whether something may have been written into it.
    pub(super) fn is_changed(&self) -> bool {
        self.is_changed.load(Ordering::Relaxed)
    }

    pub(super) async fn stat(&self) -> Result<FileAttributes, Fault> {
        let told = self.session.sftp.fstat(self.handle.clone()).await;
        let told = told.map_err(fault)?.attrs;
        *self.owner.lock().unwrap_or_else(PoisonError::into_inner) = told.uid.zip(told.gid);
        Ok(told)
    }

    /// As it was told the last time, unless somebody has given the file away
    /// since.
    pub(super) fn owner(&self) -> Option<(u32, u32)> {
        *self.owner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn forget_owner(&self) {
        *self.owner.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    pub(super) fn is_open(&self) -> bool {
        !self.is_closed.load(Ordering::Relaxed)
    }

    /// Some servers say only now that a file could not be written.
    pub(super) async fn close(&self) -> Result<(), Fault> {
        // Not twice, as the next file can have the same handle by then.
        if self.is_closed.swap(true, Ordering::Relaxed) {
            return Ok(());
        }
        let closed = self.session.sftp.close(self.handle.clone()).await;
        closed.map(drop).map_err(fault)
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        let (session, handle) = (self.session.clone(), mem::take(&mut self.handle));
        if !*self.is_closed.get_mut()
            && let Ok(runtime) = runtime::Handle::try_current()
        {
            runtime.spawn(async move { session.sftp.close(handle).await });
        }
    }
}

/// How much the names are that a job keeps at once. Whoever has some of it can
/// take as many more. A server can tell them without an end.
pub(super) fn room() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(MOST))
}

/// All names in a folder, and the part of the `room` that they have until that
/// is dropped.
pub(super) async fn all_names(
    folder: Opened,
    at_once: usize,
    room: &Arc<Semaphore>,
) -> Result<(Vec<RemoteRow>, OwnedSemaphorePermit), Fault> {
    let take = |count| {
        let taken = room.clone().try_acquire_many_owned(count);
        taken.map_err(|_| Fault::new(FaultCode::ResourceLimit))
    };
    let mut names = Names::of(folder, at_once);
    let (mut rows, mut taken) = (Vec::new(), take(0)?);
    while let Some(told) = names.next().await? {
        let Told::Names(new) = told else {
            (rows, taken) = (Vec::new(), take(0)?);
            continue;
        };
        let size = new.iter().map(|row| 1 + row.name.len() as u32 / 256);
        taken.merge(take(size.sum())?);
        rows.extend(new);
    }
    Ok((rows, taken))
}

pub(super) enum Told {
    Names(Vec<RemoteRow>),
    /// Some can have been missing. All of them are told once more from here on.
    Again,
}

/// The names, or `None` at the end.
type Answer = Result<Option<Vec<File>>, Fault>;

/// Reads the names in a folder. The server is asked for more of them several
/// times at once.
pub(super) struct Names {
    folder: Arc<Opened>,
    /// The questions that are under way, with their numbers.
    asked: JoinSet<(usize, Answer)>,
    /// What has come before the answer to an earlier question.
    early: HashMap<usize, Answer>,
    /// How many questions there were, and how many of their answers were taken.
    questions: usize,
    answers: usize,
    /// Nothing was told yet, not even the folder itself.
    is_first: bool,
    /// There are no more names, or something went wrong. Nothing else is asked.
    has_ended: bool,
    failure: Option<Fault>,
    /// It is asked for one after the other.
    is_again: bool,
    /// So many of the last answers had no name.
    in_vain: usize,
}

impl Names {
    pub(super) fn of(folder: Opened, at_once: usize) -> Self {
        let mut names = Self {
            folder: Arc::new(folder),
            asked: JoinSet::new(),
            early: HashMap::new(),
            questions: 0,
            answers: 0,
            is_first: true,
            has_ended: false,
            failure: None,
            is_again: false,
            in_vain: 0,
        };
        for _ in 0..at_once {
            names.ask();
        }
        names
    }

    fn ask(&mut self) {
        let (number, folder) = (self.questions, self.folder.clone());
        self.questions += 1;
        let ask = async move { (number, folder.names().await) };
        self.asked.spawn(ask);
    }

    /// The answer to the next question, or `None` when all were answered. They
    /// come in the order of the questions, however fast each of them was: so the
    /// same names are told first every time.
    async fn answer(&mut self) -> Result<Option<Answer>, Fault> {
        loop {
            if let Some(answer) = self.early.remove(&self.answers) {
                self.answers += 1;
                return Ok(Some(answer));
            }
            let Some(answer) = self.asked.join_next().await else {
                return Ok(None);
            };
            let (number, answer) = answer.map_err(|_| Fault::new(FaultCode::IoError))?;
            match &answer {
                Err(fault) if is_about_all(fault) => return Err(fault.clone()),
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => self.has_ended = true,
            }
            self.early.insert(number, answer);
        }
    }

    /// The next names, as the server orders them, or `None` at the end.
    pub(super) async fn next(&mut self) -> Result<Option<Told>, Fault> {
        while let Some(answer) = self.answer().await? {
            let files = match answer {
                Ok(Some(files)) => files,
                Ok(None) => continue,
                Err(fault) => {
                    self.failure.get_or_insert(fault);
                    continue;
                }
            };
            // The first names are followed by the answer whether there are more,
            // so it is not asked for these again: a small folder is read by then.
            let is_first = mem::take(&mut self.is_first) && !self.is_again;
            if !is_first && !self.has_ended {
                self.ask();
            }
            // The folder itself and the one above are in the list too.
            let files = files.into_iter();
            let files =
                files.filter(|file| !matches!(file.filename.as_bytes(), b"" | b"." | b".."));
            let rows: Vec<_> = files.map(row).collect();
            self.in_vain = if rows.is_empty() { self.in_vain + 1 } else { 0 };
            if self.in_vain > IN_VAIN {
                return Err(Fault::new(FaultCode::ProtocolError));
            }
            return Ok(Some(Told::Names(rows)));
        }
        if let Some(fault) = self.failure.take() {
            return match self.is_again {
                true => Err(fault),
                false => self.begin_again().await.map(Some),
            };
        }
        if self.is_first {
            self.folder.may_enter().await?;
        }
        Ok(None)
    }

    /// Some servers fail when they are asked again after the end, and some do it
    /// in another order. So nobody knows whether names are missing. That is
    /// clear when only one question is under way.
    async fn begin_again(&mut self) -> Result<Told, Fault> {
        // The server can give the same handle to the next one.
        if let Err(fault) = self.folder.close().await
            && is_about_all(&fault)
        {
            return Err(fault);
        }
        let Opened { session, path, .. } = &*self.folder;
        self.folder = Arc::new(Opened::folder(session.clone(), path).await?);
        self.is_first = true;
        self.has_ended = false;
        self.is_again = true;
        self.in_vain = 0;
        self.ask();
        Ok(Told::Again)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::in_memory::{Slow, hub},
        *,
    };
    use crate::domain::remote::ServerName;
    use russh_sftp::protocol::Status;
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _, duplex},
        time::{Instant, timeout},
    };

    async fn open(server: Slow) -> Opened {
        let name = ServerName::parse("web").unwrap();
        let (hub, _root) = hub(&name, server).await;
        let session = hub.browse(&name).await.unwrap();
        Opened::folder(session, "/").await.unwrap()
    }

    /// After the others nobody knows whether something was changed.
    #[test]
    fn only_a_clear_no_is_a_refusal() {
        use StatusCode::*;
        let is_refused = |status_code| {
            is_refusal(&Error::Status(Status {
                id: 1,
                status_code,
                error_message: String::new(),
                language_tag: String::new(),
            }))
        };
        let clear = [
            NoSuchFile,
            PermissionDenied,
            Failure,
            BadMessage,
            OpUnsupported,
        ];
        assert_eq!(clear.map(is_refused), [true; 5]);
        let others = [Ok, Eof, NoConnection, ConnectionLost];
        assert_eq!(others.map(is_refused), [false; 4]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_names_of_all_folders_share_one_room() {
        let folder = || {
            open(Slow {
                entries: 3,
                names: (2, Duration::ZERO),
                ..Slow::default()
            })
        };
        let room = Arc::new(Semaphore::new(5));

        let (names, taken) = all_names(folder().await, 2, &room).await.unwrap();
        assert_eq!(names.len(), 3);
        let second = all_names(folder().await, 2, &room).await;
        assert_eq!(second.err(), Some(Fault::new(FaultCode::ResourceLimit)));

        drop(taken);
        assert!(all_names(folder().await, 2, &room).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn a_folder_without_an_end_is_given_up() {
        let endless = Slow {
            repeats: true,
            names: (1, Duration::from_secs(1)),
            ..Slow::default()
        };
        let folder = open(endless).await;
        let start = Instant::now();

        let names = all_names(folder, 2, &room()).await;

        assert_eq!(names.err(), Some(Fault::new(FaultCode::ProtocolError)));
        assert!(start.elapsed() < Duration::from_secs(30));
    }

    const END: u8 = 1;
    const FAILURE: u8 = 4;

    /// Asks for the names three times at once. The server answers `first`, and
    /// the last one comes first. When the folder is opened again it answers
    /// `second`, as long as only one answer is waited for. Each answer is a
    /// letter for a name or else a code. Tells the names.
    async fn answers(first: [u8; 3], second: &'static [u8]) -> Result<Vec<u8>, Fault> {
        let (ours, mut its) = duplex(1 << 10);
        tokio::spawn(async move {
            let mut questions = Vec::new();
            let mut opened = 0;
            while let Ok(length) = its.read_u32().await {
                let mut packet = vec![0; length as usize];
                its.read_exact(&mut packet).await.unwrap();
                let id = packet[1..5].to_vec();
                let answer = |id: &[u8], told: u8| match told {
                    b'a'.. => {
                        let name = [0, 0, 0, 1, 0, 0, 0, 1, told];
                        [&[104], id, &name, &[0; 8]].concat()
                    }
                    code => [&[101], id, &[0, 0, 0, code], &[0; 8]].concat(),
                };
                let answers = match packet[0] {
                    1 => vec![vec![2, 0, 0, 0, 3]],
                    11 => {
                        opened += 1;
                        questions.clear();
                        vec![[&[102], &id[..], &[0, 0, 0, 1, b'h']].concat()]
                    }
                    12 if opened == 1 => {
                        questions.push(id);
                        if questions.len() < first.len() {
                            continue;
                        }
                        let all = questions.iter().zip(first).rev();
                        all.map(|(id, told)| answer(id, told)).collect()
                    }
                    12 => {
                        questions.push(id.clone());
                        let told = second[questions.len() - 1];
                        // Nothing else is asked until the answer is there.
                        let other = timeout(Duration::from_millis(50), its.read_u8());
                        assert!(other.await.is_err());
                        vec![answer(&id, told)]
                    }
                    _ => vec![answer(&id, 0)],
                };
                for answer in answers {
                    its.write_u32(answer.len() as u32).await.unwrap();
                    its.write_all(&answer).await.unwrap();
                }
            }
        });
        let session = Arc::new(Session::over(ours).await);
        let folder = Opened::folder(session, "/").await?;
        let (names, _) = all_names(folder, 3, &room()).await?;
        Ok(names.iter().map(|row| row.name[0]).collect())
    }

    /// A server can do them in another order than it was asked. So nobody knows
    /// whether it has failed behind the end, or some names are missing.
    #[tokio::test]
    async fn a_folder_is_read_again_one_after_the_other_when_an_answer_is_a_failure() {
        for first in [[b'a', END, FAILURE], [b'a', FAILURE, END], [FAILURE; 3]] {
            let names = answers(first, &[b'a', b'b', END]).await;
            assert_eq!(names, Ok(vec![b'a', b'b']), "{first:?}");
            let names = answers(first, &[b'a', FAILURE]).await;
            let missing = Fault::new(FaultCode::IoError);
            assert_eq!(names, Err(missing), "{first:?}");
        }
    }

    /// Whoever only looks at some of them finds the same ones every time.
    #[tokio::test]
    async fn names_come_in_the_order_in_which_they_were_asked_for() {
        let names = answers([b'b', b'a', END], &[]).await;
        assert_eq!(names, Ok(vec![b'b', b'a']));
    }
}
