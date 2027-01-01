//! What a copy is about: everything in the chosen folders, and what is there
//! already where it should go. Looking changes nothing.
use super::{
    logins::Session,
    paths::{ServerPath, is_leaf},
    replace::RemoteStamp,
    sftp::{MOST, Opened, about_name, all_names, fault, is_about_all, is_file, room, stat, text},
    turns::Stop,
    watched::{Watched, changed},
    windows::{Junction, Junctions, Known, Way as WindowsWay},
};
use crate::{
    domain::{
        EntryKind, Fault, FaultCode,
        operations::{ItemStatus, validate_leaf_name},
        remote::RemotePath,
    },
    platform::{
        file_operations::{FolderEntry, PlannedPath},
        worker::{RemoteRow, RemoteStat, show_name},
    },
};
use russh_sftp::protocol::FileAttributes;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs, iter, mem,
    ops::Range,
    path::PathBuf,
    sync::Arc,
};
use tokio::{
    join,
    sync::Semaphore,
    task::{JoinSet, spawn_blocking},
    try_join,
};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};

/// How many folders of a server are read at once, and how many times at once
/// each of them is asked for names.
const FOLDERS: usize = 16;
const ASKS: usize = 4;
/// As many questions about single files and folders wait for their turn.
const LOOKS: usize = 256;

/// A folder or something in one.
#[derive(Clone, Debug)]
pub(super) enum Place {
    /// For people, and for the disk when it was there at the plan.
    Pc(PathBuf, Option<PlannedPath>),
    /// Only for people.
    Server(RemotePath),
}

impl Place {
    /// What is under this one, for the disk.
    pub(super) fn on_pc<'a>(
        &self,
        mut names: impl Iterator<Item = &'a [u8]>,
    ) -> Result<PlannedPath, Fault> {
        let Self::Pc(_, path) = self else {
            return Err(Fault::new(FaultCode::InvalidRequest));
        };
        let path = path.clone();
        let path = path.ok_or_else(|| Fault::new(FaultCode::NotFound))?;
        names.try_fold(path, |path, name| {
            path.inside(&String::from_utf8_lossy(name))
        })
    }

    /// What is under this one, for people.
    pub(super) fn show<'a>(&self, names: impl Iterator<Item = &'a [u8]>) -> String {
        let names = names.map(|name| show_name(name).0);
        match self {
            Self::Pc(path, _) => {
                let mut path = path.clone();
                path.extend(names);
                path.to_string_lossy().into_owned()
            }
            Self::Server(path) => {
                let mut text = path.to_string();
                for name in names {
                    if !text.ends_with('/') {
                        text.push('/');
                    }
                    text.push_str(&name);
                }
                text
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    File,
    Folder,
    /// Only for a copy that stays on its server. All others are of what the
    /// link leads to.
    Link,
}

/// What has the name already where an item should go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum There {
    Nothing,
    /// With where the link leads, when it is at the end of one.
    File(RemoteStamp, Option<Box<Leads>>),
    Folder(Option<Box<Leads>>),
    /// What a link says, when another one should go there.
    Link(Box<[u8]>),
    /// It is no file, a link that leads nowhere, or another chosen item that
    /// goes there too.
    Other,
}

/// Where a link leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Leads {
    /// It has this path without links.
    To(ServerPath),
    /// The server does not tell that, but what the link says.
    Says(Box<[u8]>),
    /// It is none, but it is not a folder of its own either. Only Windows has
    /// these.
    Somewhere(Junction),
}

impl Leads {
    pub(super) async fn of(session: &Session, link: &ServerPath) -> Result<Self, Fault> {
        let sftp = &session.sftp;
        // Windows only looks at the text of a path, and so do some servers that
        // are written in Go or Python. Then the link has its own path.
        if !session.has_windows {
            let real = sftp.realpath(link).await.map_err(fault)?;
            let real = ServerPath::told(real)?;
            if real != *link {
                return Ok(Self::To(real));
            }
        }
        let says = text(sftp.readlink(link).await.map_err(fault)?)?;
        Ok(Self::Says(says.as_bytes().into()))
    }
}

/// What a link says, or nothing when the server does not tell it.
pub(super) async fn says(session: &Session, link: &ServerPath) -> Result<Box<[u8]>, Fault> {
    let says = session.sftp.readlink(link).await.map_err(fault);
    match says.and_then(text) {
        Ok(says) => Ok(says.as_bytes().into()),
        Err(fault) if is_about_all(&fault) => Err(fault),
        Err(_) => Ok(Box::default()),
    }
}

/// A folder on a server that files go into, as it was at the plan.
#[derive(Clone, Debug)]
pub(super) struct RealFolder {
    /// Without links, as far as the server tells that.
    pub(super) path: ServerPath,
    /// When there is a link all the same.
    leads: Option<Leads>,
    /// Only for Windows, when somebody can tell junctions there.
    way: Option<WindowsWay>,
}

impl RealFolder {
    /// The folder at `path`. Nothing goes to something else.
    pub(super) async fn at(session: &Arc<Session>, path: &RemotePath) -> Result<Self, Fault> {
        let mut folder = Self::now(session, path).await?;
        let known = Known::of(session, [&folder.path].into_iter()).await?;
        folder.way = known.and_then(|known| known.way_if_told(&folder.path));
        Ok(folder)
    }

    /// The same without the folders above it, which only Windows needs.
    async fn now(session: &Session, path: &RemotePath) -> Result<Self, Fault> {
        let sftp = &session.sftp;
        let (told, real, itself) = join!(
            biased;
            sftp.stat(path.path()),
            sftp.realpath(path.path()),
            sftp.lstat(path.path()),
        );
        let told = told.map_err(fault)?.attrs;
        // Some servers do not tell what it is.
        if stat(&told).kind != EntryKind::Folder && told.permissions.is_some() {
            return Err(Fault::new(FaultCode::NotFound));
        }
        let path = ServerPath::from(path);
        let real = ServerPath::told(real.map_err(fault)?)?;
        let fold = |path: &ServerPath| folded(path.trimmed(), session.has_windows);
        let is_link = stat(&itself.map_err(fault)?.attrs).kind == EntryKind::Link;
        let leads = match is_link && fold(&real) == fold(&path) {
            true => Some(Leads::Says(says(session, &path).await?)),
            false => None,
        };
        let way = None;
        Ok(Self {
            path: real,
            leads,
            way,
        })
    }

