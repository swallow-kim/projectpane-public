//! Permissions of files and folders on servers.
use super::{
    changes::{self, LSETSTAT, WriteError},
    logins::Session,
    paths::ServerPath,
    scan::says,
    sftp::{fault, is_about_all, stat},
    turns::Stop,
    watched::{Watched, changed},
};
use crate::{
    domain::{EntryKind, Fault, FaultCode},
    platform::worker::RemoteStat,
};
use std::sync::{Arc, atomic::Ordering};
use tokio::join;

/// Something that is to get other permissions.
pub(super) struct Permissions<'a> {
    pub(super) session: &'a Arc<Session>,
    /// The folder that it is in, or for one that we have made the folder itself.
    pub(super) place: &'a Watched,
    pub(super) path: &'a ServerPath,
    /// What it was when it was found or made. For a link that was chosen it is
    /// what that leads to.
    pub(super) kind: EntryKind,
    /// What that link says, when the server does not tell where it leads.
    pub(super) says: Option<&'a [u8]>,
}

/// What has become of the permissions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Change {
    /// They were right already.
    None,
    Done,
    /// The server has taken away a mark that should have stayed, such as setgid.
    Partly,
}

impl Permissions<'_> {
    /// Makes new ones from those that it has at that moment. `to` gives `None`
    /// when it has to know those.
    pub(super) async fn change(
        &self,
        to: impl Fn(Option<u32>) -> Option<u32>,
        stop: &Stop,
    ) -> Result<Change, WriteError> {
        let session = self.session;
        let has_way = self.says.is_none()
            && session.extensions.contains_key(LSETSTAT)
            && !session.is_old.load(Ordering::Relaxed);
        if has_way {
            match self.set(&to, stop, true).await {
                Err(error) if !error.is_unclear() && error.fault.code == FaultCode::IoError => {}
                done => return done,
            }
        }
        // An old system has no way to do that. It says the same when a link has
        // come into its place. So all is looked at again.
        let done = self.set(&to, stop, false).await;
        if has_way && done.is_ok() {
            session.is_old.store(true, Ordering::Relaxed);
        }
        done
    }

    async fn set(
        &self,
        to: &impl Fn(Option<u32>) -> Option<u32>,
        stop: &Stop,
        never_follows: bool,
    ) -> Result<Change, WriteError> {
        let (session, path) = (self.session, self.path);
        let refusal = || Fault::new(FaultCode::UnsupportedProvider);
        let (is_there, now) = join!(biased; self.place.look(session), self.now());
        is_there?;
        let now = now?;
        let mode = to(now).ok_or_else(refusal)?;
        // That can have taken long.
        self.place.look(session).await?;
        if now.is_some_and(|now| now & 0o7_777 == mode) {
            return Ok(Change::None);
        }
        let set = async {
            match never_follows {
                true => changes::set_own_mode(session, path, mode, stop).await,
                false => changes::set_mode(session, path, mode, stop).await,
            }
        };
        let after = self.stat(self.says.is_some());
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
        let after = match after {
            Ok(after) => after.mode,
            Err(fault) if is_about_all(&fault) => return Err(WriteError::unclear(fault)),
            Err(fault) if fault.code == FaultCode::NotFound => return Err(fault.into()),
            Err(_) => None,
        };
        // Some only say that they have done it, and then nobody knows.
        let unknown = || WriteError::unclear(Fault::new(FaultCode::OutcomeUnknown));
        let after = after.ok_or_else(unknown)? & 0o7_777;
        match after == mode {
            true => Ok(Change::Done),
            false if after & 0o777 == mode & 0o777 => Ok(Change::Partly),
            false => Err(refusal().into()),
        }
    }

    /// Those that it has. Fails when something else has come into its place.
    async fn now(&self) -> Result<Option<u32>, Fault> {
        let mut told = self.stat(false).await?;
        if let Some(before) = self.says {
            let is_same =
                told.kind == EntryKind::Link && *says(self.session, self.path).await? == *before;
            is_same.then_some(()).ok_or_else(changed)?;
            told = self.stat(true).await?;
        }
        // Some servers do not tell what something is.
        let is_told = [told.kind, self.kind]
            .iter()
            .all(|kind| *kind != EntryKind::Unknown);
        let is_same = told.kind == self.kind || !is_told && told.kind != EntryKind::Link;
        is_same.then_some(told.mode).ok_or_else(changed)
    }

    async fn stat(&self, follow: bool) -> Result<RemoteStat, Fault> {
        let sftp = &self.session.sftp;
        let told = match follow {
            true => sftp.stat(self.path).await,
            false => sftp.lstat(self.path).await,
        };
        Ok(stat(&told.map_err(fault)?.attrs))
    }
}
