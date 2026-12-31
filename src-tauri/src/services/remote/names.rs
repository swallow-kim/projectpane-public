//! Gives files, folders and links on servers their names. A new name never takes
//! the place of what has it already, and that nobody can tell what has a name
//! does not make it free.
use super::{
    logins::Session,
    paths::ServerPath,
    replace::RemoteStamp,
    scan::folded,
    sftp::{
        FSYNC, HARDLINK, Opened, POSIX_RENAME, about_name, all_names, fault, is_about_all, is_file,
        room,
    },
    turns::{Stop, Turn},
};
use crate::domain::{Fault, FaultCode};
use russh_sftp::client::error::Error;
use std::sync::Arc;
use tokio::join;

/// Why something is not on a server as it should be.
pub(super) struct WriteError {
    pub(super) fault: Fault,
    pub(super) left: Left,
}

/// What has become of the server when something has not worked.
pub(super) enum Left {
    /// All is as it was.
    Same,
    /// The file that was there is not whole any more.
    Partly,
    /// Nobody has heard whether it was done.
    Unclear(Option<Unheard>),
}

impl From<Fault> for WriteError {
    fn from(fault: Fault) -> Self {
        let left = Left::Same;
        Self { fault, left }
    }
}

impl WriteError {
    /// After a request that changes something. The server can have done it also
    /// when its answer is lost.
    pub(super) fn after(fault: Fault) -> Self {
        let left = match is_about_all(&fault) {
            true => Left::Unclear(None),
            false => Left::Same,
        };
        Self { fault, left }
    }

    /// It was about a file that should have got its name.
    pub(super) fn about(self, unheard: impl FnOnce() -> Unheard) -> Self {
        let left = match self.left {
            Left::Unclear(None) if is_about_all(&self.fault) => Left::Unclear(Some(unheard())),
            left => left,
        };
        Self { left, ..self }
    }
}

/// A file of ours that was about to get its name when the connection has ended.
pub(super) struct Unheard {
    /// What it was called until then.
    pub(super) part: ServerPath,
    pub(super) name: ServerPath,
    /// Nothing had the name before.
    pub(super) is_new: bool,
}

impl Unheard {
    /// Whether it has its name. Asked over another connection, and after this it
    /// cannot get it any more, as the file is removed if it does not.
    pub(super) async fn settle(&self, server: &Session) -> Result<bool, Fault> {
        let sftp = &server.sftp;
        let (part, removed) = join!(biased; sftp.lstat(&self.part), sftp.remove(&self.part));
        let was_there = match removed.map_err(fault) {
            Err(fault) if fault.code == FaultCode::NotFound => false,
            removed => removed.map(|_| true)?,
        };
        let named = match sftp.lstat(&self.name).await.map_err(fault) {
            Err(fault) if fault.code == FaultCode::NotFound => return Ok(false),
            named => RemoteStamp::from(&named?.attrs),
        };
        // Many servers give a file its new name before they take away the old
        // one.
        let has_both = part.is_ok_and(|part| RemoteStamp::from(&part.attrs) == named);
        Ok(!was_there || (self.is_new && has_both))
    }
}

/// Why nothing new could get the name `path`. A server does not say that the
/// name is taken.
pub(super) async fn refusal(server: &Session, path: &ServerPath, error: Error) -> Fault {
    let fault = about_name(error);
    if !is_about_all(&fault)
        && fault.code != FaultCode::NameNotAllowed
        && server.sftp.lstat(path).await.is_ok()
    {
        return Fault::new(FaultCode::DestinationExists);
    }
    fault
}

/// A path where nothing was a moment ago. Nobody else in this app puts something
/// there as long as this lives.
pub(super) struct Free {
    path: ServerPath,
    _turn: Turn,
}

impl Free {
    pub(super) async fn at(
        server: &Session,
        path: &ServerPath,
        stop: &Stop,
    ) -> Result<Self, Fault> {
        let turn = server.turns.take(path, stop).await?;
        match server.sftp.lstat(path).await.map_err(about_name) {
            Ok(_) => Err(Fault::new(FaultCode::DestinationExists)),
            Err(fault) if fault.code == FaultCode::NotFound => Ok(Self {
                path: path.clone(),
                _turn: turn,
            }),
            Err(fault) => Err(fault),
        }
    }
}