    /// The same folder, for everything that goes into it.
    pub(super) fn watched(&self) -> Watched {
        Watched::planned(self.path.clone(), self.leads.as_ref(), self.way.clone())
    }
}

/// Something that was chosen on a server.
#[derive(Debug)]
pub(super) struct Origin {
    name: Box<[u8]>,
    path: ServerPath,
    /// The folder that it is in, when its copy stays on the server. Then links
    /// are copied themselves, and none is on the way to anything that is copied.
    place: Option<Arc<Watched>>,
    /// Only for a junction, as it is copied like a folder.
    leads: Option<Leads>,
}

impl Origin {
    /// It is copied to somewhere else, and so is all that links lead to.
    fn with_links(chosen: &RemotePath) -> Result<Self, Fault> {
        let name = chosen.name().map(str::as_bytes);
        let name = name.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
        Ok(Self {
            name: name.into(),
            path: chosen.into(),
            place: None,
            leads: None,
        })
    }
}

/// Why an item is not copied, when that is known beforehand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Trouble {
    pub(super) status: ItemStatus,
    pub(super) reason: FaultCode,
}

impl Trouble {
    fn skipped(reason: FaultCode) -> Self {
        let status = ItemStatus::Skipped;
        Self { status, reason }
    }

    fn failed(fault: &Fault) -> Self {
        let (status, reason) = (ItemStatus::Failed, fault.code);
        Self { status, reason }
    }
}

#[derive(Debug)]
pub(super) struct Item {
    /// The folder it is in, which comes before it, or `None` for a chosen one.
    pub(super) parent: Option<u32>,
    /// The number of the chosen one that it belongs to.
    pub(super) root: u32,
    /// As its server has it, and UTF-8 on this PC.
    pub(super) name: Box<[u8]>,
    pub(super) kind: Kind,
    /// Of a file. It is there when its server has told it, and so is the mode.
    pub(super) size: Option<u64>,
    pub(super) mode: Option<u32>,
    pub(super) trouble: Option<Trouble>,
    pub(super) there: There,
}

/// Everything that is to be copied, without what is in the folders that cannot
/// be.
#[derive(Debug)]
pub(super) struct Scan {
    /// Where the chosen ones are.
    pub(super) roots: Vec<Place>,
    /// The same for their server, when they are on one.
    origins: Vec<Origin>,
    /// The folder that they go to.
    pub(super) target: Place,
    /// The same as it is there, when it is on a server.
    pub(super) real: Option<RealFolder>,
    /// Whether the names in it are those of Windows.
    pub(super) has_windows: bool,
    pub(super) items: Vec<Item>,
    /// The chosen ones, then all that is directly in them, and so on.
    pub(super) levels: Vec<Range<usize>>,
    /// The chosen ones that are in the target folder already.
    pub(super) in_place: Vec<bool>,
}

impl Scan {
    /// The chosen one, and all down to an item.
    fn numbers(&self, item: u32) -> Vec<u32> {
        let above = |item: &u32| self.items[*item as usize].parent;
        let mut way: Vec<_> = iter::successors(Some(item), above).collect();
        way.reverse();
        way
    }

    /// The names of these.
    fn names(&self, item: u32) -> impl Iterator<Item = &[u8]> {
        let way = self.numbers(item).into_iter();
        way.map(|item| &*self.items[item as usize].name)
    }

    fn root(&self, item: u32) -> &Place {
        &self.roots[self.items[item as usize].root as usize]
    }

    pub(super) fn source_on_pc(&self, item: u32) -> Result<PlannedPath, Fault> {
        self.root(item).on_pc(self.names(item).skip(1))
    }

    fn origin(&self, item: u32) -> Result<&Origin, Fault> {
        let origin = self.origins.get(self.items[item as usize].root as usize);
        origin.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))
    }

    pub(super) fn source_on_server(&self, item: u32) -> Result<ServerPath, Fault> {
        let mut names = self.names(item).skip(1);
        let path = self.origin(item)?.path.clone();
        names.try_fold(path, |path, name| path.inside(name))
    }

    /// The folder that a chosen one is in, when its copy stays on its server.
    /// Nothing else has to be looked at while it is copied.
    pub(super) fn origin_folder(&self, item: u32) -> Option<&Arc<Watched>> {
        self.origin(item).ok()?.place.as_ref()
    }

    /// An item that is a folder, for the same. `above` is the one that it is in,
    /// if that is an item too.
    pub(super) fn source_folder(
        &self,
        item: u32,
        above: Option<&Watched>,
    ) -> Result<Watched, Fault> {
        let (origin, path) = (self.origin(item)?, self.source_on_server(item)?);
        let (above, leads) = match above {
            Some(above) => (above, None),
            None => {
                let place = origin.place.as_deref();
                let place = place.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
                (place, origin.leads.as_ref())
            }
        };
        Ok(above.inside(path, leads))
    }

    pub(super) fn show_source(&self, item: u32) -> String {
        self.root(item).show(self.names(item).skip(1))
    }

    /// The names from the target folder down to where an item goes, when the
    /// chosen ones have these new names.
    pub(super) fn way<'a>(
        &'a self,
        item: u32,
        new: &'a [Option<String>],
    ) -> impl Iterator<Item = &'a [u8]> {
        let new = &new[self.items[item as usize].root as usize];
        let mut new = new.as_ref().map(|name| name.as_bytes());
        self.names(item).map(move |name| new.take().unwrap_or(name))
    }

    /// Where an item goes on its server. No link is on the way there, as
    /// somebody could change where it leads.
    pub(super) fn target_on_server(
        &self,
        item: u32,
        new: &[Option<String>],
    ) -> Result<ServerPath, Fault> {
        let real = self.real.as_ref();
        let real = real.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
        let mut path = real.path.clone();
        for (number, name) in self.numbers(item).into_iter().zip(self.way(item, new)) {
            path = path.inside(name)?;
            if number != item
                && let Some(Leads::To(real)) = self.leads(number, new)
            {
                path = real.clone();
            }
        }
        Ok(path)
    }

    /// Where the folder leads that is there already where an item goes, when it
    /// is somewhere else.
    pub(super) fn leads(&self, item: u32, new: &[Option<String>]) -> Option<&Leads> {
        let item = &self.items[item as usize];
        match &item.there {
            There::Folder(leads) if new[item.root as usize].is_none() => leads.as_deref(),
            _ => None,
        }
    }

    /// For each item whether it is left out, by itself or with a folder that is.
    pub(super) fn left_out(&self, is_out: impl Fn(&Item) -> bool) -> Vec<bool> {
        let mut out: Vec<bool> = Vec::with_capacity(self.items.len());
        for item in &self.items {
            // A folder comes before everything in it.
            let is_in_one = item.parent.is_some_and(|parent| out[parent as usize]);
            out.push(is_in_one || is_out(item));
        }
        out
    }

    /// The target folder on a server, for all that goes into it. Fails when it
    /// is another one by now.
    pub(super) async fn is_there(&self, session: &Arc<Session>) -> Result<Watched, Fault> {
        let (Place::Server(path), Some(real)) = (&self.target, &self.real) else {
            return Err(Fault::new(FaultCode::InvalidRequest));
        };
        let watched = real.watched();
        let now = RealFolder::now(session, path);
        let (now, look) = join!(biased; now, watched.look(session));
        let now = now?;
        if (&now.path, &now.leads) != (&real.path, &real.leads) {
            return Err(changed());
        }
        look.map(|()| watched)
    }

    /// Like `site/index.html`.
    pub(super) fn show_name(&self, item: u32) -> String {
        let names = self.names(item).map(|name| show_name(name).0);
        names.collect::<Vec<_>>().join("/")
    }
}

