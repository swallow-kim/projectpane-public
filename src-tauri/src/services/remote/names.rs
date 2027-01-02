//! Gives files, folders and links on servers their names. A new name never takes
//! the place of what has it already, and that nobody can tell what has a name
//! does not make it free.
use super::{
    changes::{self, WriteError},
    files::Flow,
    logins::Session,
    paths::ServerPath,
    scan::folded,
    sftp::{
        FSYNC, HARDLINK, Opened, POSIX_RENAME, STATVFS, about_name, all_names, fault, is_about_all,
        is_file, room, text,
    },
    turns::{Key, Stop, Turn},
    watched::{Watched, then_look},
};
use crate::domain::{Fault, FaultCode};
use russh_sftp::protocol::{FileAttributes, SftpString};
use std::{collections::HashSet, sync::Arc};
use tokio::join;

// ------------------------------------------------------------ what is there

/// What is at `path`, or `None` when the server clearly says that nothing is.
pub(super) async fn look(
    server: &Session,
    path: &ServerPath,
) -> Result<Option<FileAttributes>, Fault> {
    match server.sftp.lstat(path).await.map_err(about_name) {
        Ok(there) => Ok(Some(there.attrs)),
        Err(fault) if fault.code == FaultCode::NotFound => Ok(None),
        Err(fault) => Err(fault),
    }
}

/// Whether these are about one file or link, or `None` when nobody can tell. They
/// are when all is the same that both of them tell, and the size and the time are
/// among it.
fn is_one(one: &FileAttributes, other: &FileAttributes) -> Option<bool> {
    let told = |file: &FileAttributes| {
        let more = [file.mtime, file.permissions, file.uid, file.gid];
        let more = more.into_iter().map(|told| told.map(u64::from));
        [file.size].into_iter().chain(more)
    };
    let both: Vec<_> = told(one).zip(told(other)).map(|(a, b)| a.zip(b)).collect();
    if both.iter().flatten().any(|(one, other)| one != other) {
        return Some(false);
    }
    both[..2].iter().all(Option::is_some).then_some(true)
}

/// By what something is known again that the app has put on a server. By now its
/// path can lead to something else.
#[derive(Clone)]
pub(super) enum Ours {
    /// A file that is not whole yet.
    Begun {
        /// When the server has told it.
        owner: Option<(u32, u32)>,
        /// It has no more than this.
        size: u64,
    },
    /// A file as it was when all was in it.
    Whole(Box<FileAttributes>),
    /// A link that says this.
    Link(SftpString),
}

/// Something of ours that has no name yet, as far as anybody knows.
#[derive(Clone)]
pub(super) struct Nameless {
    pub(super) ours: Ours,
    /// The folder that it was put in.
    pub(super) place: Arc<Watched>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Found {
    Nothing,
    Ours,
    /// Nothing says that it is something else, but nobody can be sure.
    Unsure,
    Other,
}

impl Ours {
    /// Compares it with what is told about a path.
    pub(super) fn found(&self, there: Option<&FileAttributes>) -> Found {
        let Some(there) = there else {
            return Found::Nothing;
        };
        let is_ours = match self {
            Self::Begun { owner, size } => {
                let owner_there = there.uid.zip(there.gid);
                let is_other = owner
                    .zip(owner_there)
                    .is_some_and(|(own, there)| own != there)
                    || there.size.is_some_and(|there| there > *size)
                    || !is_file(there);
                is_other.then_some(false)
            }
            Self::Whole(whole) => is_one(whole, there),
            Self::Link(_) => is_file(there).then_some(false),
        };
        match is_ours {
            Some(true) => Found::Ours,
            Some(false) => Found::Other,
            None => Found::Unsure,
        }
    }

