//! Puts files on servers. A file gets its name when it is whole, unless the
//! server leaves no other way than to write into the one that is there.
//!
//! What is there is looked at again right before it goes, as somebody else can
//! have changed it since the person was asked. An answer that nobody understands
//! never means that a name is free, or that two files are the same.
use super::{
    files::{End, Flow},
    logins::Session,
    names::{Free, Left, Unheard, WriteError, refusal, rename_new, swap},
    paths::ServerPath,
    scan::{Leads, There, folded, there_at},
    sftp::{Opened, POSIX_RENAME, fault, is_about_all, is_file, text},
    source::{Content, Source, note},
};
use crate::{
    domain::{Fault, FaultCode},
    services::id::new_id,
};
use russh_sftp::{
    client::error::Error,
    protocol::{FileAttributes, Name, OpenFlags, SftpString},
};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::join;

/// What a file on a server is changed by nearly always when it is written. The
/// server need not tell it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RemoteStamp {
    pub size: Option<u64>,
    pub mtime: Option<u32>,
}

impl From<&FileAttributes> for RemoteStamp {
    fn from(told: &FileAttributes) -> Self {
        Self {
            size: told.size,
            mtime: told.mtime,
        }
    }
}

/// The permissions without the bits that lend a file the rights of its owner,
/// as they were not given for another content.
const MODE: u32 = 0o777;

/// How many seconds a time may be away from the one that a file should have.
/// Some disks only know every other second.
const CLOSE: u32 = 2;

fn seconds(time: SystemTime) -> Option<u32> {
    let since = time.duration_since(UNIX_EPOCH).ok()?;
    since.as_secs().try_into().ok()
}

/// What a file gets from the one that it is a copy of besides the content.
fn besides(modified: Option<SystemTime>, mode: Option<u32>) -> FileAttributes {
    let modified = modified.and_then(seconds);
    FileAttributes {
        atime: modified,
        mtime: modified,
        ..permissions(mode)
    }
}

fn permissions(mode: Option<u32>) -> FileAttributes {
    FileAttributes {
        permissions: mode,
        ..FileAttributes::empty()
    }
}

/// Puts the content of `source` at `target`, where only `there` may be. A file
/// that is replaced keeps its owner and permissions, and a link to it stays a
/// link. Tells what is amiss with the file that is there after that.
pub(super) async fn put(
    flow: &Arc<Flow>,
    source: &Source,
    server: &Arc<Session>,
    target: &ServerPath,
    there: &There,
) -> Result<Option<FaultCode>, WriteError> {
    let open = source.open(flow, Some(server));
    let There::File(stamp, leads) = there else {
        let gives_mode = source.gives_mode(server);
        let make = |mode| Part::make(flow, server, target, mode);
        let (content, part) = match source.mode() {
            None if gives_mode => {
                // The server may only tell it now.
                let content = open.await?;
                let part = make(content.mode().map(|mode| mode & MODE)).await;
                (Ok(content), part)
            }
            mode => {
                let mode = mode.filter(|_| gives_mode).map(|mode| mode & MODE);
                join!(biased; open, make(mode))
            }
        };
        return part?.fill(content, target, None, gives_mode).await;
    };
    let old = Old {
        target,
        stamp: *stamp,
        leads: leads.as_deref(),
    };
    let (content, place) = join!(biased; open, Place::of(flow, server, &old));
    match place? {
        Place::Beside(part, path) => part.fill(content, &path, Some(&old), false).await,
        Place::Itself => old.write_over(flow, content?, server).await,
    }
}

/// A file that is to be replaced, as the person was asked about it.
struct Old<'a> {
    target: &'a ServerPath,
    stamp: RemoteStamp,
    /// When there is a link at `target`.
    leads: Option<&'a Leads>,
}

/// The same file as it is now.
struct Found {
    /// Without links, unless the server does not tell that.
    path: ServerPath,
    about: FileAttributes,
}

enum Place {
    /// It takes the place of the file with this path when it is whole.
    Beside(Part, ServerPath),
    /// The content goes into the file that is there.
    Itself,
}

