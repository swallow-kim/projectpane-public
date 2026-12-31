//! What the app asks a server, and what its answers mean here.
use super::logins::Session;
use crate::{
    domain::{EntryKind, Fault, FaultCode},
    platform::worker::{RemoteRow, RemoteStat},
};
use russh_sftp::{
    client::error::Error,
    protocol::{
        File, FileAttributes, Handle, OpenFlags, Packet, SftpHandle, SftpString, StatusCode,
    },
};
use std::{
    mem,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::{runtime, task::JoinSet};

/// Extensions of OpenSSH, by which a server copies files itself, and puts one
/// file in the place of another.
pub(super) const COPY_DATA: &str = "copy-data";
pub(super) const POSIX_RENAME: &str = "posix-rename@openssh.com";

pub(super) fn fault(error: Error) -> Fault {
    Fault::new(match error {
        Error::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => FaultCode::NotFound,
            StatusCode::PermissionDenied => FaultCode::AccessDenied,
            StatusCode::OpUnsupported => FaultCode::UnsupportedProvider,
            StatusCode::NoConnection | StatusCode::ConnectionLost => FaultCode::RemoteDisconnected,
            StatusCode::Ok | StatusCode::Eof | StatusCode::Failure | StatusCode::BadMessage => {
                FaultCode::IoError
            }
        },
        Error::Timeout => FaultCode::Timeout,
        Error::Limited(_) => FaultCode::PayloadLimit,
        Error::UnexpectedPacket => FaultCode::ProtocolError,
        // The client says both when the connection is gone.
        Error::IO(_) | Error::UnexpectedBehavior(_) => FaultCode::RemoteDisconnected,
    })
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
    let mode = attributes.permissions.unwrap_or_default();
    RemoteStat {
        kind: kind(mode),
        mode,
        size: attributes.size,
        modified: attributes.mtime,
    }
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
    handle: SftpHandle,
    is_closed: AtomicBool,
}

impl Opened {
    pub(super) async fn folder(
        session: Arc<Session>,
        path: impl Into<SftpString>,
    ) -> Result<Self, Fault> {
        let (asked, path) = (session.clone(), path.into());
        Self::when(session, async move { asked.sftp.opendir(path).await }).await
    }

    pub(super) async fn file(
        session: Arc<Session>,
        path: impl Into<SftpString>,
        flags: OpenFlags,
        attributes: FileAttributes,
    ) -> Result<Self, Fault> {
        let (asked, path) = (session.clone(), path.into());
        let open = async move { asked.sftp.open(path, flags, attributes).await };
        Self::when(session, open).await
    }

    /// This can be given up at any time. The server may still open it then, and
    /// it is closed at once.
    async fn when(
        session: Arc<Session>,
        open: impl Future<Output = Result<Handle, Error>> + Send + 'static,
    ) -> Result<Self, Fault> {
        let opening = tokio::spawn(async move {
            let handle = open.await.map_err(fault)?.handle;
            let is_closed = AtomicBool::new(false);
            Ok(Self {
                session,
                handle,
                is_closed,
            })
        });
        let gone = |_| Fault::new(FaultCode::Cancelled);
        opening.await.map_err(gone)?
    }

    /// The next names in a folder, in no order. There are none at the end.
    pub(super) async fn names(&self) -> Result<Vec<File>, Fault> {
        match self.session.sftp.readdir(self.handle.clone()).await {
            Ok(names) => Ok(names.files),
            Err(error) if is_end(&error) => Ok(Vec::new()),
            Err(error) => Err(fault(error)),
        }
    }

    /// Up to `length` bytes of a file, from `at` on. There are none at the end,
    /// and some servers give fewer than there are.
    pub(super) async fn read(&self, at: u64, length: u64) -> Result<Vec<u8>, Fault> {
        let handle = self.handle.clone();
        match self.session.sftp.read(handle, at, length as u32).await {
            Ok(data) if data.data.len() as u64 > length => {
                Err(Fault::new(FaultCode::ProtocolError))
            }
            Ok(data) => Ok(data.data),
            Err(error) if is_end(&error) => Ok(Vec::new()),
            Err(error) => Err(fault(error)),
        }
    }

    pub(super) async fn write(&self, at: u64, data: Vec<u8>) -> Result<(), Fault> {
        let written = self.session.sftp.write(self.handle.clone(), at, data);
        written.await.map(drop).map_err(fault)
    }

    /// The server itself writes `length` bytes from `at` on to the same place
    /// in `to`. 0 stands for all up to the end. That it has worked does not say
    /// that all of them are there.
    pub(super) async fn copy_to(&self, to: &Self, at: u64, length: u64) -> Result<(), Fault> {
        let mut request = Vec::new();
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

    pub(super) async fn stat(&self) -> Result<FileAttributes, Fault> {
        let told = self.session.sftp.fstat(self.handle.clone()).await;
        Ok(told.map_err(fault)?.attrs)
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

/// Reads the names in a folder. The server is asked for more of them several
/// times at once.
pub(super) struct Names {
    folder: Arc<Opened>,
    asked: JoinSet<Result<Vec<File>, Fault>>,
    is_first: bool,
    end: Option<Result<(), Fault>>,
}

impl Names {
    pub(super) fn of(folder: Opened, at_once: usize) -> Self {
        let mut names = Self {
            folder: Arc::new(folder),
            asked: JoinSet::new(),
            is_first: true,
            end: None,
        };
        for _ in 0..at_once {
            names.ask();
        }
        names
    }

    fn ask(&mut self) {
        let folder = self.folder.clone();
        self.asked.spawn(async move { folder.names().await });
    }

    /// The next names, in no order, or `None` at the end.
    pub(super) async fn next(&mut self) -> Result<Option<Vec<RemoteRow>>, Fault> {
        while let Some(answer) = self.asked.join_next().await {
            let files = match answer.map_err(|_| Fault::new(FaultCode::IoError))? {
                Ok(files) => files,
                Err(fault) if is_about_all(&fault) => return Err(fault),
                // Some servers fail when they are asked again after the end.
                Err(fault) => {
                    self.end.get_or_insert(Err(fault));
                    continue;
                }
            };
            if files.is_empty() {
                self.end = Some(Ok(()));
                continue;
            }
            // The first names are followed by the answer whether there are more,
            // so it is not asked for these again: a small folder is read by then.
            if self.end.is_none() && !mem::take(&mut self.is_first) {
                self.ask();
            }
            // The folder itself and the one above are in the list too.
            let files = files.into_iter();
            let files =
                files.filter(|file| !matches!(file.filename.as_bytes(), b"" | b"." | b".."));
            return Ok(Some(files.map(row).collect()));
        }
        self.end.take().unwrap_or(Ok(()))?;
        Ok(None)
    }
}