// ------------------------------------------------------------- what is chosen

/// What is found out about an item before it has a number.
struct Found {
    name: Box<[u8]>,
    kind: Kind,
    size: Option<u64>,
    mode: Option<u32>,
    trouble: Option<Trouble>,
}

impl Found {
    fn no_good(name: Box<[u8]>, trouble: Trouble) -> Self {
        Self {
            name,
            kind: Kind::File,
            size: None,
            mode: None,
            trouble: Some(trouble),
        }
    }
}

/// The names that a folder can hold, one after the other.
struct Rules {
    has_windows: bool,
    /// The names come from a server with Windows. Some of them stand for other
    /// files there.
    from_windows: bool,
    /// Only for Windows.
    taken: HashSet<Vec<u8>>,
}

impl Rules {
    fn new(has_windows: bool) -> Self {
        Self {
            has_windows,
            from_windows: false,
            taken: HashSet::new(),
        }
    }

    fn check(&mut self, name: &[u8]) -> Option<Trouble> {
        self.refusal(name).map(Trouble::skipped)
    }

    fn refusal(&mut self, name: &[u8]) -> Option<FaultCode> {
        let refusal = name_refusal(name, self.has_windows || self.from_windows);
        if refusal.is_some() || !self.has_windows {
            return refusal;
        }
        let is_new = self.taken.insert(folded(name, true));
        (!is_new).then_some(FaultCode::NameCaseConflict)
    }
}

/// Why nothing in a folder can be called `name`.
pub(super) fn name_refusal(name: &[u8], has_windows: bool) -> Option<FaultCode> {
    if !is_leaf(name) {
        return Some(FaultCode::NameNotAllowed);
    }
    if !has_windows {
        return (name.len() > 255).then_some(FaultCode::NameNotAllowed);
    }
    match str::from_utf8(name) {
        Err(_) => Some(FaultCode::NameNotText),
        Ok(name) => validate_leaf_name(name)
            .is_err()
            .then_some(FaultCode::NameNotAllowed),
    }
}

/// The same for names and paths that are the same where they are. Windows does
/// not tell upper and lower case apart.
pub(super) fn folded(name: &[u8], has_windows: bool) -> Vec<u8> {
    match has_windows {
        true => String::from_utf8_lossy(name).to_lowercase().into_bytes(),
        false => name.to_vec(),
    }
}

/// The items as they are found.
struct Tree {
    items: Vec<Item>,
    levels: Vec<Range<usize>>,
}

impl Tree {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            levels: Vec::new(),
        }
    }

    fn push(&mut self, parent: Option<u32>, found: Found) -> Result<u32, Fault> {
        if self.items.len() == MOST {
            return Err(Fault::new(FaultCode::ResourceLimit));
        }
        let number = self.items.len() as u32;
        self.items.push(Item {
            parent,
            root: parent.map_or(number, |parent| self.items[parent as usize].root),
            name: found.name,
            kind: found.kind,
            size: found.size,
            mode: found.mode,
            trouble: found.trouble,
            there: There::Nothing,
        });
        Ok(number)
    }

    /// All that was pushed since the last time is one level.
    fn end_level(&mut self) {
        let start = self.levels.last().map_or(0, |level| level.end);
        if start < self.items.len() {
            self.levels.push(start..self.items.len());
        }
    }

    fn fail(&mut self, item: u32, fault: &Fault) {
        self.items[item as usize].trouble = Some(match fault.code {
            FaultCode::LinkSkipped => Trouble::skipped(fault.code),
            _ => Trouble::failed(fault),
        });
    }
}

/// One after the other, as long as somebody wants them.
fn wanted<T>(all: impl Iterator<Item = T>, stop: &Stop) -> impl Iterator<Item = Result<T, Fault>> {
    all.map(|one| stop.check().map(|()| one))
}

/// Looks at files and folders of this PC that are to be sent to a server. Tells
/// where the chosen ones are, too.
fn walk_pc(
    sources: Vec<PathBuf>,
    has_windows: bool,
    stop: &Stop,
) -> Result<(Vec<Place>, Tree), Fault> {
    let mut tree = Tree::new();
    let (mut places, mut folders) = (Vec::new(), Vec::new());
    for source in wanted(sources.into_iter(), stop) {
        let source = source?;
        let name = source.file_name().map(|name| name.to_string_lossy());
        let name = name.ok_or_else(|| Fault::new(FaultCode::InvalidPath))?;
        let (path, found) = match PlannedPath::chosen(&source) {
            // Two that are chosen can have one name. That is a conflict, and it
            // can be solved.
            Ok((path, entry)) => (Some(path), on_pc(entry, &mut Rules::new(has_windows))),
            Err(fault) => {
                let trouble = Trouble::failed(&fault);
                (None, Found::no_good(name.as_bytes().into(), trouble))
            }
        };
        let is_folder = found.kind == Kind::Folder;
        let number = tree.push(None, found)?;
        if is_folder {
            folders.extend(path.clone().map(|path| (number, path)));
        }
        places.push(Place::Pc(source, path));
    }
    tree.end_level();
    while !folders.is_empty() {
        for folder in wanted(mem::take(&mut folders).into_iter(), stop) {
            let (number, path) = folder?;
            let mut rules = Rules::new(has_windows);
            let mut read = || -> Result<_, Fault> {
                let mut inside = Vec::new();
                for entry in wanted(path.entries()?, stop) {
                    inside.push(on_pc(entry??, &mut rules));
                    if inside.len() > MOST {
                        return Err(Fault::new(FaultCode::ResourceLimit));
                    }
                }
                Ok(inside)
            };
            let inside = match read() {
                Ok(inside) => inside,
                Err(
                    fault @ Fault {
                        code: FaultCode::ResourceLimit | FaultCode::Cancelled,
                        ..
                    },
                ) => return Err(fault),
                Err(fault) => {
                    tree.fail(number, &fault);
                    continue;
                }
            };
            for found in inside {
                let path = (found.kind == Kind::Folder)
                    .then(|| path.clone().inside(&String::from_utf8_lossy(&found.name)))
                    .transpose()?;
                let number = tree.push(Some(number), found)?;
                folders.extend(path.map(|path| (number, path)));
            }
        }
        tree.end_level();
    }
    Ok((places, tree))
}

