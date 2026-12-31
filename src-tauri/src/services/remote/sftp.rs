//! What the app asks a server, and what its answers mean here.
use super::logins::Session;
use crate::{
    domain::{EntryKind, Fault, FaultCode},
    platform::worker::{RemoteRow, RemoteStat},
};
use russh_sftp::{
    client::error::Error,
    protocol::{
        File, FileAttributes, Handle, Name, OpenFlags, Packet, SftpHandle, SftpString, StatusCode,
    },
};
use std::{
    future::poll_fn,
    mem,
    pin::pin,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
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
            StatusCode::Ok | StatusCode::NoConnection | StatusCode::ConnectionLost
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
    async fn names(&self) -> SomeNames {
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

    pub(super) async fn write(&self, at: u64, data: Vec<u8>) -> Result<(), Fault> {
        if !data.is_empty() {
            self.is_changed.store(true, Ordering::Relaxed);
        }
        let written = self.session.sftp.write(self.handle.clone(), at, data);
        written.await.map(drop).map_err(fault)
    }

    /// The server itself writes `length` bytes from `at` on to the same place
    /// in `to`. That it has worked does not say that all of them are there.
    pub(super) async fn copy_to(&self, to: &Self, at: u64, length: u64) -> Result<(), Fault> {
        let mut request = Vec::new();
        to.is_changed.store(true, Ordering::Relaxed);
        let handle = |request: &mut Vec<u8>, handle: &SftpHandle| {
            request.extend((handle.as_ref().len() as u32).to_be_bytes());
            request.extend(handle.as_ref());
        };
        handle(&mut request, &self.handle);
        request.extend(at.to_be_bytes());
        request.extend(length.to_be_bytes());
        handle(&mut request, &to.handle);
        request.extend(at.to_be_bytes());
        match self.session.sftp.extended(COPY_DATA, request).await {
            Ok(Packet::Status(status)) if status.status_code == StatusCode::Ok => Ok(()),
            // It has become shorter.
            Ok(Packet::Status(status)) if status.status_code == StatusCode::Eof => {
                Err(Fault::new(FaultCode::RemoteChanged))
            }
            Ok(Packet::Status(status)) => Err(fault(status.into())),
            Ok(_) => Err(Fault::new(FaultCode::ProtocolError)),
            Err(error) => Err(fault(error)),
        }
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

    /// As it was told the last time.
    pub(super) fn owner(&self) -> Option<(u32, u32)> {
        *self.owner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn is_open(&self) -> bool {
        !self.is_closed.load(Ordering::Relaxed)
    }

    pub(super) async fn set(&self, attributes: FileAttributes) -> Result<(), Fault> {
        let set = self.session.sftp.fsetstat(self.handle.clone(), attributes);
        set.await.map(drop).map_err(fault)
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
    let mut in_vain = 0;
    while let Some(new) = names.next().await? {
        in_vain = if new.is_empty() { in_vain + 1 } else { 0 };
        if in_vain > IN_VAIN {
            return Err(Fault::new(FaultCode::ProtocolError));
        }
        let size = new.iter().map(|row| 1 + row.name.len() as u32 / 256);
        taken.merge(take(size.sum())?);
        rows.extend(new);
    }
    Ok((rows, taken))
}

/// The names that a server tells at once, or `None` at the end.
type SomeNames = Result<Option<Vec<File>>, Fault>;

/// Reads the names in a folder. The server is asked for more of them several
/// times at once.
pub(super) struct Names {
    folder: Arc<Opened>,
    asked: JoinSet<(usize, SomeNames)>,
    /// How many times it has been asked. The answers are about one after the
    /// other in this order, however they come.
    count: Arc<Mutex<usize>>,
    /// Nothing was told yet, not even the folder itself.
    is_first: bool,
    /// The first question behind the end, and the first one that has failed.
    end: Option<usize>,
    failure: Option<(usize, Fault)>,
}

impl Names {
    pub(super) fn of(folder: Opened, at_once: usize) -> Self {
        let mut names = Self {
            folder: Arc::new(folder),
            asked: JoinSet::new(),
            count: Arc::default(),
            is_first: true,
            end: None,
            failure: None,
        };
        for _ in 0..at_once {
            names.ask();
        }
        names
    }

    fn ask(&mut self) {
        let (folder, count) = (self.folder.clone(), self.count.clone());
        self.asked.spawn(async move {
            let mut names = pin!(folder.names());
            let mut number = 0;
            // Nobody else asks until this question is on its way.
            let asked = poll_fn(|context| {
                let mut count = count.lock().unwrap_or_else(PoisonError::into_inner);
                number = *count;
                *count += 1;
                Poll::Ready(names.as_mut().poll(context))
            });
            let names = match asked.await {
                Poll::Ready(names) => names,
                Poll::Pending => names.await,
            };
            (number, names)
        });
    }

    /// The next names, in no order, or `None` at the end.
    pub(super) async fn next(&mut self) -> Result<Option<Vec<RemoteRow>>, Fault> {
        while let Some(answer) = self.asked.join_next().await {
            let (number, names) = answer.map_err(|_| Fault::new(FaultCode::IoError))?;
            let files = match names {
                Ok(Some(files)) => files,
                Ok(None) => {
                    self.end = Some(self.end.map_or(number, |end| end.min(number)));
                    continue;
                }
                Err(fault) if is_about_all(&fault) => return Err(fault),
                Err(fault) => {
                    if self
                        .failure
                        .as_ref()
                        .is_none_or(|(first, _)| number < *first)
                    {
                        self.failure = Some((number, fault));
                    }
                    continue;
                }
            };
            // The first names are followed by the answer whether there are more,
            // so it is not asked for these again: a small folder is read by then.
            let goes_on = self.end.is_none() && self.failure.is_none();
            if !mem::take(&mut self.is_first) && goes_on {
                self.ask();
            }
            // The folder itself and the one above are in the list too.
            let files = files.into_iter();
            let files =
                files.filter(|file| !matches!(file.filename.as_bytes(), b"" | b"." | b".."));
            return Ok(Some(files.map(row).collect()));
        }
        // Some servers fail when they are asked again after the end. Before that
        // the names would be missing.
        if let Some((number, fault)) = self.failure.take()
            && self.end.is_none_or(|end| number < end)
        {
            return Err(fault);
        }
        if self.is_first {
            self.folder.may_enter().await?;
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::in_memory::{Slow, hub},
        *,
    };
    use crate::domain::remote::ServerName;
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _, duplex},
        time::Instant,
    };

    async fn open(server: Slow) -> Opened {
        let name = ServerName::parse("web").unwrap();
        let (hub, _root) = hub(&name, server).await;
        let session = hub.browse(&name).await.unwrap();
        Opened::folder(session, "/").await.unwrap()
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

    /// Asks for the names three times at once. The server answers with a name and
    /// with these two codes, and the last one comes first. Tells how many names
    /// the folder seems to have.
    async fn last_answer_first(second: u8, third: u8) -> Result<usize, Fault> {
        let (ours, mut its) = duplex(1 << 10);
        tokio::spawn(async move {
            let mut questions = Vec::new();
            while let Ok(length) = its.read_u32().await {
                let mut packet = vec![0; length as usize];
                its.read_exact(&mut packet).await.unwrap();
                let id = packet[1..5].to_vec();
                let status = |id: &[u8], code| [&[101], id, &[0, 0, 0, code], &[0; 8]].concat();
                let answers = match packet[0] {
                    1 => vec![vec![2, 0, 0, 0, 3]],
                    11 => vec![[&[102], &id[..], &[0, 0, 0, 1, b'h']].concat()],
                    12 if questions.len() < 2 => {
                        questions.push(id);
                        continue;
                    }
                    12 => {
                        let name = [&[0, 0, 0, 1, 0, 0, 0, 1, b'a'][..], &[0; 8]].concat();
                        let first = [&[104], &questions[0][..], &name].concat();
                        let second = status(&questions[1], second);
                        vec![status(&id, third), second, first]
                    }
                    _ => vec![status(&id, 0)],
                };
                for answer in answers {
                    its.write_u32(answer.len() as u32).await.unwrap();
                    its.write_all(&answer).await.unwrap();
                }
            }
        });
        let session = Arc::new(Session::over(ours).await);
        let folder = Opened::folder(session, "/").await?;
        let names = all_names(folder, 3, &room()).await;
        names.map(|(names, _)| names.len())
    }

    /// What a server says behind the end does not matter, but before the end some
    /// names are missing.
    #[tokio::test]
    async fn a_failure_counts_by_when_was_asked_and_not_by_when_it_comes() {
        let (end, failure) = (1, 4);
        assert_eq!(last_answer_first(end, failure).await, Ok(1));
        let missing = Fault::new(FaultCode::IoError);
        assert_eq!(last_answer_first(failure, end).await, Err(missing));
    }
}
