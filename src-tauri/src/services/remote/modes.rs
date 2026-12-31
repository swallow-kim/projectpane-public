//! Permissions of files and folders on servers.
use super::{
    logins::Session,
    paths::ServerPath,
    sftp::{fault, stat},
    turns::Stop,
};
use crate::{
    domain::{EntryKind, Fault, FaultCode},
    platform::worker::RemoteStat,
};
use russh_sftp::{
    client::error::Error,
    protocol::{FileAttributes, Packet, StatusCode},
};
use std::sync::atomic::Ordering;
use tokio::join;

/// The usual request is about what a link leads to, and this one never is.
const LSETSTAT: &str = "lsetstat@openssh.com";

/// Something that is to get other permissions.
pub(super) struct Permissions<'a> {
    pub(super) session: &'a Session,
    pub(super) path: &'a ServerPath,
    /// What it was when it was chosen or made.
    pub(super) kind: EntryKind,
    /// Not every server tells where a link leads that was chosen.
    pub(super) may_be_link: bool,
}

/// What is there now.
#[derive(Clone, Copy)]
pub(super) struct Now {
    mode: Option<u32>,
    is_link: bool,
}

impl Permissions<'_> {
    /// Fails when something else has come into its place.
    pub(super) async fn now(&self) -> Result<Now, Fault> {
        let told = self.stat(false).await?;
        let is_link = told.kind == EntryKind::Link && self.may_be_link;
        let told = match is_link {
            true => self.stat(true).await?,
            false => told,
        };
        // Some servers do not tell what something is.
        let is_told = [told.kind, self.kind]
            .iter()
            .all(|kind| *kind != EntryKind::Unknown);
        let is_same = told.kind == self.kind || !is_told && told.kind != EntryKind::Link;
        let mode = told.mode;
        match is_same {
            true => Ok(Now { mode, is_link }),
            false => Err(Fault::new(FaultCode::RemoteChanged)),
        }
    }

    async fn stat(&self, follow: bool) -> Result<RemoteStat, Fault> {
        let sftp = &self.session.sftp;
        let told = match follow {
            true => sftp.stat(self.path).await,
            false => sftp.lstat(self.path).await,
        };
        Ok(stat(&told.map_err(fault)?.attrs))
    }

    /// Makes new ones from those that it has now, and says whether they are
    /// others. `to` gives `None` when it has to know those.
    pub(super) async fn change(
        &self,
        now: Now,
        to: impl Fn(Option<u32>) -> Option<u32>,
        stop: &Stop,
    ) -> Result<bool, Fault> {
        let session = self.session;
        let has_way =
            session.extensions.contains_key(LSETSTAT) && !session.is_old.load(Ordering::Relaxed);
        if now.is_link || !has_way {
            return self.set(now, &to, stop, false).await;
        }
        match self.set(now, &to, stop, true).await {
            Err(fault) if fault.code == FaultCode::IoError => {}
            done => return done,
        }
        // An old system has no way to do that. It says the same when a link has
        // come into its place.
        let now = self.now().await?;
        let done = self.set(now, &to, stop, false).await;
        if done.is_ok() {
            session.is_old.store(true, Ordering::Relaxed);
        }
        done
    }

    async fn set(
        &self,
        now: Now,
        to: &impl Fn(Option<u32>) -> Option<u32>,
        stop: &Stop,
        never_follows: bool,
    ) -> Result<bool, Fault> {
        let refusal = || Fault::new(FaultCode::UnsupportedProvider);
        let mode = to(now.mode).ok_or_else(refusal)?;
        if now.mode.is_some_and(|now| now & 0o7_777 == mode) {
            return Ok(false);
        }
        stop.check()?;
        let (session, path) = (self.session, self.path);
        let set = async {
            match never_follows {
                true => lsetstat(session, path, mode).await,
                false => set_mode(session, path, mode).await,
            }
        };
        let after = self.stat(now.is_link);
        let after = match session.answers_in_order() {
            true => {
                let (set, after) = join!(biased; set, after);
                set?;
                after
            }
            false => {
                set.await?;
                after.await
            }
        };
        // Some only say that they have done it.
        let after = after.ok().and_then(|after| after.mode);
        match after.is_none_or(|after| after & 0o777 == mode & 0o777) {
            true => Ok(true),
            false => Err(refusal()),
        }
    }
}

/// Of a link it is what that leads to.
pub(super) async fn set_mode(session: &Session, path: &ServerPath, mode: u32) -> Result<(), Fault> {
    let set = session.sftp.setstat(path, attributes(mode)).await;
    set.map(drop).map_err(fault)
}

async fn lsetstat(session: &Session, path: &ServerPath, mode: u32) -> Result<(), Fault> {
    let attributes = russh_sftp::ser::to_bytes(&attributes(mode));
    let attributes = attributes.map_err(|_| Fault::new(FaultCode::ProtocolError))?;
    let mut request = (path.len() as u32).to_be_bytes().to_vec();
    request.extend_from_slice(path);
    request.extend_from_slice(&attributes);
    match session.sftp.extended(LSETSTAT, request).await {
        Ok(Packet::Status(status)) if status.status_code == StatusCode::Ok => Ok(()),
        Ok(Packet::Status(status)) => Err(fault(status.into())),
        Ok(_) => Err(fault(Error::UnexpectedPacket)),
        Err(error) => Err(fault(error)),
    }
}

fn attributes(mode: u32) -> FileAttributes {
    FileAttributes {
        permissions: Some(mode),
        ..FileAttributes::empty()
    }
}
