//! What the app asks a server, and what its answers mean here.
use super::logins::Session;
use crate::domain::{Fault, FaultCode};
use russh_sftp::{
    client::error::Error,
    protocol::{File, SftpHandle, SftpString, StatusCode},
};
use std::{mem, sync::Arc};
use tokio::runtime::Handle;

pub(super) fn fault(error: &Error) -> Fault {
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

/// A folder that is open on the server until this is dropped.
pub(super) struct OpenFolder {
    pub(super) session: Arc<Session>,
    handle: SftpHandle,
}

impl OpenFolder {
    /// This can be given up at any time. The server may still open the folder
    /// then, and it is closed at once.
    pub(super) async fn open(
        session: Arc<Session>,
        path: impl Into<SftpString>,
    ) -> Result<Self, Fault> {
        let path = path.into();
        let opening = tokio::spawn(async move {
            let opened = session.sftp.opendir(path).await;
            let handle = opened.map_err(|error| fault(&error))?.handle;
            Ok(Self { session, handle })
        });
        let gone = |_| Fault::new(FaultCode::Cancelled);
        opening.await.map_err(gone)?
    }

    /// The next names, in no order. There are none at the end.
    pub(super) async fn next(&self) -> Result<Vec<File>, Fault> {
        match self.session.sftp.readdir(self.handle.clone()).await {
            Ok(names) => Ok(names.files),
            Err(Error::Status(status)) if status.status_code == StatusCode::Eof => Ok(Vec::new()),
            Err(error) => Err(fault(&error)),
        }
    }
}

impl Drop for OpenFolder {
    fn drop(&mut self) {
        let (session, handle) = (self.session.clone(), mem::take(&mut self.handle));
        if let Ok(runtime) = Handle::try_current() {
            runtime.spawn(async move { session.sftp.close(handle).await });
        }
    }
}
