//! Files that are to be copied. Somebody else can change one of them while it is
//! read, and then some of the copy would be of the old content and some of the
//! new one. So each is looked at right after it was opened, and once more when
//! all that was there then has been read. What was seen first counts to the end.
use super::{
    files::{End, Flow, on_disk},
    logins::Session,
    paths::ServerPath,
    sftp::{COPY_DATA, Opened, fault, is_about_all, stat},
    watched::{Watched, changed},
};
use crate::{
    domain::{EntryKind, Fault, FaultCode},
    platform::file_operations::PlannedPath,
};
use russh_sftp::protocol::FileAttributes;
use std::{
    fs::File,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{join, task::spawn_blocking};

pub(super) enum Source {
    Pc(PlannedPath),
    /// What somebody has made of a file from a server. It gets the time that
    /// the server gives it, as if it had been edited there.
    Edited(PlannedPath),
    Server {
        session: Arc<Session>,
        path: ServerPath,
        /// As they were in the list of its folder, when that has told them.
        size: Option<u64>,
        mode: Option<u32>,
        /// The folder that it is in, when its copy is on the same server. Then
        /// links are copied themselves, so it was none and is not behind one.
        place: Option<Arc<Watched>>,
    },
}

/// A file that is open to be copied.
pub(super) struct Content {
    pub(super) end: End,
    first: Seen,
    /// How much there was at the first look. `None` for a file with something in
    /// it that does not say how much.
    size: Option<u64>,
    mode: Option<u32>,
    /// The time that a copy of it gets.
    modified: Option<SystemTime>,
    /// Whether it can be in the very file that it goes to.
    pub(super) can_be_there: bool,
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
        let (session, path, size, place) = match self {
            Self::Pc(path) | Self::Edited(path) => {
                let path = path.clone();
                let open = move || -> Result<_, Fault> {
                    let file = path.read()?;
                    Ok((Seen::on_pc(&file)?, file))
                };
                let opened = spawn_blocking(open).await;
                let (first, file) = opened.map_err(|_| Fault::new(FaultCode::IoError))??;
                let mut content = Content::new(End::pc(file), first, None);
                if matches!(self, Self::Edited(_)) {
                    (content.modified, content.can_be_there) = (None, false);
                }
                content.begin(flow, piece).await?;
                return Ok(content);
            }
            Self::Server {
                session,
                path,
                size,
                place,
                ..
            } => (session, path, *size, place),
        };
        let seen = |told: &FileAttributes| {
            let mut seen = Seen::on_server(told);
            seen.size = seen.size.or(size);
            seen
        };
        // Nobody can do anything with a file of which nobody may do anything.
        let mode = |told: &FileAttributes| {
            let told = told.permissions.filter(|mode| *mode != 0);
            told.or(self.mode())
        };
        let piece = piece.min(session.piece());
        let copies_itself = to.is_some_and(|to| copies_itself(session, to));
        let most = if copies_itself { 0 } else { piece };
        // Nothing else can be opened any more when this is asked.
        let is_there = async {
            let Some(place) = place else {
                return Ok(());
            };
            let (is_there, is_link) = join!(biased; place.look(session), is_link(session, path));
            is_there?;
            match is_link? {
                true => Err(changed()),
                false => Ok(()),
            }
        };
        let file = match Opened::file(session.clone(), path).await {
            Ok(file) => Arc::new(file),
            Err(fault) if is_about_all(&fault) => return Err(fault),
            // That it is not there any more says less than where it has gone.
            Err(fault) => return Err(is_there.await.err().unwrap_or(fault)),
        };
        if size.is_some_and(|size| size > most) || !session.answers_in_order() {
            let (is_there, told) = join!(biased; is_there, file.stat());
            is_there?;
            let told = told?;
            let mut content = Content::new(End::Server(file), seen(&told), mode(&told));
            content.begin(flow, most).await?;
            return Ok(content);
        }
        // One comes after the other there, so all can be asked at once.
        let read = async { join!(biased; file.stat(), file.read(0, piece), file.stat()) };
        let ask = async { Ok(join!(biased; is_there, read)) };
        let (is_there, (told, data, later)) = flow.in_turn(ask).await?;
        is_there?;
        let (told, data) = (told?, data?);
        let mut content = Content::new(End::Server(file), seen(&told), mode(&told));
        match (told.size, data) {
            (Some(0), None) => content.has_read(Vec::new(), Seen::on_server(&later?))?,
            (Some(size @ 1..), Some(mut data)) if data.len() as u64 >= size => {
                data.truncate(size as usize);
                content.has_read(data, Seen::on_server(&later?))?;
            }
            // It is larger than the list has told, or does not tell its size.
            _ => content.begin(flow, most).await?,
        }
        Ok(content)
    }

    /// The permissions, when the list of its folder has told them.
    pub(super) fn mode(&self) -> Option<u32> {
        match self {
            Self::Pc(_) | Self::Edited(_) => None,
            Self::Server { mode, .. } => *mode,
        }
    }

    /// Whether a copy on `to` gets the same permissions. What a server with
    /// Windows tells is made up: everybody could write into the copy. And with
    /// ours it would only take a file for one that nobody may change.
    pub(super) fn gives_mode(&self, to: &Session) -> bool {
        match self {
            Self::Pc(_) | Self::Edited(_) => false,
            Self::Server { session, .. } => !session.has_windows && !to.has_windows,
        }
    }
}

