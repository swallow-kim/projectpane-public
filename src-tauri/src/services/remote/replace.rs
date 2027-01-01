//! Puts files on servers. A file gets its name when it is whole, unless the
//! server leaves no other way than to write into the one that is there.
//!
//! What is there is looked at again right before it goes, as somebody else can
//! have changed it since the person was asked. An answer that nobody understands
//! never means that a name is free, or that two files are the same.
use super::{
    changes::{self, Left, WriteError, permissions},
    files::{End, Flow},
    logins::Session,
    names::{
        Found, Free, Nameless, Ours, Removal, Unheard, What, look, refusal, remove_found,
        remove_ours, rename_new,
    },
    paths::ServerPath,
    scan::{Leads, There, folded, there_at},
    sftp::{Opened, POSIX_RENAME, fault, is_about_all, is_file, text},
    source::{Content, Source, note},
    turns::{Key, Stop},
    watched::{Watched, changed, then_look},
};
use crate::{
    domain::{Fault, FaultCode},
    services::id::new_id,
};
use russh_sftp::protocol::{FileAttributes, SftpString};
use serde::Serialize;
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::join;

/// What a file on a server is changed by nearly always when it is written. The
/// server need not tell it.
#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq, Hash)]
pub struct RemoteStamp {
    pub size: Option<u64>,
    pub mtime: Option<u32>,
}

impl RemoteStamp {
    /// Whether nobody has told anything by which a file can be known again.
    fn says_nothing(&self) -> bool {
        *self == Self::default()
    }

    /// Whether this is about the file of which that is `told`, as far as anybody
    /// can say.
    fn fits(&self, told: &FileAttributes) -> bool {
        let size = self.size.zip(told.size).map(|(one, other)| one == other);
        let time = self.mtime.zip(told.mtime).map(|(one, other)| one == other);
        size.or(time) == Some(true) && time != Some(false)
    }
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
/// Of a file that nobody else may read, as it is not whole yet.
const PRIVATE: u32 = 0o600;
/// Nobody else may do so with this either. No file is made like this, so a
/// server that tells it later has really changed something.
const PRIVATE_TOO: u32 = 0o700;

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

/// What has come of a file.
pub(super) enum Put {
    /// It is there, and this is amiss with it. It looked like this when it was
    /// whole.
    Done {
        note: Option<FaultCode>,
        stamp: RemoteStamp,
    },
    /// Nothing can take the place of the one that is there, so the content has to
    /// go into that.
    Later,
}

/// Puts the content of `source` at `target` in the folder `place`, where only
/// `there` may be. A file that is replaced keeps its owner and permissions, and
/// a link to it stays a link. Nothing is written into a file that is there
/// unless this is `in_place`. Then nobody else in this app may do so on the same
/// machine.
pub(super) async fn put(
    flow: &Arc<Flow>,
    source: &Source,
    server: &Arc<Session>,
    target: &ServerPath,
    place: &Arc<Watched>,
    there: &There,
    in_place: bool,
) -> Result<Put, WriteError> {
    let open = source.open(flow, Some(server));
    let There::File(stamp, leads) = there else {
        let gets_mode = source.gives_mode(server);
        let make = Part::make(flow, server, target, place, gets_mode);
        let (content, part) = join!(biased; open, make);
        let goal = Goal::Free { gets_mode };
        return part?.fill(content, target, goal).await;
    };
    let old = Old {
        target,
        place,
        stamp: *stamp,
        leads: leads.as_deref(),
    };
    if in_place {
        return old.write_over(flow, open.await?, server).await;
    }
    if !old.can_be_swapped(server) {
        return Ok(Put::Later);
    }
    let (content, beside) = join!(biased; open, old.beside(flow, server));
    match beside? {
        Some((part, path, rights)) => part.fill(content, &path, Goal::Old(&old, rights)).await,
        None => Ok(Put::Later),
    }
}

/// A file that is to be replaced, as the person was asked about it.
struct Old<'a> {
    target: &'a ServerPath,
    /// The folder that it is in.
    place: &'a Arc<Watched>,
    stamp: RemoteStamp,
    /// When there is a link at `target`.
    leads: Option<&'a Leads>,
}

/// The same file as it is now.
struct Now {
    /// Without links, unless the server does not tell that.
    path: ServerPath,
    about: FileAttributes,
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