    /// Finds out whether it is there.
    pub(super) async fn at(&self, server: &Session, path: &ServerPath) -> Result<Found, Fault> {
        if let Self::Link(says) = self {
            match server
                .sftp
                .readlink(path)
                .await
                .map_err(fault)
                .and_then(text)
            {
                Ok(there) if there == *says => return Ok(Found::Ours),
                Ok(_) => return Ok(Found::Other),
                Err(fault) if is_about_all(&fault) => return Err(fault),
                Err(_) => {}
            }
        }
        Ok(self.found(look(server, path).await?.as_ref()))
    }
}

/// What has become of something of ours that should go.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Removal {
    /// It was not there any more.
    Gone,
    Done,
    /// Something else is there now, and stays.
    Other,
}

/// Removes something of ours that has no name yet.
pub(super) async fn remove_ours(
    server: &Arc<Session>,
    path: &ServerPath,
    Nameless { ours, place }: &Nameless,
) -> Result<Removal, Fault> {
    let found = ours.at(server, path).await?;
    remove_found(server, path, found, place).await
}

/// The same right after a look at the path.
pub(super) async fn remove_found(
    server: &Arc<Session>,
    path: &ServerPath,
    found: Found,
    place: &Watched,
) -> Result<Removal, Fault> {
    let removal = take_away(server, path, found).await?;
    if removal == Removal::Gone {
        place.look_anew(server).await?;
    }
    Ok(removal)
}

/// The same when nobody has looked yet whether the folder is another one by now.
/// It can still be in the one that was there before then, and is not gone.
async fn take_away(server: &Session, path: &ServerPath, found: Found) -> Result<Removal, Fault> {
    match found {
        Found::Nothing => Ok(Removal::Gone),
        Found::Other => Ok(Removal::Other),
        Found::Ours | Found::Unsure => match changes::remove(server, path, &Stop::never()).await {
            Ok(()) => Ok(Removal::Done),
            Err(error) if error.fault.code == FaultCode::NotFound => Ok(Removal::Gone),
            Err(error) => Err(error.fault),
        },
    }
}

/// A file or link of ours that was about to get its name when an answer was
/// missing.
pub(super) struct Unheard {
    /// What it was called until then.
    pub(super) part: ServerPath,
    pub(super) name: ServerPath,
    /// Nothing had the name before.
    pub(super) is_new: bool,
    pub(super) itself: Nameless,
    /// What is amiss with it.
    pub(super) note: Option<FaultCode>,
}

impl Unheard {
    /// Whether it has its name, or `None` when nobody can tell. If it has not, it
    /// is removed first: the old connection could still give it the name then.
    pub(super) async fn settle(
        &self,
        server: &Arc<Session>,
        flow: &Flow,
    ) -> Result<Option<bool>, Fault> {
        let Nameless { ours, place } = &self.itself;
        place.look(server).await?;
        let found = ours.at(server, &self.part).await?;
        let removal = take_away(server, &self.part, found).await?;
        let was_there = removal == Removal::Done;
        if was_there {
            flow.parts().remove(&self.part);
        }
        if was_there && !self.is_new {
            // One takes the place of another in one go.
            return Ok(Some(false));
        }
        // Many servers give a file its new name before they take away the old
        // one, so it can have had both.
        let named = ours.at(server, &self.name).await?;
        // Otherwise both names can have been about another folder, and what is
        // in that can look just like it.
        place.look_anew(server).await?;
        if removal != Removal::Other {
            flow.parts().remove(&self.part);
        }
        Ok(match named {
            Found::Ours => Some(true),
            Found::Nothing => Some(false),
            Found::Other if was_there => Some(false),
            Found::Other | Found::Unsure => None,
        })
    }
}

// ---------------------------------------------------------------- new names

/// Why nothing new could get the name `path`. A server does not say that the
/// name is taken.
pub(super) async fn refusal(server: &Session, path: &ServerPath, error: WriteError) -> WriteError {
    if may_be_taken(&error) && matches!(look(server, path).await, Ok(Some(_))) {
        return Fault::new(FaultCode::DestinationExists).into();
    }
    error
}

/// Whether the server has refused a new name without a clear reason.
fn may_be_taken(error: &WriteError) -> bool {
    let is_clear = [FaultCode::NameNotAllowed, FaultCode::Cancelled];
    !error.is_unclear() && !is_clear.contains(&error.fault.code)
}

