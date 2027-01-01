//! Removes one thing at a time on servers, for good.
use super::{
    changes::{self, WriteError},
    logins::Session,
    paths::ServerPath,
    sftp::{fault, is_about_all, stat},
    turns::Stop,
    watched::{A_MOMENT, Watched, changed},
    windows::HiddenHome,
};
use crate::domain::{EntryKind, Fault, FaultCode, operations::ItemStatus};
use std::sync::Arc;
use tokio::{join, time::Instant};

/// Without it Windows has marked something as read-only.
const WRITE: u32 = 0o200;

/// A file, a link or an empty folder that is to go.
pub(super) struct Removal<'a> {
    pub(super) session: &'a Arc<Session>,
    /// The folder that it is in.
    pub(super) place: &'a Watched,
    /// For a folder, it as it was when it was found.
    pub(super) itself: Option<&'a Watched>,
    pub(super) path: &'a ServerPath,
    pub(super) kind: EntryKind,
    /// When somebody has looked whether it still is what was chosen. This is only
    /// for something that does not go with its whole folder.
    pub(super) asked: Option<Instant>,
    /// The folder that it must not be.
    pub(super) home: Option<&'a HiddenHome>,
    pub(super) stop: &'a Stop,
}

/// What the server has done.
pub(super) enum Removed {
    Gone,
    /// It is a folder with something in it. So says only Windows.
    Full,
    /// It was marked as read-only, and that may be lost now. For this reason it
    /// is still there, or nobody knows whether it is.
    Unmarked(ItemStatus, Fault),
}

impl Removal<'_> {
    /// Links to folders go like folders on Windows, and something that is marked
    /// as read-only goes as well, as on this PC.
    pub(super) async fn run(&self) -> Result<Removed, WriteError> {
        let is_folder = self.kind == EntryKind::Folder;
        let is_home = async {
            match self.home.filter(|_| is_folder) {
                Some(home) => home.is_at(self.session, self.path).await,
                None => Ok(false),
            }
        };
        let (look, is_home) = join!(biased; self.place.look(self.session), is_home);
        look?;
        if is_home? {
            return Err(Fault::new(FaultCode::ProtectedFolder).into());
        }
        // It may have had to wait for its turn.
        if self.asked.is_some_and(|asked| asked.elapsed() >= A_MOMENT) {
            self.now().await?;
        }
        let refusal = match self.request(is_folder).await {
            Err(error) if self.session.has_windows && says(&error, FaultCode::AccessDenied) => {
                error
            }
            removed => return removed,
        };
        if self.kind != EntryKind::Link {
            return self.without_mark(refusal).await;
        }
        match self.request(true).await {
            Err(error) if !error.is_unclear() && error.fault.code != FaultCode::Cancelled => {
                Err(refusal)
            }
            removed => removed,
        }
    }

    /// Nothing comes between the look at the folder that it is in and this. That
    /// one holds only for a moment.
    async fn request(&self, is_folder: bool) -> Result<Removed, WriteError> {
        let Self {
            session,
            path,
            stop,
            ..
        } = self;
        self.place.look(session).await?;
        let removed = match is_folder {
            true => changes::remove_folder(session, path, stop).await,
            false => changes::remove(session, path, stop).await,
        };
        match removed {
            Ok(()) => Ok(Removed::Gone),
            Err(error)
                if session.has_windows
                    && self.kind == EntryKind::Folder
                    && says(&error, FaultCode::IoError) =>
            {
                Ok(Removed::Full)
            }
            Err(error) => Err(error),
        }
    }

    /// The server has refused it. Without its mark that can be different.
    async fn without_mark(&self, refusal: WriteError) -> Result<Removed, WriteError> {
        let marked = match self.now().await {
            Ok(mode) => mode.filter(|mode| mode & WRITE == 0),
            Err(fault) if is_about_all(&fault) => return Err(fault.into()),
            // Nobody has chosen what is there by now.
            Err(_) => None,
        };
        let Some(marked) = marked else {
            return Err(refusal);
        };
        let open = changes::set_mode(self.session, self.path, marked | WRITE, self.stop).await;
        let removed = match open {
            Ok(()) => self.request(self.kind == EntryKind::Folder).await,
            // It may have lost its mark, but nobody has asked for more.
            Err(error) if error.is_unclear() => Err(error.fault.into()),
            Err(error) if error.fault.code == FaultCode::Cancelled => return Err(error),
            Err(_) => return Err(refusal),
        };
        let (is_unclear, fault) = match &removed {
            Ok(Removed::Gone) => return removed,
            Ok(_) => (false, None),
            Err(error) => (error.is_unclear(), Some(&error.fault)),
        };
        let marked = match fault.filter(|fault| is_about_all(fault)) {
            Some(fault) => Err(fault.clone()),
            None => self.mark(marked).await,
        };
        let marked = match marked {
            Err(fault) if is_unclear && fault.code == FaultCode::NotFound => {
                // It can still be in the folder that was there before.
                match self.place.look_anew(self.session).await {
                    Ok(()) => return Ok(Removed::Gone),
                    Err(fault) => Err(fault),
                }
            }
            marked => marked,
        };
        match marked {
            // So it is still there.
            Ok(()) => removed.map_err(|error| error.fault.into()),
            Err(fault) if !is_unclear && fault.code == FaultCode::NotFound => Err(fault.into()),
            Err(fault) => {
                let status = match is_unclear {
                    true => ItemStatus::Unknown,
                    false => ItemStatus::Failed,
                };
                Ok(Removed::Unmarked(status, fault))
            }
        }
    }

    /// Marks it as read-only once more, also when nobody wants the job any more.
    async fn mark(&self, mode: u32) -> Result<(), Fault> {
        let is_marked = |now: Option<u32>| now.is_some_and(|now| now & WRITE == 0);
        if is_marked(self.now().await?) {
            return Ok(());
        }
        let set = changes::set_mode(self.session, self.path, mode, &Stop::never()).await;
        set.map_err(|error| error.fault)?;
        // Some only say that they have done it.
        let marked = is_marked(self.now().await?).then_some(());
        marked.ok_or_else(|| Fault::new(FaultCode::ModeNotRestored))
    }

    /// Its permissions. This fails when it is not what was found here, or may not
    /// be: a request about those would go on to what a link leads to.
    async fn now(&self) -> Result<Option<u32>, Fault> {
        let told = self.session.sftp.lstat(self.path).await.map_err(fault)?;
        let told = stat(&told.attrs);
        if told.kind != self.kind {
            return Err(changed());
        }
        if let Some(itself) = self.itself {
            itself.look(self.session).await?;
        }
        self.place.look(self.session).await?;
        Ok(told.mode.map(|mode| mode & 0o7_777))
    }
}

/// Whether the server has refused it with this.
fn says(error: &WriteError, code: FaultCode) -> bool {
    !error.is_unclear() && error.fault.code == code
}