    /// Whether another file can take its place. That must not be open to others
    /// than this one, and Windows does not tell who may do what with a file.
    fn can_be_swapped(&self, server: &Session) -> bool {
        let can_swap = server.extensions.contains_key(POSIX_RENAME);
        can_swap && !server.has_windows && !self.is_behind_a_link()
    }

    /// Makes a file that can take its place at this path when it is whole. There
    /// is none when it could not get the same rights.
    async fn beside(
        &self,
        flow: &Arc<Flow>,
        server: &Arc<Session>,
    ) -> Result<Option<(Part, ServerPath, Rights)>, Fault> {
        let there = self.find(server).await?;
        let Some(rights) = Rights::of(&there.about) else {
            return Ok(None);
        };
        // No link is on the way to the file itself either.
        let place = match self.leads {
            Some(Leads::To(real)) => &Arc::new(Watched::planned(real.above(), None, None)),
            _ => self.place,
        };
        let part = match Part::make(flow, server, &there.path, place, true).await {
            Ok(part) => part,
            // The folder takes no new files.
            Err(fault) if fault.code == FaultCode::AccessDenied => return Ok(None),
            Err(fault) => return Err(fault),
        };
        let can_take_after = part.can_take_after(&rights).await;
        if can_take_after != Ok(true) {
            part.remove().await;
        }
        Ok(can_take_after?.then_some((part, there.path, rights)))
    }

    /// Fails when it is another file than the one that the person was asked
    /// about, also when that is because a link leads somewhere else.
    async fn find(&self, server: &Arc<Session>) -> Result<Now, Fault> {
        let (is_there, now) = join!(biased; self.place.look(server), self.itself(server));
        is_there.and(now)
    }

    /// The same, and fails also when it has come to belong to somebody else, or
    /// when others may do something else with it than before. They could not see
    /// it any more, but the new one.
    async fn find_with(&self, rights: &Rights, server: &Arc<Session>) -> Result<(), Fault> {
        let now = self.find(server).await?;
        let is_same = Rights::of(&now.about).as_ref() == Some(rights);
        is_same.then_some(()).ok_or_else(changed)
    }