/// The names of all that is in a folder on this PC.
pub(super) fn names_on_pc(folder: &PlannedPath, stop: &Stop) -> Result<Vec<OsString>, Fault> {
    let entries = wanted(folder.entries()?, stop);
    entries.map(|entry| Ok(entry??.name)).collect()
}

/// Links are not followed, as with copies on this PC.
fn on_pc(entry: FolderEntry, rules: &mut Rules) -> Found {
    let shown = entry.name.to_string_lossy();
    let bytes = shown.as_bytes().into();
    if entry.name.to_str().is_none() {
        return Found::no_good(bytes, Trouble::skipped(FaultCode::NameNotAllowed));
    }
    if entry.is_link {
        return Found::no_good(bytes, Trouble::skipped(FaultCode::LinkSkipped));
    }
    let trouble = rules.check(&bytes);
    if let Some(trouble) = trouble {
        return Found::no_good(bytes, trouble);
    }
    let (kind, size) = match entry.is_folder {
        true => (Kind::Folder, None),
        false => (Kind::File, Some(entry.size)),
    };
    Found {
        name: bytes,
        kind,
        size,
        mode: None,
        trouble,
    }
}

/// The real place of a folder on a server, and of those from which a link has
/// led on.
struct Way {
    real: ServerPath,
    before: Option<Arc<Way>>,
}

impl Way {
    /// Whether whoever goes from here to `real` comes here again, or has been
    /// there.
    fn comes_back_from(&self, real: &ServerPath) -> bool {
        let ways = iter::successors(Some(self), |way| way.before.as_deref());
        ways.into_iter().any(|way| is_in(&way.real, real))
    }
}

/// Whether a real path is `folder` or in it.
pub(super) fn is_in(path: &[u8], folder: &[u8]) -> bool {
    let rest = path.strip_prefix(folder);
    rest.is_some_and(|rest| rest.is_empty() || rest[0] == b'/' || folder.ends_with(b"/"))
}

/// What becomes of the links in a folder.
#[derive(Clone)]
enum Links {
    /// They are followed, but not back. So far they have led here.
    Followed(Arc<Way>),
    /// They are copied themselves, and nobody has asked for what is elsewhere.
    /// So the folder has to be in this one all the time, and it only leads
    /// somewhere when it is a junction that was chosen.
    Copied(Arc<Watched>, Option<Leads>),
}

impl Links {
    /// What becomes of them in the folder at `path`, for which these are.
    fn inside(&self, path: &ServerPath) -> Self {
        match self {
            Self::Followed(way) => Self::Followed(way.clone()),
            Self::Copied(above, leads) => {
                let itself = above.inside(path.clone(), leads.as_ref());
                Self::Copied(Arc::new(itself), None)
            }
        }
    }

    /// The same for a folder called `name` there.
    fn of(&self, name: &[u8]) -> Result<Self, Fault> {
        Ok(match self {
            Self::Followed(way) => {
                let (real, before) = (way.real.inside(name)?, way.before.clone());
                Self::Followed(Arc::new(Way { real, before }))
            }
            Self::Copied(itself, _) => Self::Copied(itself.clone(), None),
        })
    }
}

/// A folder on a server that is to be read.
struct Folder {
    item: u32,
    is_chosen: bool,
    path: ServerPath,
    links: Links,
}

/// Looks at files and folders of a server that are to be copied. On one with
/// Windows it only goes into the folders themselves, as nobody can see there what
/// leads back. Tells more about the chosen ones, too.
async fn walk_server(
    session: &Arc<Session>,
    mut chosen: Vec<Origin>,
    has_windows: bool,
) -> Result<(Vec<Origin>, Tree), Fault> {
    let junctions = Junctions::of(session).await?;
    let rules = || Rules {
        from_windows: session.has_windows,
        ..Rules::new(has_windows)
    };
    let room = room();
    let mut tree = Tree::new();
    let mut folders = Vec::new();
    let looks = chosen.iter().map(|one| {
        let trouble = rules().check(&one.name);
        let (session, path, place) = (session.clone(), one.path.clone(), one.place.clone());
        async move {
            match (trouble, place) {
                (Some(trouble), _) => Ok(Err(trouble)),
                (None, None) => look_behind(session, path, None).await,
                (None, Some(place)) => look_at(session, path, place, junctions).await,
            }
        }
    });
    let looked = answers(session, looks).await?;
    for (one, looked) in chosen.iter_mut().zip(looked) {
        if let Ok((_, _, Some(Links::Copied(_, leads)))) = &looked {
            one.leads = leads.clone();
        }
        let (above, name) = (Above::Nothing(&one.path), one.name.clone());
        add(&mut tree, &mut folders, above, name, looked)?;
    }
    tree.end_level();
    while !folders.is_empty() {
        let mut waiting = mem::take(&mut folders).into_iter().enumerate();
        let mut asked = JoinSet::new();
        let mut read = HashMap::new();
        let mut next = 0;
        loop {
            while asked.len() < FOLDERS
                && let Some((place, folder)) = waiting.next()
            {
                let (session, rules) = (session.clone(), rules());
                let room = room.clone();
                asked.spawn(async move {
                    let inside = read_folder(&session, &folder, rules, junctions, &room);
                    let inside = inside.await;
                    (place, folder, inside)
                });
            }
            let Some(done) = asked.join_next().await else {
                break;
            };
            let (place, folder, inside) = done.map_err(|_| Fault::new(FaultCode::IoError))?;
            read.insert(place, (folder, inside));
            // In the order of the folders, whichever is there first.
            while let Some((folder, inside)) = read.remove(&next) {
                next += 1;
                match inside {
                    Ok(inside) => {
                        for (name, looked) in inside {
                            let above = Above::Folder(&folder);
                            add(&mut tree, &mut folders, above, name, looked)?;
                        }
                    }
                    Err(fault)
                        if is_about_all(&fault) || fault.code == FaultCode::ResourceLimit =>
                    {
                        return Err(fault);
                    }
                    Err(fault) => tree.fail(folder.item, &fault),
                }
            }
        }
        tree.end_level();
    }
    Ok((chosen, tree))
}

