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

    async fn realpath(&mut self, id: u32, _: SftpString) -> Result<Name, StatusCode> {
        let files = vec![File::dummy("/")];
        Ok(Name { id, files })
    }

    async fn opendir(&mut self, id: u32, _: SftpString) -> Result<Handle, StatusCode> {
        self.told = 0;
        let handle = b"folder".to_vec().into();
        Ok(Handle { id, handle })
    }

    async fn readdir(&mut self, id: u32, _: SftpHandle) -> Result<Name, StatusCode> {
        let (count, time) = self.server.names;
        let names = self.told..self.server.entries.min(self.told + count);
        if names.is_empty() {
            return Err(StatusCode::Eof);
        }
        sleep(time).await;
        self.told = names.end;
        let attributes = FileAttributes {
            permissions: Some(self.server.mode),
            ..FileAttributes::empty()
        };
        let files = names.map(|n| File::new(format!("entry {n}"), attributes.clone()));
        let files = files.collect();
        Ok(Name { id, files })
    }

    async fn stat(&mut self, id: u32, _: SftpString) -> Result<Attrs, StatusCode> {
        sleep(self.server.link).await;
        let attrs = FileAttributes {
            permissions: Some(0o040_755),
            ..FileAttributes::empty()
        };
        Ok(Attrs { id, attrs })
    }

    async fn close(&mut self, id: u32, _: SftpHandle) -> Result<Status, StatusCode> {
        Ok(Status {
            id,
            status_code: StatusCode::Ok,
            error_message: "Ok".into(),
            language_tag: "en".into(),
        })
    }
}