impl Place {
    async fn of(flow: &Arc<Flow>, server: &Arc<Session>, old: &Old<'_>) -> Result<Self, Fault> {
        let there = old.find(server).await?;
        // Another file must not be open to others than this one, and Windows
        // does not tell who may do what with a file.
        let can_swap = server.extensions.contains_key(POSIX_RENAME)
            && !server.has_windows
            && !old.is_behind_a_link();
        let Some(rights) = Rights::of(&there.about).filter(|_| can_swap) else {
            return Ok(Self::Itself);
        };
        let part = match Part::make(flow, server, &there.path, Some(rights.mode)).await {
            Ok(part) => part,
            // The folder takes no new files.
            Err(fault) if fault.code == FaultCode::AccessDenied => return Ok(Self::Itself),
            Err(fault) => return Err(fault),
        };
        match part.take_after(&rights).await {
            Ok(true) => Ok(Self::Beside(part, there.path)),
            Ok(false) => {
                part.remove().await;
                Ok(Self::Itself)
            }
            Err(fault) => {
                part.remove().await;
                Err(fault)
            }
        }
    }
}

/// Something is not there any more.
fn gone(fault: Fault) -> Fault {
    if fault.code == FaultCode::NotFound {
        return Fault::new(FaultCode::RemoteChanged);
    }
    fault
}

impl Old<'_> {
    /// Then nobody has told the path of the file itself, but of the link.
    fn is_behind_a_link(&self) -> bool {
        matches!(self.leads, Some(Leads::Says(_)))
    }

    /// Fails when it is another file than the one that the person was asked
    /// about, also when that is because a link leads somewhere else.
    async fn find(&self, server: &Session) -> Result<Found, Fault> {
        let sftp = &server.sftp;
        let (path, leads, about) = match self.leads {
            None => {
                let about = sftp.lstat(self.target).await;
                (self.target, Ok(None), about)
            }
            Some(Leads::To(real)) => {
                let leads = Leads::of(server, self.target);
                let (leads, about) = join!(biased; leads, sftp.lstat(real));
                (real, leads.map(Some), about)
            }
            Some(Leads::Says(_)) => {
                let leads = Leads::of(server, self.target);
                let (leads, about) = join!(biased; leads, sftp.stat(self.target));
                (self.target, leads.map(Some), about)
            }
        };
        let leads = match leads {
            Err(fault) if is_about_all(&fault) => return Err(fault),
            // It is no link any more.
            Err(_) => return Err(Fault::new(FaultCode::RemoteChanged)),
            Ok(leads) => leads,
        };
        let about = about.map_err(fault).map_err(gone)?.attrs;
        let is_same = is_file(&about) && RemoteStamp::from(&about) == self.stamp;
        if !is_same || leads.as_ref() != self.leads {
            return Err(Fault::new(FaultCode::RemoteChanged));
        }
        let path = path.clone();
        Ok(Found { path, about })
    }

    /// Writes into the file that is there. The content can be from this very
    /// file: it can have another name, be on another server of the list as well,
    /// or be on a network drive of this PC. So nothing is written before it is
    /// certain that both are not the same.
    async fn write_over(
        &self,
        flow: &Arc<Flow>,
        mut content: Content,
        server: &Arc<Session>,
    ) -> Result<Option<FaultCode>, WriteError> {
        let stop = flow.stop();
        let path = match self.leads {
            Some(Leads::To(real)) => real,
            _ => self.target,
        };
        // Until all of it is written.
        let _turn = server.turns.take(path, stop).await?;
        // What fails already now has changed nothing.
        content.take_in(flow, server.piece()).await?;
        // After the content, as it can be this file and grow all the time.
        let now = self.find(server).await?.about;
        let Some((size, new_size)) = now.size.zip(content.size()) else {
            return Err(Fault::new(FaultCode::UnsupportedProvider).into());
        };
        let modified = content.modified().and_then(seconds);
        let open = async |flags| {
            let nothing = FileAttributes::empty();
            stop.check()?;
            Opened::file(server.clone(), path, flags, nothing).await
        };
        let times = now.mtime.zip(modified);
        let is_other = size != new_size || times.is_some_and(|(there, new)| there != new);
        if !is_other {
            let there = open(OpenFlags::READ).await.map_err(gone)?;
            let there = End::Server(Arc::new(there));
            if flow.is_same(&content, &there).await? {
                return Ok(note(false, times.is_some()));
            }
            // That can have taken long.
            self.find(server).await?;
        }
        if content.has_grown().await? {
            return Err(content.end.changed().into());
        }
        let mut full = None;
        if size == new_size {
            let write_into = async {
                let file = open(OpenFlags::WRITE).await?;
                stop.check()?;
                file.write(0, Vec::new()).await?;
                Ok(file)
            };
            match write_into.await {
                Ok(file) => full = Some(file),
                Err(fault) if is_about_all(&fault) || fault.code == FaultCode::Cancelled => {
                    return Err(fault.into());
                }
                // Some servers only write a file anew.
                Err(_) => {}
            }
        }
        let is_full = full.is_some();
        let file = match full {
            Some(file) => file,
            None => {
                let empty = open(OpenFlags::WRITE | OpenFlags::TRUNCATE).await;
                empty.map_err(|fault| WriteError {
                    // Without an answer it can be empty by now.
                    left: match is_about_all(&fault) {
                        true => Left::Partly,
                        false => Left::Same,
                    },
                    fault: gone(fault),
                })?
            }
        };
        let file = Arc::new(file);
        let write = async {
            let to = End::Server(file.clone());
            let written = flow.copy_all(&mut content, &to, is_full).await?;
            // It is whole by now, but nothing else is changed after a cancel.
            let modified = content.modified().filter(|_| !stop.has_come());
            let besides = besides(modified, None);
            let is_kept = finish(&file, path, self.is_behind_a_link(), written, besides).await?;
            match content.has_grown().await? {
                false => Ok(note(false, is_kept)),
                true => Err(content.end.changed()),
            }
        };
        write.await.map_err(|fault| WriteError {
            fault,
            left: match is_full && !file.is_changed() {
                true => Left::Same,
                false => Left::Partly,
            },
        })
    }
}