/// A path where nothing was a moment ago. Nobody else in this app puts something
/// there as long as this lives.
pub(super) struct Free {
    path: ServerPath,
    /// The folders that have to be the same when something gets this path.
    places: Places,
    _turn: Turn,
}

impl Free {
    /// Looks at `path` in the folder `place` after `others` are done.
    pub(super) async fn after<T>(
        others: impl Future<Output = Result<T, Fault>>,
        server: &Arc<Session>,
        place: &Arc<Watched>,
        path: &ServerPath,
        stop: &Stop,
    ) -> Result<(T, Self), Fault> {
        let places = Places::one(place);
        let _turn = server.turns.take([Key::path(path)], stop).await?;
        let (others, there) = then_look(others, || async {
            let (are_there, there) = join!(biased; places.look(server), look(server, path));
            are_there.and(there)
        })
        .await?;
        if there.is_some() {
            return Err(Fault::new(FaultCode::DestinationExists));
        }
        let path = path.clone();
        let free = Self {
            path,
            places,
            _turn,
        };
        Ok((others, free))
    }
}

/// The folders that something goes from and to, as far as anybody can know them
/// again.
#[derive(Clone)]
pub(super) struct Places {
    from: Option<Arc<Watched>>,
    to: Option<Arc<Watched>>,
}

impl Places {
    pub(super) fn both(from: Arc<Watched>, to: Arc<Watched>) -> Self {
        let (from, to) = (Some(from), Some(to));
        Self { from, to }
    }

    pub(super) fn one(place: &Arc<Watched>) -> Self {
        let (from, to) = (None, Some(place.clone()));
        Self { from, to }
    }

    /// Fails when one of them is another folder by now.
    async fn look(&self, server: &Arc<Session>) -> Result<(), Fault> {
        self.each(server, false).await
    }

    /// The same after somebody has told what is in them.
    async fn look_anew(&self, server: &Arc<Session>) -> Result<(), Fault> {
        self.each(server, true).await
    }

    async fn each(&self, server: &Arc<Session>, is_anew: bool) -> Result<(), Fault> {
        let look = async |place: &Option<Arc<Watched>>| match place {
            Some(place) if is_anew => place.look_anew(server).await,
            Some(place) => place.look(server).await,
            None => Ok(()),
        };
        let (from, to) = join!(biased; look(&self.from), look(&self.to));
        from.and(to)
    }
}

/// Whether the usual way to rename a file may replace another one, and there is
/// one that does not.
fn renames_by_link(server: &Session) -> bool {
    let has = |extension| server.extensions.contains_key(extension);
    has(HARDLINK) && !has(FSYNC)
}

/// What should get another name.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum What {
    /// A file of ours. Nobody else has such a name.
    Part,
    /// A file that can be told from others.
    File,
    Other,
}

/// Gives something another name that is free. It is never done in a way that
/// would replace what has the name by then, if there is another. Tells whether
/// it has lost the old name. A part can keep it.
pub(super) async fn rename_new(
    server: &Arc<Session>,
    from: &ServerPath,
    to: &Free,
    what: What,
    stop: &Stop,
) -> Result<bool, WriteError> {
    let (to, places) = (&to.path, &to.places);
    places.look(server).await?;
    if what != What::Other && renames_by_link(server) {
        match changes::add_name(server, from, to, stop).await {
            Ok(()) => return forget_name(server, (from, to), places, what).await,
            // Not every disk has files with two names. The other way could
            // replace what has the name, so that must certainly be nothing.
            Err(error) if may_be_taken(&error) => {
                if look(server, to).await?.is_some() {
                    return Err(Fault::new(FaultCode::DestinationExists).into());
                }
                places.look(server).await?;
            }
            Err(error) => return Err(error),
        }
    }
    let Err(error) = changes::rename(server, from, to, stop).await else {
        return Ok(true);
    };
    let error = refusal(server, to, error).await;
    let is_refused = !error.is_unclear() && error.fault.code == FaultCode::IoError;
    match is_refused && are_on_other_disks(server, from, to).await {
        true => Err(Fault::new(FaultCode::OtherDisk).into()),
        false => Err(error),
    }
}

