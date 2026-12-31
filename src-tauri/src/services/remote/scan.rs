//! What a copy is about: everything in the chosen folders, and what is there
//! already where it should go. Looking changes nothing.
use super::{
    logins::Session,
    paths::{ServerPath, is_leaf},
    replace::RemoteStamp,
    sftp::{MOST, Opened, all_names, fault, is_about_all, room, stat},
    windows::Junctions,
};
use crate::{
    domain::{
        EntryKind, Fault, FaultCode,
        operations::{ItemStatus, validate_leaf_name},
        remote::RemotePath,
    },
    platform::worker::{RemoteRow, RemoteStat, show_name, verbatim},
};
use russh_sftp::protocol::FileAttributes;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs, iter, mem,
    ops::Range,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    join,
    sync::{Semaphore, watch},
    task::{JoinSet, spawn_blocking},
    try_join,
};

/// How many folders of a server are read at once, and how many times at once
/// each of them is asked for names.
const FOLDERS: usize = 16;
const ASKS: usize = 4;
/// How many links of a folder are followed at once.
const LINKS: usize = 32;
/// How many names are looked for at once.
const LOOKS: usize = 256;

/// A folder or something in one.
#[derive(Clone, Debug)]
pub(super) enum Place {
    Pc(PathBuf),
    Server(RemotePath),
}

