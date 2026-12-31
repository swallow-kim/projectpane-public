//! What is different on servers with Windows. They tell a junction as a folder
//! like any other, although all that is in it belongs to another one.
use super::{logins::Session, sftp::fault};
use crate::domain::Fault;
use russh_sftp::{
    client::{RawSftpSession, error::Error},
    protocol::{SftpString, StatusCode},
};

/// Whether a server has Windows. There a backslash stands between two folders,
/// so none is left in the answer. The drives do not say it, as some servers
/// only show one folder.
pub(super) async fn has_windows(sftp: &RawSftpSession) -> Result<bool, Error> {
    match sftp.realpath("/.\\.").await {
        Ok(real) => {
            let mut paths = real.files.iter().map(|file| file.filename.as_bytes());
            Ok(paths.next().is_some_and(|path| !path.contains(&b'\\')))
        }
        Err(Error::Status(_)) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Tells junctions from folders. Only for a server with Windows.
#[derive(Clone, Copy)]
pub(super) struct Junctions {
    /// What the server says when it is asked where a folder leads that is
    /// certainly none.
    folder: Option<StatusCode>,
}

impl Junctions {
    /// `None` when the server does not have Windows.
    pub(super) async fn of(session: &Session) -> Result<Option<Self>, Fault> {
        if !session.has_windows {
            return Ok(None);
        }
        let folder = where_to(session, &"/".into()).await?;
        Ok(Some(Self { folder }))
    }

    pub(super) async fn is_one(self, session: &Session, path: &SftpString) -> Result<bool, Fault> {
        Ok(where_to(session, path).await? != self.folder)
    }
}

/// `None` when the server tells where it leads. That is so for links, and for
/// junctions it says that they are something else.
async fn where_to(session: &Session, path: &SftpString) -> Result<Option<StatusCode>, Fault> {
    match session.sftp.readlink(path).await {
        Ok(_) => Ok(None),
        Err(Error::Status(status)) => Ok(Some(status.status_code)),
        Err(error) => Err(fault(error)),
    }
}