/// The answers to these questions, in their order. A failure ends all of them.
async fn answers<T: Send + 'static, F>(
    session: &Session,
    mut questions: impl Iterator<Item = F>,
) -> Result<Vec<T>, Fault>
where
    F: Future<Output = Result<T, Fault>> + Send + 'static,
{
    let (mut asked, mut answers) = (JoinSet::new(), Vec::new());
    loop {
        while asked.len() < LOOKS
            && let Some(question) = questions.next()
        {
            let (place, budget) = (answers.len(), session.budget.clone());
            answers.push(None);
            asked.spawn(async move { (place, budget.look(question).await) });
        }
        let Some(answer) = asked.join_next().await else {
            return Ok(answers.into_iter().flatten().collect());
        };
        let (place, answer) = answer.map_err(|_| Fault::new(FaultCode::IoError))?;
        answers[place] = Some(answer?);
    }
}

/// What something on a server is, or why it is not copied.
type Looked = Result<(Kind, RemoteStat, Option<Links>), Trouble>;

/// Where something on a server was found.
enum Above<'a> {
    /// It is a chosen one, with this path.
    Nothing(&'a ServerPath),
    Folder(&'a Folder),
}

fn add(
    tree: &mut Tree,
    folders: &mut Vec<Folder>,
    above: Above<'_>,
    name: Box<[u8]>,
    looked: Looked,
) -> Result<(), Fault> {
    let parent = match &above {
        Above::Nothing(_) => None,
        Above::Folder(folder) => Some(folder.item),
    };
    let (kind, stat, links) = match looked {
        Ok(looked) => looked,
        Err(trouble) => return tree.push(parent, Found::no_good(name, trouble)).map(drop),
    };
    // Only folders have these.
    let folder = match (links, above) {
        (None, _) => None,
        (Some(links), Above::Nothing(path)) => Some((path.clone(), links)),
        (Some(links), Above::Folder(folder)) => Some((folder.path.inside(&name)?, links)),
    };
    let item = tree.push(
        parent,
        Found {
            name,
            kind,
            size: match kind {
                Kind::File => stat.size,
                Kind::Folder | Kind::Link => None,
            },
            mode: stat.mode,
            trouble: None,
        },
    )?;
    folders.extend(folder.map(|(path, links)| Folder {
        item,
        is_chosen: parent.is_none(),
        path,
        links,
    }));
    Ok(())
}

/// Everything in a folder, by its name.
async fn read_folder(
    session: &Arc<Session>,
    folder: &Folder,
    mut rules: Rules,
    junctions: Option<Junctions>,
    room: &Arc<Semaphore>,
) -> Result<Vec<(Box<[u8]>, Looked)>, Fault> {
    let is_junction = async {
        match junctions {
            Some(junctions) if !folder.is_chosen => {
                let is_one = junctions.is_one(session, &folder.path).await;
                is_one.map(|is_one| is_one == Some(true))
            }
            _ => Ok(false),
        }
    };
    let links = folder.links.inside(&folder.path);
    let read = async {
        let opened = Opened::folder(session.clone(), &folder.path);
        let (opened, is_junction) = join!(biased; opened, is_junction);
        if is_junction? {
            return Err(Fault::new(FaultCode::LinkSkipped));
        }
        let names = all_names(opened?, ASKS, room);
        match &links {
            Links::Followed(_) => names.await,
            // Something else can have come to its path before it was opened.
            Links::Copied(itself, _) => {
                let (is_there, names) = join!(biased; itself.look(session), names);
                is_there.and(names)
            }
        }
    };
    let (mut rows, taken) = session.budget.read(read).await?;
    // They are kept as long as the copy.
    taken.forget();
    rows.sort_unstable_by(|one, other| one.name.cmp(&other.name));
    // One can come twice when it is replaced meanwhile.
    rows.dedup_by(|one, other| one.name == other.name);
    let mut inside = Vec::with_capacity(rows.len());
    let mut unclear = Vec::new();
    for RemoteRow { name, stat } in rows {
        let path = match rules.check(&name) {
            Some(trouble) => Err(trouble),
            None => {
                let path = folder.path.inside(&name);
                path.map_err(|fault| Trouble::skipped(fault.code))
            }
        };
        let looked = match path {
            Err(trouble) => Err(trouble),
            Ok(path) => match stat.kind {
                EntryKind::File => Ok((Kind::File, stat, None)),
                EntryKind::Folder => match links.of(&name) {
                    Ok(links) => Ok((Kind::Folder, stat, Some(links))),
                    Err(fault) => Err(Trouble::skipped(fault.code)),
                },
                EntryKind::Link if matches!(links, Links::Copied(..)) => {
                    Ok((Kind::Link, stat, None))
                }
                // Told again below.
                EntryKind::Link | EntryKind::Unknown => {
                    unclear.push((inside.len(), path));
                    Err(Trouble::skipped(FaultCode::SpecialFile))
                }
            },
        };
        inside.push((name.into(), looked));
    }
    let (places, paths): (Vec<_>, Vec<_>) = unclear.into_iter().unzip();
    let looks = paths.into_iter().map(|path| {
        let (session, links) = (session.clone(), links.clone());
        async move {
            match links {
                Links::Followed(way) => look_behind(session, path, Some(way)).await,
                Links::Copied(itself, _) => look_at(session, path, itself, junctions).await,
            }
        }
    });
    let looked = answers(session, looks).await?;
    for (place, looked) in places.into_iter().zip(looked) {
        inside[place].1 = match looked {
            Ok((Kind::Folder, ..)) if junctions.is_some() => {
                Err(Trouble::skipped(FaultCode::LinkSkipped))
            }
            looked => looked,
        };
    }
    Ok(inside)
}

/// It is only about one of them, unless it is about the connection.
fn trouble(fault: Fault) -> Result<Looked, Fault> {
    match is_about_all(&fault) {
        true => Err(fault),
        false => Ok(Err(Trouble::failed(&fault))),
    }
}

/// Finds out what is at `path` in the folder `above`. Of a link it is the link
/// itself.
async fn look_at(
    session: Arc<Session>,
    path: ServerPath,
    above: Arc<Watched>,
    junctions: Option<Junctions>,
) -> Result<Looked, Fault> {
    let look = async {
        let told = session.sftp.lstat(&path);
        let (told, is_there) = join!(biased; told, above.look(&session));
        is_there?;
        let told = stat(&told.map_err(fault)?.attrs);
        let junction = match junctions.filter(|_| told.kind == EntryKind::Folder) {
            Some(junctions) => junctions.at(&session, &path).await?,
            None => None,
        };
        Ok((told, junction.map(Leads::Somewhere)))
    };
    let (told, leads) = match look.await {
        Ok(looked) => looked,
        Err(fault) => return trouble(fault),
    };
    Ok(match told.kind {
        EntryKind::Folder => Ok((Kind::Folder, told, Some(Links::Copied(above, leads)))),
        EntryKind::Link => Ok((Kind::Link, told, None)),
        _ => file(told),
    })
}

/// Finds out what is at `path`, or what a link there leads to. That is not
/// somewhere on the way there.
async fn look_behind(
    session: Arc<Session>,
    path: ServerPath,
    before: Option<Arc<Way>>,
) -> Result<Looked, Fault> {
    let sftp = &session.sftp;
    let (told, real) = join!(biased; sftp.stat(&path), sftp.realpath(&path));
    let told = match told.map_err(fault) {
        Ok(told) => stat(&told.attrs),
        // A link that leads nowhere is there itself.
        Err(Fault { code }) if code == FaultCode::NotFound && sftp.lstat(&path).await.is_ok() => {
            return Ok(Err(Trouble::skipped(code)));
        }
        Err(fault) => return trouble(fault),
    };
    if told.kind != EntryKind::Folder {
        return Ok(file(told));
    }
    let real = match real.map_err(fault).and_then(ServerPath::told) {
        Ok(real) => real,
        Err(fault) => return trouble(fault),
    };
    if let Some(way) = &before {
        if way.comes_back_from(&real) {
            return Ok(Err(Trouble::skipped(FaultCode::LinkLoop)));
        }
        // Not every server follows it, and then nobody knows whether it leads
        // back.
        if real == path {
            match sftp.lstat(&path).await {
                Err(error) => return trouble(fault(error)),
                Ok(itself) if stat(&itself.attrs).kind == EntryKind::Link => {
                    return Ok(Err(Trouble::skipped(FaultCode::LinkSkipped)));
                }
                Ok(_) => {}
            }
        }
    }
    let links = Links::Followed(Arc::new(Way { real, before }));
    Ok(Ok((Kind::Folder, told, Some(links))))
}

/// Whoever opens a pipe waits for somebody else, so only files are.
fn file(told: RemoteStat) -> Looked {
    // Some servers do not tell what it is.
    if told.kind == EntryKind::File || told.mode.unwrap_or_default() & 0o170_000 == 0 {
        return Ok((Kind::File, told, None));
    }
    Err(Trouble::skipped(FaultCode::SpecialFile))
}

// ------------------------------------------------------------- what is there

/// The files and folders that somebody has chosen.
pub(super) enum Sources {
    Pc(Vec<PathBuf>),
    /// All on one server.
    Server(Arc<Session>, Vec<RemotePath>),
}

/// The folder that they go to.
pub(super) enum Target {
    Pc(PathBuf),
    Server(Arc<Session>, RemotePath),
}

pub(super) async fn scan(sources: Sources, target: Target, stop: Stop) -> Result<Scan, Fault> {
    let has_windows = match &target {
        Target::Pc(_) => true,
        Target::Server(session, _) => session.has_windows,
    };
    let (roots, origins, tree, in_place, (place, real)) = match sources {
        Sources::Pc(paths) => {
            let found = target.find().await?;
            let in_place = vec![false; paths.len()];
            let stop = stop.clone();
            let walk = spawn_blocking(move || walk_pc(paths, has_windows, &stop)).await;
            let (roots, tree) = walk.map_err(|_| Fault::new(FaultCode::IoError))??;
            (roots, Vec::new(), tree, in_place, found)
        }
        Sources::Server(session, paths) => {
            let stays = matches!(&target, Target::Server(to, _) if Arc::ptr_eq(to, &session));
            let (found, in_place, (origins, tree)) = match stays {
                true => {
                    let found = target.find().await?;
                    let (origins, in_place) = find_origins(&session, &paths, &found.1).await?;
                    let walk = walk_server(&session, origins, has_windows);
                    (found, in_place, walk.await?)
                }
                false => {
                    let origins = paths.iter().map(Origin::with_links);
                    let origins = origins.collect::<Result<_, _>>()?;
                    let walk = walk_server(&session, origins, has_windows);
                    let (found, walked) = try_join!(target.find(), walk)?;
                    (found, vec![false; paths.len()], walked)
                }
            };
            let roots = paths.into_iter().map(Place::Server).collect();
            (roots, origins, tree, in_place, found)
        }
    };
    let mut scan = Scan {
        roots,
        origins,
        target: place,
        real,
        has_windows,
        items: tree.items,
        levels: tree.levels,
        in_place,
    };
    scan.look_there(&target, &stop).await?;
    Ok(scan)
}

impl Target {
    /// The folder, where it is now. A server tells it without links, too.
    async fn find(&self) -> Result<(Place, Option<RealFolder>), Fault> {
        match self {
            Self::Pc(path) => {
                let (shown, path) = (path.clone(), path.clone());
                let find = spawn_blocking(move || PlannedPath::folder(&path)).await;
                let found = find.map_err(|_| Fault::new(FaultCode::IoError))??;
                Ok((Place::Pc(shown, Some(found)), None))
            }
            Self::Server(session, path) => {
                let real = RealFolder::at(session, path).await?;
                Ok((Place::Server(path.clone()), Some(real)))
            }
        }
    }
}

/// The chosen ones of a copy that stays on its server, and whether they are in
/// the folder `target` already.
async fn find_origins(
    session: &Arc<Session>,
    chosen: &[RemotePath],
    target: &Option<RealFolder>,
) -> Result<(Vec<Origin>, Vec<bool>), Fault> {
    let target = target.as_ref();
    let target = target.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
    let lies = find_itself(session, chosen, &target.path).await?;
    if lies.iter().any(|(_, lies)| *lies == Lies::Around) {
        return Err(Fault::new(FaultCode::IntoItself));
    }
    let paths = lies.iter().map(|(path, _)| path);
    let folders = folders_of(session, paths, Watched::only_read).await?;
    let in_place = lies.iter().map(|(_, lies)| *lies == Lies::Inside);
    let in_place = in_place.collect();
    let origins = lies.into_iter().map(|(path, _)| Origin {
        name: path.name().into(),
        place: folders.get(&path.above()).cloned(),
        path,
        leads: None,
    });
    Ok((origins.collect(), in_place))
}

/// The folders that these are in, as they are watched by `watch`.
pub(super) async fn folders_of<'a>(
    session: &Arc<Session>,
    paths: impl Iterator<Item = &'a ServerPath>,
    watch: fn(ServerPath, Option<WindowsWay>) -> Watched,
) -> Result<HashMap<ServerPath, Arc<Watched>>, Fault> {
    let folders: HashSet<_> = paths.map(ServerPath::above).collect();
    let known = Known::of(session, folders.iter()).await?;
    let watched = |folder: ServerPath| {
        let way = known.as_ref();
        let way = way.and_then(|known| known.way_if_told(&folder));
        (folder.clone(), Arc::new(watch(folder, way)))
    };
    Ok(folders.into_iter().map(watched).collect())
}