/// Who may do what with a file. There are none of these when the server does not
/// tell all of it.
#[derive(PartialEq, Eq)]
struct Rights {
    owner: (u32, u32),
    mode: u32,
}

impl Rights {
    fn of(file: &FileAttributes) -> Option<Self> {
        Some(Self {
            owner: (file.uid?, file.gid?),
            mode: file.permissions? & MODE,
        })
    }
}

/// The last requests about a file that has all its content, and a look at what
/// has its path then, or what a link there leads to. Some servers only store it
/// when it is closed. Tells whether it has got a time, and all that it was given
/// `besides`.
async fn finish(
    file: &Opened,
    path: &ServerPath,
    is_link: bool,
    written: u64,
    besides: FileAttributes,
) -> Result<bool, Fault> {
    let sftp = &file.session.sftp;
    let look = async {
        match is_link {
            true => sftp.stat(path).await,
            false => sftp.lstat(path).await,
        }
    };
    let (modified, mode) = (besides.mtime, besides.permissions);
    let (given, itself, closed, there) =
        join!(biased; file.set(besides), file.stat(), file.close(), look);
    closed?;
    let there = there.map_err(fault).map_err(gone)?.attrs;
    let owner = |file: &FileAttributes| file.uid.zip(file.gid);
    let is_other = |itself: &FileAttributes| {
        let owners = owner(itself).zip(owner(&there));
        owners.is_some_and(|(itself, there)| itself != there)
    };
    // Somebody has put something else in its place.
    if !is_file(&there) || itself.is_ok_and(|itself| is_other(&itself)) {
        return Err(Fault::new(FaultCode::RemoteChanged));
    }
    if there.size.is_some_and(|size| size != written) {
        return Err(Fault::new(FaultCode::IoError));
    }
    // Not every server does what it says, or tells how it is now.
    let has_time = match (modified, there.mtime) {
        (Some(modified), Some(there)) => modified.abs_diff(there) <= CLOSE,
        (modified, _) => modified.is_some() && given.is_ok(),
    };
    let has_mode = match (mode, there.permissions) {
        (Some(mode), Some(there)) => mode == there & MODE,
        (mode, _) => mode.is_none() || given.is_ok(),
    };
    Ok(has_time && has_mode)
}

/// A file on the server that has another name until it is whole.
struct Part {
    flow: Arc<Flow>,
    file: Arc<Opened>,
    path: ServerPath,
    /// The permissions that it was made for.
    mode: Option<u32>,
}

impl Part {
    async fn make(
        flow: &Arc<Flow>,
        server: &Arc<Session>,
        beside: &ServerPath,
        mode: Option<u32>,
    ) -> Result<Self, Fault> {
        let path = beside.beside(part_name()?)?;
        flow.stop().check()?;
        // Whoever cleans up has to know it also when no answer comes.
        flow.parts().insert(path.clone());
        let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE;
        // Never open to more people than the file will be in the end.
        let attributes = permissions(mode.map(|mode| mode | 0o600));
        match Opened::file(server.clone(), &path, flags, attributes).await {
            Ok(file) => Ok(Self {
                flow: flow.clone(),
                file: Arc::new(file),
                path,
                mode,
            }),
            Err(fault) => {
                if !is_about_all(&fault) {
                    flow.parts().remove(&path);
                }
                Err(fault)
            }
        }
    }

