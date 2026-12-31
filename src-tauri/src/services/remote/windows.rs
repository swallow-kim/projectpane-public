//! What is different on servers with Windows. They tell a junction as a folder
//! like any other, although all that is in it belongs to another one.
use super::{logins::Session, paths::ServerPath, sftp::fault};
use crate::domain::{Fault, FaultCode, remote::drive};
use russh_sftp::{
    client::{RawSftpSession, error::Error},
    protocol::StatusCode,
};
use std::{collections::HashSet, sync::Arc};
use tokio::{join, task::JoinSet};

/// Whether a server has Windows. There a backslash stands between two folders,
/// so none is left in the answer. The drives need not say it, as some servers
/// only show one folder.
pub(super) async fn has_windows(sftp: &RawSftpSession) -> Result<bool, Error> {
    let real = async |path: &[u8]| match sftp.realpath(path).await {
        Ok(real) => Ok(real.files.into_iter().next().map(|file| file.filename)),
        Err(Error::Status(_)) => Ok(None),
        Err(error) => Err(error),
    };
    if let Some(top) = real(b"/.\\.").await? {
        return Ok(!top.contains(&b'\\'));
    }
    // It may say nothing about the top. The folder that a login begins in is
    // nothing to hide.
    let home = real(b".").await?.map(|home| home.to_vec());
    let mut home = home.unwrap_or_default();
    if drive(&home).is_some() {
        return Ok(true);
    }
    while home.ends_with(b"/") {
        home.pop();
    }
    match sftp.stat([&home[..], b"/.\\."].concat()).await {
        Ok(_) => Ok(true),
        // Whoever cannot say it either is taken for Windows. More is asked and
        // less is allowed then.
        Err(Error::Status(status)) => Ok(status.status_code != StatusCode::NoSuchFile),
        Err(error) => Err(error),
    }
}

/// Tells junctions from folders. Only for a server with Windows.
#[derive(Clone, Copy)]
pub(super) struct Junctions {
    /// What the server says when it is asked where a folder leads that is
    /// certainly none. Without that nobody can tell them.
    folder: Option<StatusCode>,
}

impl Junctions {
    /// `None` when the server does not have Windows.
    pub(super) async fn of(session: &Session) -> Result<Option<Self>, Fault> {
        if !session.has_windows {
            return Ok(None);
        }
        let folder = where_to(session, &ServerPath::top()).await?;
        // These say nothing about what it is.
        let says_nothing = [StatusCode::OpUnsupported, StatusCode::PermissionDenied];
        let folder = folder.filter(|status| !says_nothing.contains(status));
        Ok(Some(Self { folder }))
    }

    /// `None` when nobody can tell.
    pub(super) async fn is_one(
        self,
        session: &Session,
        path: &ServerPath,
    ) -> Result<Option<bool>, Fault> {
        match self.folder {
            None => Ok(None),
            folder => Ok(Some(where_to(session, path).await? != folder)),
        }
    }

    /// Those of the folders that are junctions, or `None` when nobody can tell.
    pub(super) async fn among(
        self,
        session: &Arc<Session>,
        folders: HashSet<ServerPath>,
    ) -> Result<Option<HashSet<ServerPath>>, Fault> {
        let mut asked = JoinSet::new();
        for folder in folders {
            let session = session.clone();
            asked.spawn(async move {
                let is_one = self.is_one(&session, &folder).await;
                is_one.map(|is_one| (folder, is_one))
            });
        }
        let mut found = self.folder.map(|_| HashSet::new());
        while let Some(answer) = asked.join_next().await {
            let (folder, is_one) = answer.map_err(|_| Fault::new(FaultCode::IoError))??;
            if let Some(found) = found.as_mut().filter(|_| is_one == Some(true)) {
                found.insert(folder);
            }
        }
        Ok(found)
    }

    /// Whether at least one of these folders is one. Fails when nobody can tell.
    pub(super) async fn are_there(
        self,
        session: &Arc<Session>,
        folders: &[ServerPath],
    ) -> Result<bool, Fault> {
        if folders.is_empty() {
            return Ok(false);
        }
        let found = self.among(session, folders.iter().cloned().collect());
        let found = found.await?;
        let found = found.ok_or_else(|| Fault::new(FaultCode::UnsupportedProvider));
        found.map(|found| !found.is_empty())
    }
}

/// The folder that a login begins in, when a junction can be on the way to it or
/// to what was chosen. It has another path too then, and the server does not say
/// which.
pub(super) struct HiddenHome(pub(super) ServerPath);

impl HiddenHome {
    /// Whether a folder seems to be this one.
    pub(super) async fn is_at(&self, session: &Session, path: &ServerPath) -> Result<bool, Fault> {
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
async fn where_to(session: &Session, path: &ServerPath) -> Result<Option<StatusCode>, Fault> {
    match session.sftp.readlink(path).await {
        Ok(_) => Ok(None),
        Err(Error::Status(status)) => Ok(Some(status.status_code)),
        Err(error) => Err(fault(error)),
    }
}