/// Where the target folder is, seen from a chosen one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Lies {
    /// The chosen one is in it already.
    Inside,
    /// It is the chosen one, or somewhere in it.
    Around,
    Elsewhere,
}

/// How the chosen ones lie to the real folder `target` on their server, and
/// their own paths without links above them.
pub(super) async fn find_itself(
    session: &Session,
    sources: &[RemotePath],
    target: &ServerPath,
) -> Result<Vec<(ServerPath, Lies)>, Fault> {
    let above = real_folders(session, sources).await?;
    let lies = sources.iter().zip(above).map(|(source, above)| {
        let fold = |path: &[u8]| folded(path, session.has_windows);
        let target = fold(target);
        let itself = above.inside(source.name().unwrap_or_default())?;
        let lies = if is_in(&target, &fold(&itself)) {
            Lies::Around
        } else if fold(&above) == target {
            Lies::Inside
        } else {
            Lies::Elsewhere
        };
        Ok((itself, lies))
    });
    lies.collect()
}

/// The folders that these are in, without links. All of them have a name.
pub(super) async fn real_folders(
    session: &Session,
    paths: &[RemotePath],
) -> Result<Vec<ServerPath>, Fault> {
    let mut known = HashMap::new();
    let mut folders = Vec::with_capacity(paths.len());
    for path in paths {
        let above = path.parent();
        let above = above.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
        if !known.contains_key(above.path()) {
            let real = session.sftp.realpath(above.path()).await;
            let real = ServerPath::told(real.map_err(fault)?)?;
            known.insert(above.path().to_owned(), real);
        }
        folders.push(known[above.path()].clone());
    }
    Ok(folders)
}