    /// Gets the rights of the file that it will replace. It is told whether that
    /// has worked.
    async fn take_after(&self, other: &Rights) -> Result<bool, Fault> {
        let mode = permissions(self.mode);
        let (_, told) = join!(biased; self.file.set(mode.clone()), self.file.stat());
        let mut told = match told {
            Err(fault) if !is_about_all(&fault) => return Ok(false),
            told => told?,
        };
        if told.uid.zip(told.gid) != Some(other.owner) {
            // Only for root, and for the groups that somebody is in.
            let owner = FileAttributes {
                uid: Some(other.owner.0),
                gid: Some(other.owner.1),
                ..FileAttributes::empty()
            };
            let (set_owner, set_mode) = (self.file.set(owner), self.file.set(mode));
            let (_, _, again) = join!(biased; set_owner, set_mode, self.file.stat());
            told = again?;
        }
        Ok(Rights::of(&told).as_ref() == Some(other))
    }

    /// Fills it with `content` and gives it the name `path`. There may only be
    /// `old`, or nothing. A new one can get the permissions of the content.
    async fn fill(
        self,
        content: Result<Content, Fault>,
        path: &ServerPath,
        old: Option<&Old<'_>>,
        gets_mode: bool,
    ) -> Result<Option<FaultCode>, WriteError> {
        let done = self.try_fill(content, path, old, gets_mode).await;
        match &done {
            Ok(_) => {
                self.flow.parts().remove(&self.path);
            }
            // Whoever cleans up finds out whether it is still there.
            Err(error) if matches!(error.left, Left::Unclear(_)) => {}
            Err(_) => self.remove().await,
        }
        done
    }

    async fn try_fill(
        &self,
        content: Result<Content, Fault>,
        path: &ServerPath,
        old: Option<&Old<'_>>,
        gets_mode: bool,
    ) -> Result<Option<FaultCode>, WriteError> {
        let (mut content, stop) = (content?, self.flow.stop());
        let server = &self.file.session;
        let mode = content.mode().map(|mode| mode & MODE);
        let mode = mode.filter(|_| gets_mode);
        if let Some((made, mode)) = self.mode.zip(mode)
            && made & !mode != 0
        {
            // Fewer people may read it than when its folder was listed.
            self.file.set(permissions(Some(mode | 0o600))).await?;
        }
        let to = End::Server(self.file.clone());
        let written = self.flow.copy_all(&mut content, &to, false).await?;
        let besides = besides(content.modified(), mode);
        let finish = finish(&self.file, &self.path, false, written, besides);
        let Some(old) = old else {
            let free = Free::at(server, path, stop);
            let (kept, grown, free) = join!(biased; finish, content.has_grown(), free);
            let is_kept = kept? && gets_mode == mode.is_some();
            let has_grown = grown?;
            let named = rename_new(server, &self.path, &free?, true, stop).await;
            named.map_err(|error| error.about(|| unheard(&self.path, path, true)))?;
            return Ok(note(has_grown, is_kept));
        };
        let look = async {
            let turn = server.turns.take(path, stop).await?;
            old.find(server).await.map(|_| turn)
        };
        let (kept, grown, turn) = join!(biased; finish, content.has_grown(), look);
        let is_kept = kept?;
        if grown? {
            return Err(content.end.changed().into());
        }
        let _turn = turn?;
        let swapped = swap(server, &self.path, path, stop).await;
        swapped.map_err(|error| error.about(|| unheard(&self.path, path, false)))?;
        Ok(note(false, is_kept))
    }

    async fn remove(&self) {
        remove_part(
            &self.flow,
            &self.file.session,
            &self.path,
            self.file.close(),
        )
        .await;
    }
}

/// What a file is called until it is whole. No other has this name.
pub(super) fn part_name() -> Result<String, Fault> {
    let id = new_id()?.replace('-', "");
    Ok(format!(".projectpane-{}.part", &id[..16]))
}

fn unheard(part: &ServerPath, name: &ServerPath, is_new: bool) -> Unheard {
    let (part, name) = (part.clone(), name.clone());
    Unheard { part, name, is_new }
}

/// Closes and removes a file that did not become whole. It stays in the list of
/// `flow` when that does not work.
async fn remove_part(
    flow: &Flow,
    server: &Session,
    path: &ServerPath,
    close: impl Future<Output = Result<(), Fault>>,
) {
    let (_, removed) = join!(biased; close, server.sftp.remove(path));
    let left = removed.map_err(fault).err();
    if left.is_none_or(|fault| fault.code == FaultCode::NotFound) {
        flow.parts().remove(path);
    }
}

// ---------------------------------------------------------------- the links