async fn is_link(session: &Session, path: &ServerPath) -> Result<bool, Fault> {
    let told = session.sftp.lstat(path).await.map_err(fault)?;
    Ok(stat(&told.attrs).kind == EntryKind::Link)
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
            size: first.size,
            mode,
            modified: first.modified,
            can_be_there: true,
            data: None,
            later: None,
        }
    }

    /// `None` when nobody knows how much is in it.
    pub(super) fn size(&self) -> Option<u64> {
        self.size
    }

    pub(super) fn mode(&self) -> Option<u32> {
        self.mode
    }

    pub(super) fn modified(&self) -> Option<SystemTime> {
        self.modified
    }

    /// Finds out whether there is something in a file that says that there is
    /// nothing. Linux does so for what it only makes up when somebody reads it.
    async fn begin(&mut self, flow: &Flow, most: u64) -> Result<(), Fault> {
        if self.size.is_some_and(|size| size > 0) {
            return self.take_in(flow, most).await;
        }
        let read = self.end.read(0, self.end.piece().min(1 << 10));
        let data = match &self.end {
            End::Pc(_) => read.await?,
            End::Server(_) => flow.in_turn(read).await?,
        };
        let is_empty = match data {
            None => true,
            Some(data) => data.is_empty() && self.size == Some(0),
        };
        self.size = is_empty.then_some(0);
        self.first.size = self.first.size.or(self.size);
        self.data = is_empty.then(Vec::new);
        Ok(())
    }

    /// Reads all of it when it is no more than `most`.
    pub(super) async fn take_in(&mut self, flow: &Flow, most: u64) -> Result<(), Fault> {
        let size = match self.size {
            Some(size @ 1..) if size <= most && self.data.is_none() => size,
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
        let mut seen = match &self.end {
            End::Pc(file) => on_disk(file, Seen::on_pc).await?,
            End::Server(file) => Seen::on_server(&file.stat().await?),
        };
        // Only the list has told its size. So whether that is still right only
        // shows where it should end.
        if seen.size.is_none()
            && let Some(size) = self.size
        {
            let more = self.end.read(size, 1).await?;
            let has_more = more.is_some_and(|more| !more.is_empty());
            seen.size = Some(size + u64::from(has_more));
        }
        Ok(seen)
    }

    /// Whether it seems that more was added to it since the first look, and that
    /// is all. Fails when it can have another content by now. It is asked when
    /// all has been read.
    pub(super) async fn has_grown(&self) -> Result<bool, Fault> {
        match self.later {
            Some(later) => self.compare(&later),
            None => self.compare(&self.look().await?),
        }
    }

    /// The same, but it fails also when more was added to it.
    pub(super) async fn stays(&self) -> Result<(), Fault> {
        match self.has_grown().await? {
            true => Err(self.end.changed()),
            false => Ok(()),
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