/// Whether the folders of two paths are on different disks, if the server tells
/// it. It does not say that this is why it has refused to move something.
async fn are_on_other_disks(server: &Session, one: &ServerPath, other: &ServerPath) -> bool {
    let (one, other) = (one.above(), other.above());
    if one == other || !server.extensions.contains_key(STATVFS) {
        return false;
    }
    let disks = join!(server.sftp.statvfs(&one), server.sftp.statvfs(&other));
    matches!(disks, (Ok(one), Ok(other)) if one.fs_id != other.fs_id)
}

/// Takes away the old name of a file that has a new one by now. It belongs to
/// giving it that, so it is done also after a cancel.
async fn forget_name(
    server: &Arc<Session>,
    (old, new): (&ServerPath, &ServerPath),
    places: &Places,
    what: What,
) -> Result<bool, WriteError> {
    let never = Stop::never();
    // One of the folders can be another one by now, with two such names in it.
    let has_both = async || {
        let both = has_both(server, old, new);
        let (has_both, ()) = then_look(both, || places.look(server)).await?;
        match has_both {
            // It can still be in the folder that was there before.
            None => places.look_anew(server).await?,
            // The last look can have been told what was seen a moment before it.
            Some(_) => places.look(server).await?,
        }
        Ok::<_, Fault>(has_both)
    };
    if what != What::Part {
        // Somebody else can have put another file there.
        match has_both().await {
            Ok(Some(true)) => {}
            Ok(None) => return Ok(true),
            Ok(Some(false)) => {
                let changed = Fault::new(FaultCode::RemoteChanged);
                return Err(WriteError::unclear(changed));
            }
            Err(fault) => return Err(WriteError::unclear(fault)),
        }
    }
    let refused = match changes::remove(server, old, &never).await {
        Ok(()) => return Ok(true),
        Err(error) if error.is_unclear() => return Err(error),
        Err(error) => error,
    };
    if what == What::Part {
        // It is where it should be, and whoever cleans up tries it again. Also
        // when it was not found, as it was there.
        return Ok(false);
    }
    if refused.fault.code == FaultCode::NotFound {
        let is_there = places.look_anew(server).await;
        return is_there.map(|()| true).map_err(WriteError::unclear);
    }
    // Then it stays where it was.
    let is_back = matches!(has_both().await, Ok(Some(true)))
        && changes::remove(server, new, &never).await.is_ok();
    match is_back {
        true => Err(refused),
        false => Err(WriteError::unclear(refused.fault)),
    }
}

/// Whether both are names of one file, or `None` when it has only the new one
/// any more.
async fn has_both(
    server: &Session,
    old: &ServerPath,
    new: &ServerPath,
) -> Result<Option<bool>, Fault> {
    // One that is being written can change between the two looks.
    for _ in 0..3 {
        let (there, named) = join!(biased; look(server, old), look(server, new));
        let Some(named) = named? else {
            return Ok(Some(false));
        };
        let Some(there) = there? else {
            return Ok(None);
        };
        if is_one(&there, &named) == Some(true) {
            return Ok(Some(true));
        }
    }
    Ok(Some(false))
}

