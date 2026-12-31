//! A server without ssh.exe for tests about time. With the clock of tokio
//! paused, a server can be slow without anybody waiting for it.
use super::{Entered, Link, Live, LoginNote, RemoteHub, browse, logins::Session};
use crate::{
    domain::{Fault, FaultCode, remote::ServerName},
    persistence::servers::ServerStore,
    platform::credentials::WindowsCredentials,
};
use russh_sftp::{
    protocol::{
        Attrs, File, FileAttributes, Handle, Name, SftpHandle, SftpString, Status, StatusCode,
    },
    server::{Handler, run},
};
use std::{sync::Arc, time::Duration};
use tempfile::TempDir;
use tokio::{io::duplex, sync::watch, time::sleep};

/// Every folder on it has the same entries. Like OpenSSH it does one thing
/// after the other.
#[derive(Clone, Default)]
pub(super) struct Slow {
    pub entries: usize,
    /// Of every entry, with the bits for the type.
    pub mode: u32,
    /// How many of them an answer has, and how long that takes.
    pub names: (usize, Duration),
    /// How long it takes to find out what a link leads to.
    pub link: Duration,
    /// How long it takes to remove the file with this number.
    pub removal: Option<fn(usize) -> Duration>,
    /// The entries from this number on are large files.
    pub large: Option<usize>,
    /// It says without an end that a folder has itself in it.
    pub repeats: bool,
}

/// A hub that is connected to `server`. It cannot log in again.
pub(super) async fn hub(name: &ServerName, server: Slow) -> (RemoteHub, TempDir) {
    let root = tempfile::tempdir().unwrap();
    let hub = RemoteHub::new(
        || Err(Fault::new(FaultCode::SshMissing)),
        root.path().into(),
        ServerStore::open(root.path()),
        Arc::new(WindowsCredentials),
    );
    let (ours, its) = duplex(1 << 20);
    run(its, Open { server, told: 0 }).await;
    let entered = Entered {
        session: Arc::new(Session::over(ours).await),
        typed: false,
        note: LoginNote::default(),
    };
    let (clock, _) = watch::channel(None);
    let live = Link::Up(Live { entered, clock });
    hub.0.lock().links.insert(browse(name), live);
    (hub, root)
}

struct Open {
    server: Slow,
    /// How many entries of the folder that was opened last have been told.
    told: usize,
}

impl Handler for Open {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        let path = if path.as_bytes() == b"." {
            "/".into()
        } else {
            path
        };
        let files = vec![File::dummy(path)];
        Ok(Name { id, files })
    }

    async fn opendir(&mut self, id: u32, _: SftpString) -> Result<Handle, StatusCode> {
        self.told = 0;
        let handle = b"folder".to_vec().into();
        Ok(Handle { id, handle })
    }

    async fn readdir(&mut self, id: u32, _: SftpHandle) -> Result<Name, StatusCode> {
        let (count, time) = self.server.names;
        if self.server.repeats {
            sleep(time).await;
            let files = vec![File::dummy(".")];
            return Ok(Name { id, files });
        }
        let names = self.told..self.server.entries.min(self.told + count);
        if names.is_empty() {
            return Err(StatusCode::Eof);
        }
        sleep(time).await;
        self.told = names.end;
        let large = self.server.large.unwrap_or(usize::MAX);
        let attributes = |n| FileAttributes {
            permissions: Some(self.server.mode),
            size: Some(if n < large { 1 } else { 1 << 30 }),
            ..FileAttributes::empty()
        };
        let files = names.map(|n| File::new(format!("entry {n}"), attributes(n)));
        let files = files.collect();
        Ok(Name { id, files })
    }

    async fn stat(&mut self, id: u32, _: SftpString) -> Result<Attrs, StatusCode> {
        sleep(self.server.link).await;
        Ok(folder(id))
    }

    async fn lstat(&mut self, id: u32, _: SftpString) -> Result<Attrs, StatusCode> {
        Ok(folder(id))
    }

    async fn remove(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        let path = path.to_string();
        let number = path.rsplit(' ').next().and_then(|n| n.parse().ok());
        if let (Some(removal), Some(number)) = (self.server.removal, number) {
            sleep(removal(number)).await;
        }
        Ok(done(id))
    }

    async fn rmdir(&mut self, id: u32, _: SftpString) -> Result<Status, StatusCode> {
        Ok(done(id))
    }

    async fn close(&mut self, id: u32, _: SftpHandle) -> Result<Status, StatusCode> {
        Ok(done(id))
    }
}

fn folder(id: u32) -> Attrs {
    let attrs = FileAttributes {
        permissions: Some(0o040_755),
        ..FileAttributes::empty()
    };
    Attrs { id, attrs }
}

fn done(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".into(),
        language_tag: "en".into(),
    }
}
