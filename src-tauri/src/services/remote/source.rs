//! Files that are to be copied. Somebody else can change one of them while it is
//! read, and then some of the copy would be of the old content and some of the
//! new one. So each is looked at right after it was opened, and once more when
//! all that was there then has been read.
use super::{
    files::{End, Flow, on_disk},
    logins::Session,
    paths::ServerPath,
    sftp::{COPY_DATA, Opened},
};
use crate::{
    domain::{Fault, FaultCode},
    platform::file_operations::PlannedPath,
};
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use std::{
    fs::File,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{join, task::spawn_blocking};

pub(super) enum Source {
    Pc(PlannedPath),
    Server {
        session: Arc<Session>,
        path: ServerPath,
        /// As they were in the list of its folder.
        size: u64,
        mode: Option<u32>,
    },
}

/// A file that is open to be copied.
pub(super) struct Content {
    pub(super) end: End,
    first: Seen,
    mode: Option<u32>,
    /// All that was there at the first look, when that is not much.
    pub(super) data: Option<Vec<u8>>,
    /// The look after all of that was read.
    later: Option<Seen>,
}

/// What nearly always changes together with the content of a file. Not every
/// server tells it.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Seen {
    size: Option<u64>,
    modified: Option<SystemTime>,
}

impl Seen {
    fn on_pc(file: &File) -> Result<Self, Fault> {
        let about = file.metadata()?;
        Ok(Self {
            size: Some(about.len()),
            modified: Some(about.modified()?),
        })
    }

    fn on_server(told: &FileAttributes) -> Self {
        let since = |seconds: u32| UNIX_EPOCH + Duration::from_secs(seconds.into());
        Self {
            size: told.size,
            modified: told.mtime.map(since),
        }
    }
}

impl Source {
    /// Opens it for a copy on the server `to`, or on this PC. What is so small
    /// that each server needs only one request for it is read at once, but not
    /// what a server copies by itself.
    pub(super) async fn open(
        &self,
        flow: &Flow,
        to: Option<&Arc<Session>>,
    ) -> Result<Content, Fault> {
        let piece = to.map_or(u64::MAX, |to| to.piece());
        let (session, path, size) = match self {
            Self::Pc(path) => {
                let path = path.clone();
                let open = move || -> Result<_, Fault> {
                    let file = path.read()?;
                    Ok((Seen::on_pc(&file)?, file))
                };
                let opened = spawn_blocking(open).await;
                let (first, file) = opened.map_err(|_| Fault::new(FaultCode::IoError))??;
                let mut content = Content::new(End::pc(file), first, None);
                content.take_in(flow, piece).await?;
                return Ok(content);
            }
            Self::Server {
                session,
                path,
                size,
                ..
            } => (session, path, *size),
        };
        let piece = piece.min(session.piece());
        let stays = to.is_some_and(|to| copies_itself(session, to));
        let most = if stays { 0 } else { piece };
        let nothing = FileAttributes::empty();
        let file = Opened::file(session.clone(), path, OpenFlags::READ, nothing).await?;
        let file = Arc::new(file);
        if size > most || !session.answers_in_order() {
            let first = file.stat().await?;
            let seen = Seen::on_server(&first);
            let mut content = Content::new(End::Server(file), seen, first.permissions);
            content.take_in(flow, most).await?;
            return Ok(content);
        }
        // One comes after the other there, so all can be asked at once.
        let ask = async { Ok(join!(biased; file.stat(), file.read(0, piece), file.stat())) };
        let (first, data, later) = flow.in_turn(ask).await?;
        let (first, data) = (first?, data?);
        let seen = Seen::on_server(&first);
        let mut content = Content::new(End::Server(file), seen, first.permissions);
        match (seen.size, data) {
            (Some(0), None) => content.has_read(Vec::new(), Seen::on_server(&later?))?,
            (Some(size @ 1..), Some(mut data)) if data.len() as u64 >= size => {
                data.truncate(size as usize);
                content.has_read(data, Seen::on_server(&later?))?;
            }
            // It is larger than the list has told, or does not tell its size.
            _ => {}
        }
        content.take_in(flow, most).await?;
        Ok(content)
    }