/// Whether the usual way to rename a file may replace another one, and there is
/// one that does not.
fn renames_by_link(server: &Session) -> bool {
    let has = |extension| server.extensions.contains_key(extension);
    has(HARDLINK) && !has(FSYNC)
}

/// Gives something another name that is free. It is never done in a way that
/// would replace what has the name by then, if there is another.
pub(super) async fn rename_new(
    server: &Session,
    from: &ServerPath,
    to: &Free,
    is_file: bool,
    stop: &Stop,
) -> Result<(), WriteError> {
    let (sftp, to) = (&server.sftp, &to.path);
    if is_file && renames_by_link(server) {
        stop.check()?;
        let Err(error) = sftp.hardlink(from, to).await else {
            return forget_name(server, from, to).await;
        };
        let refused = refusal(server, to, error).await;
        let is_final = [FaultCode::DestinationExists, FaultCode::NameNotAllowed];
        if is_about_all(&refused) || is_final.contains(&refused.code) {
            return Err(WriteError::after(refused));
        }
        // Not every disk has files with two names, and nothing is there yet.
    }
    stop.check()?;
    match sftp.rename(from, to).await {
        Ok(_) => Ok(()),
        Err(error) => Err(WriteError::after(refusal(server, to, error).await)),
    }
}

/// Takes away the old name of a file that has a new one by now. It belongs to
/// giving it that, so it is done also after a cancel.
async fn forget_name(
    server: &Session,
    old: &ServerPath,
    new: &ServerPath,
) -> Result<(), WriteError> {
    let refused = match server.sftp.remove(old).await.map_err(fault) {
        Err(fault) if fault.code != FaultCode::NotFound => fault,
        _ => return Ok(()),
    };
    if is_about_all(&refused) {
        return Err(WriteError::after(refused));
    }
    // Then it stays where it was.
    let left = match server.sftp.remove(new).await {
        Ok(_) => Left::Same,
        Err(_) => Left::Unclear(None),
    };
    let fault = refused;
    Err(WriteError { fault, left })
}

/// Puts a file or a link in the place of the one at `to`, in one go.
pub(super) async fn swap(
    server: &Session,
    from: &ServerPath,
    to: &ServerPath,
    stop: &Stop,
) -> Result<(), WriteError> {
    stop.check()?;
    let swapped = server.sftp.posix_rename(from, to).await;
    swapped
        .map(drop)
        .map_err(|error| WriteError::after(fault(error)))
}

/// Gives something another path on its server, where nothing is.
pub(super) async fn put_at(
    server: &Arc<Session>,
    from: &ServerPath,
    to: &ServerPath,
    stop: &Stop,
) -> Result<(), WriteError> {
    let sftp = &server.sftp;
    let refused = match Free::at(server, to, stop).await {
        Ok(free) => {
            let is_file = match renames_by_link(server) {
                true => is_file(&sftp.lstat(from).await.map_err(fault)?.attrs),
                false => false,
            };
            return rename_new(server, from, &free, is_file, stop).await;
        }
        Err(refused) => refused,
    };
    // Windows and macOS find a file also by its name in other letters. Then it
    // is this one, and has the name already for the usual way to rename it.
    if refused.code != FaultCode::DestinationExists
        || folded(from, true) != folded(to, true)
        || is_listed(server, to).await?
    {
        return Err(refused.into());
    }
    let _turn = server.turns.take(to, stop).await?;
    let (old, new) = join!(biased; sftp.lstat(from), sftp.lstat(to));
    let (old, new) = (old.map_err(fault)?.attrs, new.map_err(fault)?.attrs);
    if RemoteStamp::from(&old) != RemoteStamp::from(&new) {
        return Err(refused.into());
    }
    stop.check()?;
    let renamed = match server.extensions.contains_key(POSIX_RENAME) {
        true => sftp.posix_rename(from, to).await,
        false => sftp.rename(from, to).await,
    };
    renamed
        .map(drop)
        .map_err(|error| WriteError::after(fault(error)))
}

/// Whether its folder has the name exactly so.
async fn is_listed(server: &Arc<Session>, path: &ServerPath) -> Result<bool, Fault> {
    let folder = Opened::folder(server.clone(), &path.above()).await?;
    let (names, _) = all_names(folder, 4, &room()).await?;
    Ok(names.iter().any(|row| row.name == path.name()))
}
