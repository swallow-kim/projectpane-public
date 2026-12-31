//! What is different on servers with Windows. They tell a junction as a folder
//! like any other, although all that is in it belongs to another one.
use super::{logins::Session, sftp::fault};
use crate::domain::{Fault, FaultCode};
use russh_sftp::{
    client::{RawSftpSession, error::Error},
    protocol::{SftpString, StatusCode},
};
use std::sync::Arc;
use tokio::{join, task::JoinSet};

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

    /// Whether at least one of these folders is one.
    pub(super) async fn are_there(
        self,
        session: &Arc<Session>,
        folders: Vec<SftpString>,
    ) -> Result<bool, Fault> {
        let mut asked = JoinSet::new();
        for folder in folders {
            let session = session.clone();
            asked.spawn(async move { self.is_one(&session, &folder).await });
        }
        let mut are_there = false;
        while let Some(answer) = asked.join_next().await {
            are_there |= answer.map_err(|_| Fault::new(FaultCode::IoError))??;
        }
        Ok(are_there)
    }
}

/// The folder that a login begins in, when a junction is on the way to it. It
/// has another path too then, and the server does not say which.
pub(super) struct HiddenHome(SftpString);

impl HiddenHome {
    pub(super) async fn of(
        session: &Arc<Session>,
        junctions: Junctions,
        home: SftpString,
    ) -> Result<Option<Self>, Fault> {
        let ends = (1..=home.len()).filter(|end| matches!(home.get(*end), None | Some(b'/')));
        let way = ends.map(|end| home[..end].to_vec().into()).collect();
        let is_hidden = junctions.are_there(session, way).await?;
        Ok(is_hidden.then_some(Self(home)))
    }

    /// Whether a folder seems to be this one.
    pub(super) async fn is_at(&self, session: &Session, path: &SftpString) -> Result<bool, Fault> {
        let (home, other) = join!(biased; session.sftp.stat(&self.0), session.sftp.stat(path));
        let home = match home.map_err(fault) {
            // Nobody has to be able to log in there.
            Err(fault) if fault.code == FaultCode::NotFound => return Ok(false),
            home => home?.attrs,
        };
        let other = other.map_err(fault)?.attrs;
        Ok((home.mtime, home.permissions) == (other.mtime, other.permissions))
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