impl Scan {
    /// Finds what is there where the items go, as they are called now.
    async fn look_there(&mut self, target: &Target, stop: &Stop) -> Result<(), Fault> {
        let mut taken = HashSet::new();
        for item in self.levels.first().cloned().unwrap_or_default() {
            let item = &mut self.items[item];
            let name = folded(&item.name, self.has_windows);
            if item.trouble.is_none() && !taken.insert(name) {
                item.there = There::Other;
            }
        }
        let new = vec![None; self.roots.len()];
        for level in self.levels.clone() {
            let is_open = |item: &usize| {
                let Item {
                    parent,
                    root,
                    trouble,
                    there,
                    ..
                } = &self.items[*item];
                let above = parent.map(|parent| &self.items[parent as usize].there);
                trouble.is_none()
                    && *there == There::Nothing
                    && above.is_none_or(|above| matches!(above, There::Folder(_)))
                    && !self.in_place[*root as usize]
            };
            let open: Vec<_> = level.filter(is_open).collect();
            let there = match target {
                Target::Pc(_) => {
                    let paths = open.iter().map(|item| {
                        let way = self.way(*item as u32, &new);
                        self.target.on_pc(way)
                    });
                    let paths: Vec<_> = paths.collect::<Result<_, _>>()?;
                    let stop = stop.clone();
                    let look = move || {
                        let paths = wanted(paths.iter(), &stop);
                        let there = paths.map(|path| Ok(there_on_pc(path?.about())));
                        there.collect::<Result<Vec<_>, Fault>>()
                    };
                    let looked = spawn_blocking(look).await;
                    looked.map_err(|_| Fault::new(FaultCode::IoError))??
                }
                Target::Server(session, _) => {
                    let paths = open.iter().map(|item| {
                        let is_link = self.items[*item].kind == Kind::Link;
                        let path = self.target_on_server(*item as u32, &new)?;
                        Ok((path, is_link))
                    });
                    there_on_server(session, paths).await?
                }
            };
            for (item, there) in open.into_iter().zip(there) {
                let item = &mut self.items[item];
                match there {
                    Ok(there) => item.there = there,
                    // Nobody knows whether the name is free.
                    Err(fault) => item.trouble = Some(Trouble::failed(&fault)),
                }
            }
            // Folders on this PC never become one with others, so it does not
            // matter what is in them.
            if matches!(target, Target::Pc(_)) {
                break;
            }
        }
        Ok(())
    }
}

fn there_on_pc(about: std::io::Result<fs::Metadata>) -> Result<There, Fault> {
    match about {
        // What comes from a server does not go where they lead.
        Ok(about) if about.is_symlink() => Ok(There::Other),
        Ok(about) if about.is_dir() => Ok(There::Folder(None)),
        Ok(_) => Ok(There::File(RemoteStamp::default(), None)),
        // Not when the whole drive is gone, as `ErrorKind::NotFound` says too.
        Err(error) => match error.raw_os_error().map(i32::cast_unsigned) {
            Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => Ok(There::Nothing),
            _ => Err(error.into()),
        },
    }
}