/// Gives something another path on its server, where nothing is.
pub(super) async fn put_at(
    server: &Arc<Session>,
    from: &ServerPath,
    to: &ServerPath,
    places: Places,
    stop: &Stop,
) -> Result<(), WriteError> {
    // Nothing of ours comes to the old place either before this is done.
    let turn = server.turns.take([from, to].map(Key::path), stop).await?;
    let old = async {
        match renames_by_link(server) {
            true => look(server, from).await,
            false => Ok(None),
        }
    };
    let (are_there, old, there) = join!(biased; places.look(server), old, look(server, to));
    are_there?;
    if there?.is_none() {
        // Afterwards one has to know whether something else is at the old place.
        let can_be_told = |file: &FileAttributes| is_file(file) && is_one(file, file).is_some();
        let what = match old?.as_ref().is_some_and(can_be_told) {
            true => What::File,
            false => What::Other,
        };
        let to = Free {
            path: to.clone(),
            places,
            _turn: turn,
        };
        return rename_new(server, from, &to, what, stop).await.map(drop);
    }
    // Windows and macOS find a file also by its name in other letters. Then it
    // is this one, and has the name already for the usual way to rename it.
    if !differs_only_in_case(from, to) || !ignores_case(server, from, to).await? {
        return Err(Fault::new(FaultCode::DestinationExists).into());
    }
    places.look(server).await?;
    match server.extensions.contains_key(POSIX_RENAME) {
        true => changes::swap(server, from, to, stop).await,
        false => changes::rename(server, from, to, stop).await,
    }
}

/// Whether both are in one folder, and their names are the same for somebody who
/// does not tell upper and lower case apart.
fn differs_only_in_case(old: &ServerPath, new: &ServerPath) -> bool {
    old.above() == new.above() && folded(old.name(), true) == folded(new.name(), true)
}

/// Whether what is found by the name `new` can only be what is called `old`, as
/// their folder does not tell upper and lower case apart. A list of what is in
/// it can be older than something with the other name.
async fn ignores_case(
    server: &Arc<Session>,
    old: &ServerPath,
    new: &ServerPath,
) -> Result<bool, Fault> {
    let folder = old.above();
    let list = async || -> Result<HashSet<Vec<u8>>, Fault> {
        let folder = Opened::folder(server.clone(), &folder).await?;
        let (names, _) = all_names(folder, 4, &room()).await?;
        Ok(names.into_iter().map(|row| row.name).collect())
    };
    let names = list().await?;
    let is_like_it = |name: &&Vec<u8>| folded(name, true) == folded(new.name(), true);
    if !names.contains(old.name()) || names.iter().filter(is_like_it).count() != 1 {
        return Ok(false);
    }
    if old.name().eq_ignore_ascii_case(new.name()) {
        // Then it also finds something by a name that nothing has.
        let itself = Some(old.name());
        let others = itself.into_iter().chain(names.iter().map(|name| &**name));
        let mut others = others.flat_map(other_letters);
        if let Some(other) = others.find(|it| it != new.name() && !names.contains(it)) {
            let found = look(server, &folder.inside(other)?).await?;
            return Ok(found.is_some());
        }
    }
    // It was found, and was not in the list. That is so once more.
    let found = look(server, new).await?;
    Ok(found.is_some() && !list().await?.contains(new.name()))
}

/// The same name with one letter in the other case.
fn other_letters(name: &[u8]) -> impl Iterator<Item = Vec<u8>> {
    let letters = (0..name.len()).filter(|at| name[*at].is_ascii_alphabetic());
    letters.map(|at| {
        let mut other = name.to_vec();
        other[at] ^= 0x20;
        other
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::remote::{RemotePath, ServerName};

    fn at(path: &str) -> ServerPath {
        let server = ServerName::parse("web").unwrap();
        ServerPath::from(&RemotePath::new(server, path).unwrap())
    }

    #[test]
    fn only_a_name_in_the_same_folder_can_be_the_same_one_in_other_letters() {
        let is_one = |old: &str, new: &str| differs_only_in_case(&at(old), &at(new));
        assert!(is_one("/srv/a.txt", "/srv/A.TXT"));
        assert!(is_one("/srv/\u{e9}", "/srv/\u{c9}"));
        assert!(!is_one("/srv/a.txt", "/srv/b.txt"));
        // Nothing says that these are one folder, and one of them can be more
        // exact than the other.
        assert!(!is_one("/srv/In/a.txt", "/srv/in/a.txt"));
        assert!(!is_one("/srv/In/a.txt", "/srv/in/A.txt"));
    }
}