/// Copies the link at `source` itself to `target`, where only `there` may be.
pub(super) async fn put_link(
    flow: &Flow,
    server: &Session,
    source: &ServerPath,
    target: &ServerPath,
    there: &There,
) -> Result<(), WriteError> {
    let stop = flow.stop();
    let says = text(server.sftp.readlink(source).await.map_err(fault)?)?;
    if *there == There::Nothing {
        stop.check()?;
        let made = make_link(server, &says, target).await;
        return made.map_err(WriteError::after);
    }
    let (now, would_end) = join!(
        biased;
        there_at(server, target, true),
        leads_back(server, source, &says, target, there),
    );
    if now? != *there {
        return Err(Fault::new(FaultCode::RemoteChanged).into());
    }
    if *there == There::Link(says.as_bytes().into()) {
        return Ok(());
    }
    let would_end = would_end?;
    if would_end == Some(true) {
        return Err(Fault::new(FaultCode::SameFile).into());
    }
    // Of another link nothing would be gone.
    let may_be_itself = would_end.is_none() && !matches!(there, There::Link(_));
    if may_be_itself || !server.extensions.contains_key(POSIX_RENAME) {
        return Err(Fault::new(FaultCode::DestinationExists).into());
    }
    let part = target.beside(part_name()?)?;
    stop.check()?;
    flow.parts().insert(part.clone());
    let put = async {
        make_link(server, &says, &part).await?;
        let _turn = server.turns.take(target, stop).await?;
        if there_at(server, target, true).await? != *there {
            return Err(Fault::new(FaultCode::RemoteChanged).into());
        }
        let swapped = swap(server, &part, target, stop).await;
        swapped.map_err(|error| error.about(|| unheard(&part, target, false)))
    };
    let done = put.await;
    match &done {
        Ok(()) => {
            flow.parts().remove(&part);
        }
        Err(error) if matches!(error.left, Left::Unclear(_)) => {}
        Err(_) => remove_part(flow, server, &part, async { Ok(()) }).await,
    }
    done
}

/// Whether a link that says `says` would lead to `target` when it is there, or
/// does so already where it is now. Then the file that is there would be gone. Of
/// another link only its text is, so that one may end at the same place. `None`
/// when the server does not tell where a link leads.
async fn leads_back(
    server: &Session,
    source: &ServerPath,
    says: &SftpString,
    target: &ServerPath,
    there: &There,
) -> Result<Option<bool>, Fault> {
    let mut way = target.above().leads_to(says).into_bytes();
    let name = match there {
        There::Link(_) => {
            let slash = way.iter().rposition(|byte| *byte == b'/');
            Some(way.split_off(slash.map_or(0, |slash| slash + 1)))
        }
        _ => None,
    };
    let (sftp, way) = (&server.sftp, SftpString::from(way));
    let (now, then) = join!(biased; sftp.realpath(source), sftp.realpath(way));
    let (now, mut then) = (real_path(now)?, real_path(then)?);
    if let Some(name) = name {
        then = then.and_then(|folder| folder.inside(name).ok());
    }
    let is_told = !server.has_windows && now.as_ref() != Some(source);
    let is_target = |path: ServerPath| folded(&path, true) == folded(target, true);
    let is_back = [now, then].into_iter().flatten().any(is_target);
    Ok((is_back || is_told).then_some(is_back))
}

/// Makes a link that says `says`, where nothing is.
async fn make_link(server: &Session, says: &SftpString, at: &ServerPath) -> Result<(), Fault> {
    let sftp = &server.sftp;
    if let Err(error) = sftp.symlink(says, at).await {
        return Err(refusal(server, at, error).await);
    }
    let read = async |path: SftpString| sftp.readlink(path).await.map_err(fault).and_then(text);
    // Some servers take the two paths in the other order. Then it is where it
    // should lead.
    let wrong = match read(at.into()).await {
        Ok(there) if there == *says => return Ok(()),
        Ok(_) => Some(SftpString::from(at)),
        Err(fault) if is_about_all(&fault) => return Err(fault),
        Err(_) => {
            let is_there = read(says.clone()).await.is_ok_and(|it| *it == **at);
            is_there.then(|| says.clone())
        }
    };
    if let Some(wrong) = wrong {
        let _ = sftp.remove(wrong).await;
    }
    Err(Fault::new(FaultCode::UnsupportedProvider))
}

/// `None` for a link that leads nowhere.
fn real_path(told: Result<Name, Error>) -> Result<Option<ServerPath>, Fault> {
    match told.map_err(fault).and_then(ServerPath::told) {
        Err(fault) if is_about_all(&fault) => Err(fault),
        told => Ok(told.ok()),
    }
}
