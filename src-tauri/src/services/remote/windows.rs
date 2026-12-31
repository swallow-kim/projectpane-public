//! What is different on servers with Windows. They tell a junction as a folder
//! like any other, although all that is in it belongs to another one.
use super::{logins::Session, sftp::fault};
use crate::domain::{
    Fault,
    remote::{RemotePath, drive},
};
use russh_sftp::{
    client::error::Error,
    protocol::{SftpString, StatusCode},
};

/// Tells junctions from folders. Only for a server with Windows.
#[derive(Clone, Copy)]
pub(super) struct Junctions {
    /// What the server says when it is asked where a folder leads that is
    /// certainly none.
    folder: Option<StatusCode>,
}

impl Junctions {
    /// `None` when the server of `path` does not have Windows.
    pub(super) async fn beside(
        session: &Session,
        path: &RemotePath,
    ) -> Result<Option<Self>, Fault> {
        let Some(drive) = drive(path.path().as_bytes()) else {
            return Ok(None);
        };
        let folder = where_to(session, &SftpString::from(drive)).await?;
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