impl Place {
    /// What is under this one, for the disk. Windows takes these names as they
    /// are, also long ones.
    pub(super) fn on_pc<'a>(
        &self,
        names: impl Iterator<Item = &'a [u8]>,
    ) -> Result<PathBuf, Fault> {
        let Self::Pc(path) = self else {
            return Err(Fault::new(FaultCode::InvalidRequest));
        };
        let mut path = plain(path);
        for name in names {
            // It would be somewhere else.
            if !is_leaf(name) || name.iter().any(|byte| matches!(byte, b'\\' | b':')) {
                return Err(Fault::new(FaultCode::NameNotAllowed));
            }
            path.push(&*String::from_utf8_lossy(name));
        }
        Ok(path)
    }

    /// What is under this one, for its server.
    pub(super) fn on_server<'a>(
        &self,
        mut names: impl Iterator<Item = &'a [u8]>,
    ) -> Result<ServerPath, Fault> {
        let Self::Server(path) = self else {
            return Err(Fault::new(FaultCode::InvalidRequest));
        };
        names.try_fold(ServerPath::from(path), |path, name| path.inside(name))
    }

    /// What is under this one, for people.
    pub(super) fn show<'a>(&self, names: impl Iterator<Item = &'a [u8]>) -> String {
        let names = names.map(|name| show_name(name).0);
        match self {
            Self::Pc(path) => {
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

fn plain(path: &Path) -> PathBuf {
    verbatim(path).map_or_else(|| path.to_owned(), |path| OsString::from_wide(&path).into())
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum There {
    Nothing,
    /// Also at the end of a link.
    File(RemoteStamp),
    /// Also at the end of a link.
    Folder,
    /// As such, when a link should go there. Otherwise one that leads nowhere.
    Link,
    /// It is no file, or another chosen item that goes there too.
    Other,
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
    pub(super) size: u64,
    pub(super) mode: u32,
    pub(super) trouble: Option<Trouble>,
    pub(super) there: There,
}

/// Everything that is to be copied, without what is in the folders that cannot
/// be.
#[derive(Debug)]
pub(super) struct Scan {
    /// Where the chosen ones are.
    pub(super) roots: Vec<Place>,
    /// The folder that they go to.
    pub(super) target: Place,
    /// Whether the names in it are those of Windows.
    pub(super) has_windows: bool,
    pub(super) items: Vec<Item>,
    /// The chosen ones, then all that is directly in them, and so on.
    pub(super) levels: Vec<Range<usize>>,
    /// The chosen ones that are in the target folder already.
    pub(super) in_place: Vec<bool>,
}

impl Scan {
    /// The names from the chosen one down to an item.
    fn names(&self, item: u32) -> impl Iterator<Item = &[u8]> {
        let above = |item: &u32| self.items[*item as usize].parent;
        let way: Vec<_> = iter::successors(Some(item), above).collect();
        let names = way.into_iter().rev();
        names.map(|item| &*self.items[item as usize].name)
    }

    fn root(&self, item: u32) -> &Place {
        &self.roots[self.items[item as usize].root as usize]
    }

    pub(super) fn source_on_pc(&self, item: u32) -> Result<PathBuf, Fault> {
        self.root(item).on_pc(self.names(item).skip(1))
    }

    pub(super) fn source_on_server(&self, item: u32) -> Result<ServerPath, Fault> {
        self.root(item).on_server(self.names(item).skip(1))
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
    size: u64,
    mode: u32,
    trouble: Option<Trouble>,
}

impl Found {
    fn no_good(name: Box<[u8]>, trouble: Trouble) -> Self {
        Self {
            name,
            kind: Kind::File,
            size: 0,
            mode: 0,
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

fn is_stopped(stop: &watch::Receiver<bool>) -> Result<(), Fault> {
    if *stop.borrow() {
        return Err(Fault::new(FaultCode::Cancelled));
    }
    Ok(())
}

/// Looks at files and folders of this PC that are to be sent to a server.
fn walk_pc(
    sources: &[PathBuf],
    has_windows: bool,
    stop: &watch::Receiver<bool>,
) -> Result<Tree, Fault> {
    let mut tree = Tree::new();
    let mut folders = Vec::new();
    for source in sources {
        let invalid = || Fault::new(FaultCode::InvalidPath);
        let name = source.file_name().ok_or_else(invalid)?;
        let path = plain(source);
        let about = fs::symlink_metadata(&path);
        // Two that are chosen can have one name. That is a conflict, and it can
        // be solved.
        let found = on_pc(name.to_owned(), about, &mut Rules::new(has_windows));
        let is_folder = found.kind == Kind::Folder;
        let number = tree.push(None, found)?;
        if is_folder {
            folders.push((number, path));
        }
    }
    tree.end_level();
    while !folders.is_empty() {
        for (number, path) in mem::take(&mut folders) {
            is_stopped(stop)?;
            let mut rules = Rules::new(has_windows);
            let mut read = || -> Result<_, Fault> {
                let mut inside = Vec::new();
                for entry in fs::read_dir(&path)? {
                    let entry = entry?;
                    inside.push(on_pc(entry.file_name(), entry.metadata(), &mut rules));
                    if inside.len() > MOST {
                        return Err(Fault::new(FaultCode::ResourceLimit));
                    }
                }
                Ok(inside)
            };
            let inside = match read() {
                Ok(inside) => inside,
                Err(fault) if fault.code == FaultCode::ResourceLimit => return Err(fault),
                Err(fault) => {
                    tree.fail(number, &fault);
                    continue;
                }
            };
            for found in inside {
                let path = (found.kind == Kind::Folder)
                    .then(|| path.join(&*String::from_utf8_lossy(&found.name)));
                let number = tree.push(Some(number), found)?;
                folders.extend(path.map(|path| (number, path)));
            }
        }
        tree.end_level();
    }
    Ok(tree)
}

/// Links are not followed, as with copies on this PC.
fn on_pc(name: OsString, about: std::io::Result<fs::Metadata>, rules: &mut Rules) -> Found {
    let shown = name.to_string_lossy();
    let bytes = shown.as_bytes().into();
    if name.to_str().is_none() {
        return Found::no_good(bytes, Trouble::skipped(FaultCode::NameNotAllowed));
    }
    let about = match about {
        Ok(about) => about,
        Err(error) => return Found::no_good(bytes, Trouble::failed(&error.into())),
    };
    if about.is_symlink() {
        return Found::no_good(bytes, Trouble::skipped(FaultCode::LinkSkipped));
    }
    let trouble = rules.check(&bytes);
    if let Some(trouble) = trouble {
        return Found::no_good(bytes, trouble);
    }
    let (kind, size) = match about.is_dir() {
        true => (Kind::Folder, 0),
        false => (Kind::File, about.len()),
    };
    Found {
        name: bytes,
        kind,
        size,
        mode: 0,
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

/// A folder on a server that is to be read.
struct Folder {
    item: u32,
    is_chosen: bool,
    path: ServerPath,
    /// Only when links are followed.
    way: Option<Arc<Way>>,
}

/// Looks at files and folders of a server that are to be copied. With `follow`
/// it goes where the links lead. On a server with Windows it only goes into the
/// folders themselves, as nobody can see there what leads back.
async fn walk_server(
    session: &Arc<Session>,
    sources: &[RemotePath],
    has_windows: bool,
    follow: bool,
) -> Result<Tree, Fault> {
    let junctions = Junctions::of(session).await?;
    let rules = || Rules {
        from_windows: session.has_windows,
        ..Rules::new(has_windows)
    };
    let room = room();
    let mut tree = Tree::new();
    let mut folders = Vec::new();
    let mut asked = JoinSet::new();
    for (number, source) in sources.iter().enumerate() {
        let invalid = || Fault::new(FaultCode::InvalidRequest);
        let name = source.name().ok_or_else(invalid)?.as_bytes().into();
        let trouble = rules().check(source.name().unwrap_or_default().as_bytes());
        let (session, path) = (session.clone(), source.into());
        let look = look_at(session, path, follow.then_some(None));
        asked.spawn(async move {
            match trouble {
                Some(trouble) => (number, name, Ok(Err(trouble))),
                None => (number, name, look.await),
            }
        });
    }
    let mut chosen = HashMap::new();
    while let Some(looked) = asked.join_next().await {
        let (number, name, looked) = looked.map_err(|_| Fault::new(FaultCode::IoError))?;
        chosen.insert(number, (name, looked?));
    }
    for (number, source) in sources.iter().enumerate() {
        let Some((name, looked)) = chosen.remove(&number) else {
            continue;
        };
        add(
            &mut tree,
            &mut folders,
            Above::Nothing(source),
            name,
            looked,
        )?;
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
    Ok(tree)
}

/// What something on a server is, or why it is not copied.
type Looked = Result<(Kind, RemoteStat, Option<Arc<Way>>), Trouble>;

/// Where something on a server was found.
enum Above<'a> {
    /// It is a chosen one.
    Nothing(&'a RemotePath),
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
    let (kind, stat, way) = match looked {
        Ok(looked) => looked,
        Err(trouble) => return tree.push(parent, Found::no_good(name, trouble)).map(drop),
    };
    let path = match (&above, kind) {
        (_, Kind::File | Kind::Link) => None,
        (Above::Nothing(source), Kind::Folder) => Some(ServerPath::from(*source)),
        (Above::Folder(folder), Kind::Folder) => Some(folder.path.inside(&name)?),
    };
    let item = tree.push(
        parent,
        Found {
            name,
            kind,
            size: match kind {
                Kind::File => stat.size.unwrap_or_default(),
                Kind::Folder | Kind::Link => 0,
            },
            mode: stat.mode,
            trouble: None,
        },
    )?;
    folders.extend(path.map(|path| Folder {
        item,
        is_chosen: parent.is_none(),
        path,
        way,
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
            Some(junctions) if !folder.is_chosen => junctions.is_one(session, &folder.path).await,
            _ => Ok(false),
        }
    };
    let opened = Opened::folder(session.clone(), &folder.path);
    let (opened, is_junction) = join!(biased; opened, is_junction);
    if is_junction? {
        return Err(Fault::new(FaultCode::LinkSkipped));
    }
    let (mut rows, taken) = all_names(opened?, ASKS, room).await?;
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
                EntryKind::Folder => {
                    let way = folder.way.as_ref().map(|way| {
                        let (real, before) = (way.real.inside(&name), way.before.clone());
                        real.map(|real| Arc::new(Way { real, before }))
                    });
                    let way = way.transpose();
                    way.map(|way| (Kind::Folder, stat, way))
                        .map_err(|fault| Trouble::skipped(fault.code))
                }
                EntryKind::Link if folder.way.is_none() => Ok((Kind::Link, stat, None)),
                // Told again below.
                EntryKind::Link | EntryKind::Unknown => {
                    unclear.push((inside.len(), path));
                    Err(Trouble::skipped(FaultCode::SpecialFile))
                }
            },
        };
        inside.push((name.into(), looked));
    }
    let mut unclear = unclear.into_iter();
    let mut asked = JoinSet::new();
    loop {
        while asked.len() < LINKS
            && let Some((place, path)) = unclear.next()
        {
            let look = look_at(session.clone(), path, folder.way.clone().map(Some));
            asked.spawn(async move { (place, look.await) });
        }
        let Some(looked) = asked.join_next().await else {
            return Ok(inside);
        };
        let (place, looked) = looked.map_err(|_| Fault::new(FaultCode::IoError))?;
        inside[place].1 = match looked? {
            Ok((Kind::Folder, ..)) if junctions.is_some() => {
                Err(Trouble::skipped(FaultCode::LinkSkipped))
            }
            looked => looked,
        };
    }
}

/// Finds out what is at `path`. With `follow` it is what a link leads to, and
/// that is not somewhere on the way there.
async fn look_at(
    session: Arc<Session>,
    path: ServerPath,
    follow: Option<Option<Arc<Way>>>,
) -> Result<Looked, Fault> {
    let sftp = &session.sftp;
    let trouble = |fault: Fault| match is_about_all(&fault) {
        true => Err(fault),
        false => Ok(Err(Trouble::failed(&fault))),
    };
    let Some(before) = follow else {
        let told = match sftp.lstat(&path).await {
            Ok(told) => stat(&told.attrs),
            Err(error) => return trouble(fault(error)),
        };
        return Ok(match told.kind {
            EntryKind::Folder => Ok((Kind::Folder, told, None)),
            EntryKind::Link => Ok((Kind::Link, told, None)),
            _ => file(told),
        });
    };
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
    if let Some(way) = &before
        && way.comes_back_from(&real)
    {
        return Ok(Err(Trouble::skipped(FaultCode::LinkLoop)));
    }
    Ok(Ok((
        Kind::Folder,
        told,
        Some(Arc::new(Way { real, before })),
    )))
}

/// Whoever opens a pipe waits for somebody else, so only files are.
fn file(told: RemoteStat) -> Looked {
    // Some servers do not tell what it is.
    if told.kind == EntryKind::File || told.mode & 0o170_000 == 0 {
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

pub(super) async fn scan(
    sources: Sources,
    target: Target,
    stop: watch::Receiver<bool>,
) -> Result<Scan, Fault> {
    let (place, has_windows) = match &target {
        Target::Pc(path) => (Place::Pc(path.clone()), true),
        Target::Server(session, path) => (Place::Server(path.clone()), session.has_windows),
    };
    let (roots, tree, in_place) = match sources {
        Sources::Pc(paths) => {
            target.real().await?;
            let in_place = vec![false; paths.len()];
            let roots = paths.iter().cloned().map(Place::Pc).collect();
            let walk = spawn_blocking(move || walk_pc(&paths, has_windows, &stop)).await;
            let tree = walk.map_err(|_| Fault::new(FaultCode::IoError))??;
            (roots, tree, in_place)
        }
        Sources::Server(session, paths) => {
            let stays = matches!(&target, Target::Server(to, _) if Arc::ptr_eq(to, &session));
            let in_place = async {
                let Some(real) = target.real().await?.filter(|_| stays) else {
                    return Ok(vec![false; paths.len()]);
                };
                let lies = find_itself(&session, &paths, &real).await?;
                if lies.contains(&Lies::Around) {
                    return Err(Fault::new(FaultCode::IntoItself));
                }
                Ok(lies.iter().map(|it| *it == Lies::Inside).collect())
            };
            let walk = walk_server(&session, &paths, has_windows, !stays);
            let (in_place, tree) = try_join!(in_place, walk)?;
            (
                paths.into_iter().map(Place::Server).collect(),
                tree,
                in_place,
            )
        }
    };
    let mut scan = Scan {
        roots,
        target: place,
        has_windows,
        items: tree.items,
        levels: tree.levels,
        in_place,
    };
    scan.look_there(&target).await?;
    Ok(scan)
}

impl Target {
    /// The folder without links, as its server tells it. `None` for one on this
    /// PC, which is there then.
    async fn real(&self) -> Result<Option<ServerPath>, Fault> {
        let missing = || Fault::new(FaultCode::NotFound);
        match self {
            Self::Pc(path) => {
                let path = plain(path);
                let about = spawn_blocking(move || fs::metadata(path)).await;
                let about = about.map_err(|_| Fault::new(FaultCode::IoError))??;
                about.is_dir().then_some(None).ok_or_else(missing)
            }
            Self::Server(session, path) => real_folder(session, path).await.map(Some),
        }
    }
}

/// The folder at `path` without links. Nothing goes to something else.
pub(super) async fn real_folder(session: &Session, path: &RemotePath) -> Result<ServerPath, Fault> {
    let sftp = &session.sftp;
    let (told, real) = join!(biased; sftp.stat(path.path()), sftp.realpath(path.path()));
    if stat(&told.map_err(fault)?.attrs).kind != EntryKind::Folder {
        return Err(Fault::new(FaultCode::NotFound));
    }
    ServerPath::told(real.map_err(fault)?)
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

/// How the chosen ones lie to the real folder `target` on their server.
pub(super) async fn find_itself(
    session: &Session,
    sources: &[RemotePath],
    target: &ServerPath,
) -> Result<Vec<Lies>, Fault> {
    let above = real_folders(session, sources).await?;
    let lies = sources.iter().zip(above).map(|(source, above)| {
        let fold = |path: &[u8]| folded(path, session.has_windows);
        let target = fold(target);
        let itself = above.inside(source.name().unwrap_or_default())?;
        Ok(if is_in(&target, &fold(&itself)) {
            Lies::Around
        } else if fold(&above) == target {
            Lies::Inside
        } else {
            Lies::Elsewhere
        })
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
    async fn look_there(&mut self, target: &Target) -> Result<(), Fault> {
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
                let above = parent.map(|parent| self.items[parent as usize].there);
                trouble.is_none()
                    && *there == There::Nothing
                    && above.is_none_or(|above| above == There::Folder)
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
                    let look = move || paths.iter().map(|path| there_on_pc(path)).collect();
                    let looked = spawn_blocking(look).await;
                    looked.map_err(|_| Fault::new(FaultCode::IoError))?
                }
                Target::Server(session, _) => {
                    let paths = open.iter().map(|item| {
                        let way = self.way(*item as u32, &new);
                        let is_link = self.items[*item].kind == Kind::Link;
                        self.target.on_server(way).map(|path| (path, is_link))
                    });
                    there_on_server(session, paths).await?
                }
            };
            for (item, there) in open.into_iter().zip::<Vec<_>>(there) {
                self.items[item].there = there;
            }
        }
        Ok(())
    }
}

fn there_on_pc(path: &Path) -> There {
    match fs::symlink_metadata(path) {
        // What comes from a server does not go where they lead.
        Ok(about) if about.is_symlink() => There::Other,
        Ok(about) if about.is_dir() => There::Folder,
        Ok(about) => There::File(RemoteStamp {
            size: about.len(),
            mtime: 0,
        }),
        // Whatever is wrong shows when something is written there.
        Err(_) => There::Nothing,
    }
}

/// What is at these paths. A link stands for itself with `true`, and else for
/// what it leads to.
async fn there_on_server(
    session: &Arc<Session>,
    paths: impl Iterator<Item = Result<(ServerPath, bool), Fault>>,
) -> Result<Vec<There>, Fault> {
    let mut paths = paths.enumerate();
    let (mut asked, mut there) = (JoinSet::new(), Vec::new());
    loop {
        while asked.len() < LOOKS
            && let Some((place, path)) = paths.next()
        {
            let (path, is_link) = path?;
            there.push(There::Nothing);
            let session = session.clone();
            asked.spawn(async move { (place, there_at(&session, &path, is_link).await) });
        }
        let Some(looked) = asked.join_next().await else {
            return Ok(there);
        };
        let (place, looked) = looked.map_err(|_| Fault::new(FaultCode::IoError))?;
        there[place] = looked?;
    }
}

pub(super) async fn there_at(
    session: &Session,
    path: &ServerPath,
    is_link: bool,
) -> Result<There, Fault> {
    let there = |told: &FileAttributes| match stat(told).kind {
        EntryKind::Folder => There::Folder,
        EntryKind::Link => There::Link,
        EntryKind::File => There::File(told.into()),
        EntryKind::Unknown if told.permissions.unwrap_or_default() & 0o170_000 == 0 => {
            There::File(told.into())
        }
        EntryKind::Unknown => There::Other,
    };
    let found = match session.sftp.lstat(path).await {
        Ok(told) => there(&told.attrs),
        Err(error) => match fault(error) {
            fault if is_about_all(&fault) => return Err(fault),
            _ => return Ok(There::Nothing),
        },
    };
    if found != There::Link || is_link {
        return Ok(found);
    }
    match session.sftp.stat(path).await {
        Ok(told) => Ok(there(&told.attrs)),
        Err(error) => match fault(error) {
            fault if is_about_all(&fault) => Err(fault),
            _ => Ok(There::Link),
        },
    }
}