    /// The permissions, when the list of its folder has told them.
    pub(super) fn mode(&self) -> Option<u32> {
        match self {
            Self::Pc(_) => None,
            Self::Server { mode, .. } => *mode,
        }
    }

    /// Whether a copy on `to` gets the same permissions. What a server with
    /// Windows tells is made up: everybody could write into the copy. And with
    /// ours it would only take a file for one that nobody may change.
    pub(super) fn gives_mode(&self, to: &Session) -> bool {
        match self {
            Self::Pc(_) => false,
            Self::Server { session, .. } => !session.has_windows && !to.has_windows,
        }
    }
}

/// Whether a server can copy files by itself from the one to the other.
pub(super) fn copies_itself(from: &Arc<Session>, to: &Arc<Session>) -> bool {
    Arc::ptr_eq(from, to) && from.extensions.contains_key(COPY_DATA)
}

impl Content {
    fn new(end: End, first: Seen, mode: Option<u32>) -> Self {
        Self {
            end,
            first,
            mode,
            data: None,
            later: None,
        }
    }

    /// As it was at first. Linux tells 0 for what it only makes up when somebody
    /// reads it.
    pub(super) fn size(&self) -> Option<u64> {
        self.first.size
    }

    pub(super) fn mode(&self) -> Option<u32> {
        self.mode
    }

    pub(super) fn modified(&self) -> Option<SystemTime> {
        self.first.modified
    }

    /// Reads all of it when it is no more than `most`. When more has come
    /// meanwhile it is read once again, as nobody has got anything of it yet.
    pub(super) async fn take_in(&mut self, flow: &Flow, most: u64) -> Result<(), Fault> {
        if self.data.is_none() {
            self.read(flow, most).await?;
        }
        if let Some(later) = self.later
            && self.compare(&later)?
        {
            (self.first, self.data, self.later) = (later, None, None);
            self.read(flow, most).await?;
        }
        Ok(())
    }

    async fn read(&mut self, flow: &Flow, most: u64) -> Result<(), Fault> {
        let size = match self.first.size {
            Some(size @ 1..) if size <= most => size,
            _ => return Ok(()),
        };
        let read = self.end.read_all(0, size);
        let data = match &self.end {
            End::Pc(_) => read.await?,
            End::Server(_) => flow.in_turn(read).await?,
        };
        let later = self.look().await?;
        self.has_read(data, later)
    }

    fn has_read(&mut self, data: Vec<u8>, later: Seen) -> Result<(), Fault> {
        self.compare(&later)?;
        (self.data, self.later) = (Some(data), Some(later));
        Ok(())
    }

    async fn look(&self) -> Result<Seen, Fault> {
        match &self.end {
            End::Pc(file) => on_disk(file, Seen::on_pc).await,
            End::Server(file) => Ok(Seen::on_server(&file.stat().await?)),
        }
    }

    /// Whether more was added to it since the first look. Fails when it can have
    /// another content by now. It is asked when all has been read.
    pub(super) async fn has_grown(&self) -> Result<bool, Fault> {
        match self.later {
            Some(later) => self.compare(&later),
            None => self.compare(&self.look().await?),
        }
    }

    fn compare(&self, later: &Seen) -> Result<bool, Fault> {
        match (self.first.size, later.size) {
            (Some(first), Some(later)) if later > first => Ok(true),
            // What Linux makes up has a new time whenever somebody looks.
            (Some(0), Some(0)) => Ok(false),
            _ if *later == self.first => Ok(false),
            _ => Err(self.end.changed()),
        }
    }
}

/// What is to be said about a copy that is there.
pub(super) fn note(has_grown: bool, is_all_kept: bool) -> Option<FaultCode> {
    match (has_grown, is_all_kept) {
        (true, _) => Some(FaultCode::SourceGrew),
        (false, false) => Some(FaultCode::NotAllKept),
        (false, true) => None,
    }
}