/// What is at these paths. A link stands for itself with `true`, and else for
/// what it leads to.
async fn there_on_server(
    session: &Arc<Session>,
    paths: impl Iterator<Item = Result<(ServerPath, bool), Fault>>,
) -> Result<Vec<Result<There, Fault>>, Fault> {
    let looks = paths.map(|path| {
        let session = session.clone();
        async move {
            let (path, is_link) = path?;
            match there_at(&session, &path, is_link).await {
                Err(fault) if is_about_all(&fault) => Err(fault),
                there => Ok(there),
            }
        }
    });
    answers(session, looks).await
}

/// Fails also when nobody can tell what is there. That does not make it free.
pub(super) async fn there_at(
    session: &Session,
    path: &ServerPath,
    is_link: bool,
) -> Result<There, Fault> {
    let sftp = &session.sftp;
    let there = |told: &FileAttributes, leads: Option<Leads>| {
        let leads = leads.map(Box::new);
        match stat(told).kind {
            EntryKind::Folder => There::Folder(leads),
            _ if is_file(told) => There::File(told.into(), leads),
            _ => There::Other,
        }
    };
    let itself = match sftp.lstat(path).await.map_err(about_name) {
        Err(fault) if fault.code == FaultCode::NotFound => return Ok(There::Nothing),
        itself => itself?.attrs,
    };
    let kind = stat(&itself).kind;
    if kind != EntryKind::Link {
        let junction = match Junctions::of(session).await? {
            Some(junctions) if kind == EntryKind::Folder => junctions.at(session, path).await?,
            _ => None,
        };
        return Ok(there(&itself, junction.map(Leads::Somewhere)));
    }
    if is_link {
        let says = text(sftp.readlink(path).await.map_err(fault)?)?;
        return Ok(There::Link(says.as_bytes().into()));
    }
    let (told, leads) = join!(biased; sftp.stat(path), Leads::of(session, path));
    match told.map_err(fault) {
        // It leads nowhere.
        Err(fault) if fault.code == FaultCode::NotFound => Ok(There::Other),
        told => Ok(there(&told?.attrs, Some(leads?))),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::in_memory::{Slow, hub},
        *,
    };
    use std::{io, time::Duration};
    use tokio::{
        sync::watch,
        time::{Instant, sleep},
    };

    /// So many chosen ones on a server that needs `time` for each, and the
    /// connection that everything goes over.
    async fn plan(
        chosen: usize,
        time: Duration,
    ) -> (impl Future<Output = Result<Scan, Fault>>, Arc<Session>) {
        let path = |n| RemotePath::parse(&format!("sftp://web/srv/{n}"))?.ok();
        let chosen: Vec<_> = (0..chosen).filter_map(path).collect();
        let server = Slow {
            link: time,
            ..Slow::default()
        };
        let (hub, root) = hub(chosen[0].server(), server).await;
        let link = hub.transfer(chosen[0].server()).await.unwrap();
        let session = link.session.clone();
        let sources = Sources::Server(session.clone(), chosen);
        let plan = async move {
            let target = Target::Pc(root.path().into());
            let scan = scan(sources, target, Stop::never()).await;
            drop((hub, link));
            scan
        };
        (plan, session)
    }

    /// No answer for a minute is taken for the end of the connection.
    #[tokio::test(start_paused = true)]
    async fn many_chosen_ones_are_not_too_much_for_a_slow_server() {
        for (chosen, time) in [(5_000, 20), (60, 5_000)] {
            let (plan, _) = plan(chosen, Duration::from_millis(time)).await;
            let found = plan.await.map(|scan| scan.items.len());
            assert_eq!(found, Ok(chosen), "{time} ms");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_folder_on_the_screen_does_not_wait_until_all_chosen_ones_are_known() {
        let (plan, session) = plan(2_000, Duration::from_millis(20)).await;
        let plan = tokio::spawn(plan);
        sleep(Duration::from_secs(10)).await;
        let asked = Instant::now();
        session.sftp.realpath(".").await.unwrap();
        let time = asked.elapsed();
        assert!(!plan.is_finished());
        assert!(time < Duration::from_millis(1_500), "{time:?}");
    }

    #[test]
    fn nothing_more_is_looked_at_after_a_cancel() {
        let (cancel, stopped) = watch::channel(false);
        let entries = (0..5).inspect(|number| {
            if *number == 2 {
                cancel.send_replace(true);
            }
        });

        let looked: Vec<_> = wanted(entries, &Stop::when(stopped)).take(3).collect();

        assert_eq!(looked[..2], [Ok(0), Ok(1)]);
        assert_eq!(looked[2], Err(Fault::new(FaultCode::Cancelled)));
    }

    /// The thread that looks at a slow drive does not hear that nobody waits for
    /// it any more.
    #[tokio::test]
    async fn a_target_on_this_pc_is_not_looked_at_any_more_after_a_cancel() {
        let (plan, _) = plan(3, Duration::ZERO).await;
        let mut scan = plan.await.unwrap();
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("a.txt"), "x").unwrap();
        let (cancel, stopped) = watch::channel(false);
        let stop = Stop::when(stopped);
        let target = Target::Pc(folder.path().into());
        let names = PlannedPath::folder(folder.path()).unwrap();

        assert_eq!(scan.look_there(&target, &stop).await, Ok(()));
        assert_eq!(names_on_pc(&names, &stop), Ok(vec!["a.txt".into()]));
        cancel.send_replace(true);

        let cancelled = Fault::new(FaultCode::Cancelled);
        let looked = scan.look_there(&target, &stop).await;
        assert_eq!(looked, Err(cancelled.clone()));
        assert_eq!(names_on_pc(&names, &stop), Err(cancelled));
    }

    #[test]
    fn a_name_on_this_pc_is_only_free_when_windows_says_so() {
        let not_found = [2, 3].map(io::Error::from_raw_os_error);
        for error in not_found {
            assert_eq!(there_on_pc(Err(error)), Ok(There::Nothing));
        }
        // ERROR_ACCESS_DENIED, and ERROR_BAD_NETPATH.
        for (error, code) in [(5, FaultCode::AccessDenied), (53, FaultCode::NotFound)] {
            let there = there_on_pc(Err(io::Error::from_raw_os_error(error)));
            assert_eq!(there.unwrap_err().code, code, "{error}");
        }
    }
}