    async fn itself(&self, server: &Session) -> Result<Now, Fault> {
        if self.stamp.says_nothing() {
            // Nobody could tell.
            return Err(Fault::new(FaultCode::UnsupportedProvider));
        }
        let sftp = &server.sftp;
        let (path, leads, about) = match self.leads {
            None | Some(Leads::Somewhere(_)) => {
                let about = sftp.lstat(self.target).await;
                (self.target, Ok(self.leads.cloned()), about)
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
            Err(_) => return Err(changed()),
            Ok(leads) => leads,
        };
        let about = about.map_err(fault).map_err(gone)?.attrs;
        let is_same = is_file(&about) && RemoteStamp::from(&about) == self.stamp;
        if !is_same || leads.as_ref() != self.leads {
            return Err(changed());
        }
        let path = path.clone();
        Ok(Now { path, about })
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
    ) -> Result<Put, WriteError> {
        let stop = flow.stop();
        let path = match self.leads {
            Some(Leads::To(real)) => real,
            _ => self.target,
        };
        let Some(new_size) = content.size() else {
            // It can be the same file, and nobody knows whether it ends.
            return Err(Fault::new(FaultCode::SizeUnknown).into());
        };
        // There can be very many of these that look the same, and nothing is
        // written into any of them.
        let stays_empty = new_size == 0 && self.stamp.size == Some(0);
        let file = match stays_empty {
            true => Key::path(path),
            false => Key::file(server, self.stamp),
        };
        // Until all of it is written.
        let _turn = server.turns.take([Key::path(path), file], stop).await?;
        // What fails already now has changed nothing.
        content.take_in(flow, server.piece()).await?;
        // After the content, as it can be this file and grow all the time.
        let look = || self.find(server);
        let ((), now) = then_look(content.stays(), look).await?;
        let Some(size) = now.about.size else {
            return Err(Fault::new(FaultCode::UnsupportedProvider).into());
        };
        let modified = content.modified().and_then(seconds);
        let times = now.about.mtime.zip(modified);
        let as_it_was = |is_kept| Put::Done {
            note: note(false, is_kept),
            stamp: self.stamp,
        };
        let looks_same = size == new_size && times.is_none_or(|(there, new)| there == new);
        let mut is_seen = true;
        if looks_same || stays_empty {
            let there = Opened::file(server.clone(), path).await.map_err(gone)?;
            let there = End::Server(Arc::new(there));
            let is_same = flow.is_same(&content, &there).await?;
            // That can have taken long.
            then_look(content.stays(), look).await?;
            if is_same && looks_same {
                return Ok(as_it_was(times.is_some()));
            }
            if stays_empty && !is_same {
                // There is more in it than anybody was told.
                return Err(changed().into());
            }
        }
        let mut full = None;
        // Whoever mends it after a break has to know what in it is ours. So
        // nothing of the old content stays, unless that can be the new one.
        if size == new_size && content.can_be_there {
            match self.open_itself(server, path, stop).await {
                Ok(file) => full = Some(file),
                Err(fault) if is_about_all(&fault) || fault.code == FaultCode::Cancelled => {
                    return Err(fault.into());
                }
                Err(_) if stays_empty => {
                    self.find(server).await?;
                    return Ok(as_it_was(false));
                }
                // Some servers only write a file anew.
                Err(_) => is_seen = false,
            }
        }
        let is_full = full.is_some();
        let file = match full {
            Some(file) => file,
            None => {
                if !is_seen {
                    then_look(content.stays(), look).await?;
                }
                self.place.look(server).await?;
                let empty = changes::write_anew(server, path, stop).await;
                empty.map_err(|WriteError { fault, left }| WriteError {
                    fault: gone(fault),
                    left,
                })?
            }
        };
        let file = Arc::new(file);
        let write = async {
            let to = End::Server(file.clone());
            let written = flow.copy_all(&mut content, &to, is_full).await?;
            // It is whole by now also when it does not get its time after a cancel.
            let besides = besides(content.modified(), None);
            let is_link = self.is_behind_a_link();
            let finish = finish(&file, path, is_link, written, besides, stop);
            let (is_kept, seen) = finish.await?;
            content.stays().await?;
            let (note, stamp) = (note(false, is_kept), (&seen).into());
            Ok(Put::Done { note, stamp })
        };
        let written = write.await;
        if written.is_err() {
            // The next one that writes into it comes after all of this.
            let _ = file.close().await;
        }
        written.map_err(|fault| WriteError {
            fault,
            left: match is_full && !file.is_changed() {
                true => Left::Same,
                false => Left::Partly,
            },
        })
    }

    /// Opens it to write into what it has, which not every server can do. From
    /// then on all goes into this very file, whatever comes to its path. So it is
    /// looked at once more, as a link can have come there before that.
    async fn open_itself(
        &self,
        server: &Arc<Session>,
        path: &ServerPath,
        stop: &Stop,
    ) -> Result<Opened, Fault> {
        self.place.look(server).await?;
        let file = changes::write_into(server, path, stop).await?;
        let (now, told) = join!(biased; self.find(server), file.stat());
        now?;
        if !self.stamp.fits(&told?) {
            return Err(Fault::new(FaultCode::UnsupportedProvider));
        }
        // On Windows even to write nothing can give it a new time.
        changes::write(&file, 0, Vec::new(), stop).await?;
        Ok(file)
    }
}

/// Who may do what with a file. There are none of these when the server does not
/// tell all of it.
#[derive(PartialEq, Eq)]
struct Rights {
    owner: (u32, u32),
    mode: u32,
}

/// Another account and group for a file.
fn owner((uid, gid): (u32, u32)) -> FileAttributes {
    FileAttributes {
        uid: Some(uid),
        gid: Some(gid),
        ..FileAttributes::empty()
    }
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
/// `besides`, and how it looks now.
async fn finish(
    file: &Opened,
    path: &ServerPath,
    is_link: bool,
    written: u64,
    besides: FileAttributes,
    stop: &Stop,
) -> Result<(bool, FileAttributes), Fault> {
    let sftp = &file.session.sftp;
    let look = async {
        match is_link {
            true => sftp.stat(path).await,
            false => sftp.lstat(path).await,
        }
    };
    let (modified, mode) = (besides.mtime, besides.permissions);
    let (given, itself, closed, there) =
        join!(biased; changes::set(file, besides, stop), file.stat(), file.close(), look);
    closed?;
    let there = there.map_err(fault).map_err(gone)?.attrs;
    let owner = |file: &FileAttributes| file.uid.zip(file.gid);
    let is_other = |itself: &FileAttributes| {
        let owners = owner(itself).zip(owner(&there));
        owners.is_some_and(|(itself, there)| itself != there)
    };
    // Somebody has put something else in its place.
    if !is_file(&there) || itself.is_ok_and(|itself| is_other(&itself)) {
        return Err(changed());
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
    Ok((has_time && has_mode, there))
}

/// What may be where a new file goes.
enum Goal<'a> {
    /// Nothing. It can get the permissions of the file that it is a copy of.
    Free { gets_mode: bool },
    /// This file. The new one gets its rights.
    Old(&'a Old<'a>, Rights),
}

/// A file on the server that has another name until it is whole.
struct Part {
    flow: Arc<Flow>,
    file: Arc<Opened>,
    path: ServerPath,
    /// The folder that it is in.
    place: Arc<Watched>,
}

impl Part {
    /// Makes it in the folder `place`, beside the file whose name it gets.
    /// Nobody else may read it when it `is_private`. Nothing goes into it before
    /// the folder is known to be the right one.
    async fn make(
        flow: &Arc<Flow>,
        server: &Arc<Session>,
        beside: &ServerPath,
        place: &Arc<Watched>,
        is_private: bool,
    ) -> Result<Self, Fault> {
        let path = beside.beside(part_name()?)?;
        // Nobody could take it away again when the connection ends.
        place.look(server).await?;
        // Whoever cleans up has to know it also when no answer comes.
        let (owner, size) = (None, 0);
        let itself = Nameless {
            ours: Ours::Begun { owner, size },
            place: place.clone(),
        };
        flow.parts().insert(path.clone(), itself);
        let mode = is_private.then_some(PRIVATE);
        let part = match changes::make_file(server, &path, mode, flow.stop()).await {
            Ok(file) => Self {
                flow: flow.clone(),
                file: Arc::new(file),
                path,
                place: place.clone(),
            },
            Err(error) => {
                if !error.is_unclear() {
                    flow.parts().remove(&path);
                }
                return Err(error.fault);
            }
        };
        // That can have taken long.
        if let Err(fault) = place.look(server).await {
            part.remove().await;
            return Err(fault);
        }
        Ok(part)
    }

    /// Finds out whether it can get the owner and the permissions of the file that
    /// it will replace. It only gets them when it is whole, except for the group,
    /// which may not do anything with it until then.
    async fn can_take_after(&self, old: &Rights) -> Result<bool, Fault> {
        let set = |attributes| changes::set(&self.file, attributes, self.flow.stop());
        let private = || permissions(Some(PRIVATE_TOO));
        let (_, told) = join!(biased; set(private()), self.file.stat());
        let own = match told {
            Err(fault) if !is_about_all(&fault) => return Ok(false),
            told => told?,
        };
        let give = async |to| {
            let (_, _, told) = join!(biased; set(owner(to)), set(private()), self.file.stat());
            told
        };
        // Only root can give it to another account, and everybody to the groups
        // that they are in.
        let told = match own.uid.zip(own.gid) {
            Some(own) if own != old.owner => give(old.owner).await?,
            _ => own.clone(),
        };
        // Where nobody can change them, all files can have the same ones.
        let can_be = Rights::of(&told).is_some_and(|now| {
            now.owner == old.owner && [PRIVATE_TOO, old.mode].contains(&now.mode)
        });
        if let (true, Some(uid), Some(gid)) = (can_be && told.uid != own.uid, own.uid, own.gid) {
            // That account could read it now, before all of it is there.
            let back = give((uid, gid)).await?;
            return Ok(back.uid == own.uid);
        }
        Ok(can_be)
    }

    /// Fills it with `content` and gives it the name `path`, where only the goal
    /// may be.
    async fn fill(
        self,
        content: Result<Content, Fault>,
        path: &ServerPath,
        goal: Goal<'_>,
    ) -> Result<Put, WriteError> {
        let done = self.try_fill(content, path, &goal).await;
        let is_left = match &done {
            Ok(Put::Done { .. }) => false,
            Ok(Put::Later) => true,
            // If nobody knows, whoever cleans up finds out whether it is there.
            Err(error) => !error.is_unclear(),
        };
        if is_left {
            self.remove().await;
        }
        done
    }

    async fn try_fill(
        &self,
        content: Result<Content, Fault>,
        path: &ServerPath,
        goal: &Goal<'_>,
    ) -> Result<Put, WriteError> {
        let content = content?;
        self.is_ours_with(self.file.owner(), content.size().unwrap_or(u64::MAX));
        match goal {
            Goal::Free { gets_mode } => self.put_new(content, path, *gets_mode).await,
            Goal::Old(old, rights) => self.put_over(content, path, old, rights).await,
        }
    }

    /// Where nothing is.
    async fn put_new(
        &self,
        mut content: Content,
        path: &ServerPath,
        gets_mode: bool,
    ) -> Result<Put, WriteError> {
        let (server, stop) = (&self.file.session, self.flow.stop());
        let mode = content.mode().filter(|_| gets_mode);
        let mode = mode.map(|mode| mode & MODE);
        let to = End::Server(self.file.clone());
        let close_off = async {
            // Not every server has made it with the permissions that it should
            // have.
            if gets_mode {
                let _ = changes::set(&self.file, permissions(Some(PRIVATE)), stop).await;
            }
        };
        let copy = self.flow.copy_all(&mut content, &to, false);
        let ((), written) = join!(biased; close_off, copy);
        let besides = besides(content.modified(), mode);
        let finish = finish(&self.file, &self.path, false, written?, besides, stop);
        let finish = async {
            let (kept, has_grown) = join!(biased; finish, content.has_grown());
            let (is_kept, seen) = kept?;
            Ok::<_, Fault>((is_kept, seen, has_grown?))
        };
        let free = Free::after(finish, server, &self.place, path, stop).await?;
        let ((is_kept, seen, has_grown), free) = free;
        let note = note(has_grown, is_kept && gets_mode == mode.is_some());
        let stamp = (&seen).into();
        let named = rename_new(server, &self.path, &free, What::Part, stop).await;
        let is_alone =
            named.map_err(|error| error.about(|| self.unheard(path, true, seen, note)))?;
        if is_alone {
            self.flow.parts().remove(&self.path);
        }
        Ok(Put::Done { note, stamp })
    }

    /// In the place of `old`, which has these rights.
    async fn put_over(
        &self,
        mut content: Content,
        path: &ServerPath,
        old: &Old<'_>,
        rights: &Rights,
    ) -> Result<Put, WriteError> {
        let (server, stop) = (&self.file.session, self.flow.stop());
        let to = End::Server(self.file.clone());
        let copied = async {
            let written = self.flow.copy_all(&mut content, &to, false).await?;
            content.stays().await?;
            let turn = server.turns.take([Key::path(path)], stop).await?;
            Ok((written, turn))
        };
        // Nobody else may see anything of it before it is certain that it goes
        // there, and that they may still see the old one.
        let look = || old.find_with(rights, server);
        let ((written, _turn), ()) = then_look(copied, look).await?;
        if self.file.owner() != Some(rights.owner) {
            // Nobody can tell whose it is until the server has answered.
            self.is_ours_with(None, written);
            match changes::set(&self.file, owner(rights.owner), stop).await {
                Err(fault) if is_about_all(&fault) || fault.code == FaultCode::Cancelled => {
                    return Err(fault.into());
                }
                Err(_) => return Ok(Put::Later),
                Ok(()) => {}
            }
        }
        let besides = besides(content.modified(), Some(rights.mode));
        let finish = finish(&self.file, &self.path, false, written, besides, stop);
        let ((is_kept, seen), ()) = then_look(finish, look).await?;
        if Rights::of(&seen).as_ref() != Some(rights) {
            return Ok(Put::Later);
        }
        let (note, stamp) = (note(false, is_kept), (&seen).into());
        old.place.look(server).await?;
        let swapped = changes::swap(server, &self.path, path, stop).await;
        swapped.map_err(|error| error.about(|| self.unheard(path, false, seen, note)))?;
        self.flow.parts().remove(&self.path);
        Ok(Put::Done { note, stamp })
    }

    /// It belongs to this one, if that is known, and never has more than so much
    /// in it.
    fn is_ours_with(&self, owner: Option<(u32, u32)>, size: u64) {
        let itself = self.itself(Ours::Begun { owner, size });
        self.flow.parts().insert(self.path.clone(), itself);
    }

    fn itself(&self, ours: Ours) -> Nameless {
        let place = self.place.clone();
        Nameless { ours, place }
    }

    fn unheard(
        &self,
        name: &ServerPath,
        is_new: bool,
        seen: FileAttributes,
        note: Option<FaultCode>,
    ) -> Unheard {
        Unheard {
            part: self.path.clone(),
            name: name.clone(),
            is_new,
            itself: self.itself(Ours::Whole(Box::new(seen))),
            note,
        }
    }

    /// Closes and removes it, unless something else has come into its place. As
    /// long as anything can be there it stays in the list of the flow.
    async fn remove(&self) {
        let server = &self.file.session;
        let close = async {
            if self.file.is_open() {
                let _ = join!(biased; self.file.stat(), self.file.close());
            }
        };
        let ((), there) = join!(biased; close, look(server, &self.path));
        let Some(mut itself) = self.flow.parts().get(&self.path).cloned() else {
            return;
        };
        if let Ours::Begun { owner, .. } = &mut itself.ours {
            *owner = self.file.owner();
        }
        self.flow.parts().insert(self.path.clone(), itself.clone());
        let Ok(there) = there else {
            return;
        };
        let found = itself.ours.found(there.as_ref());
        let removed = remove_found(server, &self.path, found, &self.place).await;
        if removed.is_ok_and(|removal| removal != Removal::Other) {
            self.flow.parts().remove(&self.path);
        }
    }
}

/// What a file is called until it is whole. No other has this name.
pub(super) fn part_name() -> Result<String, Fault> {
    let id = new_id()?.replace('-', "");
    Ok(format!(".projectpane-{}.part", &id[..16]))
}

pub(super) fn is_part_name(name: &str) -> bool {
    let id = name.strip_prefix(".projectpane-");
    let id = id.and_then(|name| name.strip_suffix(".part"));
    let is_digit = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    id.is_some_and(|id| id.len() == 16 && id.bytes().all(is_digit))
}

// ---------------------------------------------------------------- the links

/// Copies the link at `source` itself to `target` in the folder `place`, where
/// only `there` may be.
pub(super) async fn put_link(
    flow: &Flow,
    server: &Arc<Session>,
    (source, from): (&ServerPath, &Watched),
    target: &ServerPath,
    place: &Arc<Watched>,
    there: &There,
) -> Result<(), WriteError> {
    let stop = flow.stop();
    let (says, is_from_there, is_there) = join!(
        biased;
        server.sftp.readlink(source),
        from.look(server),
        place.look(server),
    );
    is_from_there.and(is_there)?;
    let says = text(says.map_err(fault)?)?;
    match there {
        There::Nothing => return make_link(flow, server, &says, target, place).await,
        // By now it can be another one, and nobody could tell.
        There::File(stamp, _) if stamp.says_nothing() => {
            return Err(Fault::new(FaultCode::UnsupportedProvider).into());
        }
        // It is there already, unless somebody has changed it.
        There::Link(says_there) if **says_there == *says.as_bytes() => {
            let is_same = there_at(server, target, true).await? == *there;
            return is_same.then_some(()).ok_or_else(|| changed().into());
        }
        _ => {}
    }
    let may_go = async || {
        let (is_there, now, would_end) = join!(
            biased;
            place.look(server),
            there_at(server, target, true),
            leads_back(server, source, &says, target, there),
        );
        is_there?;
        if now? != *there {
            return Err(changed());
        }
        match would_end? {
            Some(true) => Err(Fault::new(FaultCode::SameFile)),
            // Of another link nothing would be gone.
            None if !matches!(there, There::Link(_)) => {
                Err(Fault::new(FaultCode::DestinationExists))
            }
            _ => Ok(()),
        }
    };
    may_go().await?;
    if !server.extensions.contains_key(POSIX_RENAME) {
        return Err(Fault::new(FaultCode::DestinationExists).into());
    }
    let part = target.beside(part_name()?)?;
    let itself = Nameless {
        ours: Ours::Link(says.clone()),
        place: place.clone(),
    };
    flow.parts().insert(part.clone(), itself.clone());
    let made = make_link(flow, server, &says, &part, place).await;
    if made.as_ref().is_err_and(|error| !error.is_unclear()) {
        // There is none.
        flow.parts().remove(&part);
        return made;
    }
    let put = async {
        made.map_err(|error| error.fault)?;
        let _turn = server.turns.take([Key::path(target)], stop).await?;
        // It can have taken long until now, and a folder on the way can lead
        // somewhere else.
        may_go().await?;
        place.look(server).await?;
        let swapped = changes::swap(server, &part, target, stop).await;
        swapped.map_err(|error| {
            error.about(|| Unheard {
                part: part.clone(),
                name: target.clone(),
                is_new: false,
                itself: itself.clone(),
                note: None,
            })
        })
    };
    let done = put.await;
    let is_gone = match &done {
        Ok(()) => true,
        Err(error) if error.is_unclear() => false,
        Err(_) => {
            let removed = remove_ours(server, &part, &itself).await;
            removed.is_ok_and(|removal| removal != Removal::Other)
        }
    };
    if is_gone {
        flow.parts().remove(&part);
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
    // What is there goes, so only the folder can be asked for.
    let name = match there {
        There::Link(_) => {
            let slash = way.iter().rposition(|byte| *byte == b'/');
            Some(way.split_off(slash.map_or(0, |slash| slash + 1)))
        }
        _ => None,
    };
    let (sftp, way) = (&server.sftp, SftpString::from(way));
    let (now, then) = join!(biased; sftp.realpath(source), sftp.realpath(way));
    let then = then.map_err(fault).and_then(ServerPath::told);
    let then = then.and_then(|then| match name {
        Some(name) => then.inside(name),
        None => Ok(then),
    });
    let mut is_told = !server.has_windows;
    for way in [now.map_err(fault).and_then(ServerPath::told), then] {
        match way {
            Ok(way) if folded(&way, true) == folded(target, true) => return Ok(Some(true)),
            // It only looks at the text of a path.
            Ok(way) if way == *source => is_told = false,
            Ok(_) => {}
            Err(fault) if is_about_all(&fault) => return Err(fault),
            // It leads nowhere.
            Err(fault) if fault.code == FaultCode::NotFound => {}
            Err(_) => is_told = false,
        }
    }
    Ok(is_told.then_some(false))
}

/// Makes a link that says `says` in the folder `place`, where nothing is.
async fn make_link(
    flow: &Flow,
    server: &Arc<Session>,
    says: &SftpString,
    at: &ServerPath,
    place: &Arc<Watched>,
) -> Result<(), WriteError> {
    let says_first = server
        .says_first
        .get_or_try_init(|| says_first(flow, server, at, place));
    if !*says_first.await? {
        return Err(Fault::new(FaultCode::UnsupportedProvider).into());
    }
    place.look(server).await?;
    if let Err(error) = changes::make_link(server, says, at, flow.stop()).await {
        return Err(refusal(server, at, error).await);
    }
    match Ours::Link(says.clone()).at(server, at).await {
        Ok(Found::Ours) => Ok(()),
        // Somebody else can have put something there.
        Ok(_) => Err(WriteError::unclear(changed())),
        Err(fault) => Err(WriteError::unclear(fault)),
    }
}

/// Finds out in which order the server takes what a link says and the path of
/// it. In the wrong order it would be where it should lead. So this is done
/// with two names that nobody else has.
async fn says_first(
    flow: &Flow,
    server: &Arc<Session>,
    beside: &ServerPath,
    place: &Arc<Watched>,
) -> Result<bool, Fault> {
    let one = beside.beside(part_name()?)?;
    let other = beside.beside(part_name()?)?;
    let says = |path: &ServerPath| Nameless {
        ours: Ours::Link(path.into()),
        place: place.clone(),
    };
    let both = [(&other, &one), (&one, &other)];
    // Nobody could take them away again when the connection ends.
    place.look(server).await?;
    for (path, there) in both {
        flow.parts().insert(path.clone(), says(there));
    }
    let made = changes::make_link(server, &SftpString::from(&one), &other, flow.stop()).await;
    if let Err(error) = made {
        if !error.is_unclear() {
            flow.parts()
                .retain(|path, _| *path != one && *path != other);
        }
        return Err(error.fault);
    }
    for (path, there) in both {
        if says(there).ours.at(server, path).await? == Found::Ours {
            flow.parts().remove(there);
            let removed = remove_found(server, path, Found::Ours, place).await;
            if removed.is_ok() {
                flow.parts().remove(path);
            }
            return Ok(*path == other);
        }
    }
    Err(Fault::new(FaultCode::UnsupportedProvider))
}
