//! Manages files on servers: makes new ones, gives them other names, places and
//! permissions, and removes them for good.
use super::{
    RemoteHub,
    changes::{self, WriteError},
    jobs::{About, Items, NewJob, RemoteJobs, Work},
    links::{self, Crew, Host, Links, Route},
    logins::Session,
    modes::{Change, Permissions},
    names::{Places, put_at, refusal},
    paths::{ServerPath, show_all},
    removal::{Removal, Removed},
    scan::{
        Leads, Lies, RealFolder, find_itself, folded, folders_of, is_in, name_refusal,
        real_folders, says,
    },
    sftp::{Opened, STATVFS, all_names, fault, is_about_all, room, stat},
    turns::Stop,
    watched::{Watched, changed},
    windows::{HiddenHome, Known},
};
use crate::{
    domain::{
        EntryKind, Fault, FaultCode,
        operations::ItemStatus,
        remote::{RemotePath, ServerName, drive},
    },
    platform::worker::{RemoteRow, RemoteStat, show_name},
    services::copy_jobs::JobKind,
};
use serde::Deserialize;
use std::{collections::HashMap, sync::Arc, time::Duration, vec};
use tokio::{
    join, select,
    sync::{OwnedSemaphorePermit, Semaphore},
    time::Instant,
};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NewKind {
    File,
    Folder,
}

/// The permissions that are given and those that are taken away. All others
/// stay as they are at each file.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ModeChange {
    pub set: u32,
    pub clear: u32,
}

impl ModeChange {
    fn has_sense(self) -> bool {
        let all = self.set | self.clear;
        all != 0 && all & !0o777 == 0 && self.set & self.clear == 0
    }

    fn of(self, mode: u32) -> u32 {
        mode & 0o7_777 & !self.clear | self.set
    }
}

/// Files and folders that somebody has selected.
pub struct Selected {
    pub paths: Vec<RemotePath>,
    /// What each of them was on the screen, if that is known. A link is one
    /// there wherever it leads. Nothing is done with what is something else by
    /// now.
    pub kinds: Option<Vec<EntryKind>>,
}

impl From<Vec<RemotePath>> for Selected {
    fn from(paths: Vec<RemotePath>) -> Self {
        Self { paths, kinds: None }
    }
}

#[derive(Clone)]
pub struct RemoteFiles {
    hub: RemoteHub,
    jobs: RemoteJobs,
}

impl RemoteFiles {
    pub fn new(hub: RemoteHub, jobs: RemoteJobs) -> Self {
        Self { hub, jobs }
    }

    /// Makes an empty file or folder, unless something has the name.
    pub async fn create(
        &self,
        folder: &RemotePath,
        name: &str,
        kind: NewKind,
    ) -> Result<RemotePath, Fault> {
        let new = named(folder, name)?;
        let path = ServerPath::from(&new);
        let make = |session: Arc<Session>| async move {
            can_stand_for(&session, name.as_bytes())?;
            let never = Stop::never();
            let made = match kind {
                NewKind::Folder => changes::make_folder(&session, &path, None, &never).await,
                NewKind::File => {
                    match changes::make_file(&session, &path, None, &never).await {
                        // Some servers only store it then.
                        Ok(file) => file.close().await.map_err(WriteError::unclear),
                        Err(error) => Err(error),
                    }
                }
            };
            match made {
                Ok(()) => Ok(()),
                Err(error) => Err(refusal(&session, &path, error).await),
            }
        };
        self.hub.once(folder.server(), make).await?;
        Ok(new)
    }

    /// Gives something in a folder another name, unless something has it.
    pub async fn rename(
        &self,
        folder: &RemotePath,
        old: &str,
        new: &str,
    ) -> Result<RemotePath, Fault> {
        let (from, to) = (folder.join(old)?, named(folder, new)?);
        if from != to {
            let rename = |session: Arc<Session>| async move {
                for name in [old, new] {
                    can_stand_for(&session, name.as_bytes())?;
                }
                // It waits for jobs that write to one of these names. The path of the
                // folder can lead to another one after that.
                let folder = RealFolder::at(&session, folder).await?;
                let [from, to] = [old, new].map(|name| folder.path.inside(name.as_bytes()));
                let places = Places::one(&Arc::new(folder.watched()));
                put_at(&session, &from?, &to?, places, &Stop::never()).await
            };
            self.hub.once(folder.server(), rename).await?;
        }
        Ok(to)
    }

    /// Moves files and folders into another folder of their server. Those whose
    /// name is taken there stay where they are.
    pub async fn move_into(
        &self,
        id: String,
        sources: Vec<RemotePath>,
        target: RemotePath,
    ) -> Result<(), Fault> {
        let asked = self.jobs.ask(&id)?;
        asked.wait(self.begin_to_move(id, sources, target)).await
    }

    async fn begin_to_move(
        &self,
        id: String,
        sources: Vec<RemotePath>,
        target: RemotePath,
    ) -> Result<(), Fault> {
        let server = one_server(&sources)?;
        if target.server() != server || sources.iter().any(|source| source.name().is_none()) {
            return Err(invalid());
        }
        let mut links = Links::to_work(&self.hub, &Route::only(Host::new(server))).await?;
        let session = links.to()?.clone();
        // Nothing goes over a link that somebody could change meanwhile.
        let find = async {
            let real = RealFolder::at(&session, &target).await?;
            let lies = find_itself(&session, &sources, &real.path).await?;
            let paths = lies.iter().map(|(path, _)| path);
            let folders = folders_of(&session, paths, Watched::chosen).await?;
            Ok((real, lies, folders))
        };
        let (real, lies, folders) = links.answer(&self.hub, find).await?;
        let target = Some(target);
        let paths = sources;
        let (_, work) = self.begin(id, JobKind::ServerMove, Chosen { paths, target })?;
        let crew = Crew::new(links, work.stop());
        tokio::spawn(async move {
            let failure = move_all(crew, lies, folders, &real, &work).await.err();
            work.end(failure);
        });
        Ok(())
    }

    /// Removes files and folders for good, with everything in them. Of a link
    /// it is only the link.
    pub async fn delete(&self, id: String, items: impl Into<Selected>) -> Result<(), Fault> {
        let asked = self.jobs.ask(&id)?;
        asked.wait(self.begin_to_delete(id, items.into())).await
    }

    async fn begin_to_delete(&self, id: String, items: Selected) -> Result<(), Fault> {
        let protected = || Fault::new(FaultCode::ProtectedFolder);
        let paths = &items.paths;
        let server = one_server(paths)?;
        let is_top = |path: &RemotePath| {
            let itself = path.path().as_bytes();
            path.name().is_none() || drive(itself) == Some(itself)
        };
        if paths.iter().any(is_top) {
            return Err(protected());
        }
        let mut links = Links::to_work(&self.hub, &Route::only(Host::new(server))).await?;
        let session = links.to()?.clone();
        let find = async {
            let home = session.sftp.realpath(".").await.map_err(fault)?;
            let home = ServerPath::told(home)?;
            let above = real_folders(&session, paths).await?;
            let real = all_inside(&above, paths)?;
            // Without the home folder nobody may be able to log in any more. Not
            // every server says that it takes upper and lower case for the same.
            let fold = |path: &ServerPath| folded(path, true);
            if real.iter().any(|path| is_in(&fold(&home), &fold(path))) {
                return Err(protected());
            }
            // The home folder has another path too when a junction is on the way
            // to it or to the chosen ones.
            let folders = above.iter().chain([&home]);
            let Some(known) = Known::for_good(&session, folders, &home).await? else {
                return Ok((real, None));
            };
            let is_hidden = known.may_have_some();
            let home = is_hidden.then(|| Arc::new(HiddenHome(home)));
            Ok((real, Some(Windows { known, home })))
        };
        let (real, windows) = links.answer(&self.hub, find).await?;
        let task = Task::Remove(windows);
        self.walk(id, JobKind::ServerDelete, items, real, task, links)
    }

    /// Changes the permissions, with `recursive` also of everything in the
    /// folders. A link that was chosen stands for what it leads to, and the
    /// others are left out.
    pub async fn set_mode(
        &self,
        id: String,
        items: impl Into<Selected>,
        change: ModeChange,
        recursive: bool,
    ) -> Result<(), Fault> {
        let asked = self.jobs.ask(&id)?;
        let task = Task::SetMode { change, recursive };
        asked
            .wait(self.begin_to_set_mode(id, items.into(), task))
            .await
    }

    async fn begin_to_set_mode(
        &self,
        id: String,
        items: Selected,
        task: Task,
    ) -> Result<(), Fault> {
        if matches!(&task, Task::SetMode { change, .. } if !change.has_sense()) {
            return Err(invalid());
        }
        let paths = &items.paths;
        let route = Route::only(Host::new(one_server(paths)?));
        let mut links = Links::to_work(&self.hub, &route).await?;
        let session = links.to()?.clone();
        if session.has_windows {
            // It has other ones, and only makes files read-only by these.
            return Err(Fault::new(FaultCode::UnsupportedProvider));
        }
        let find = async { all_inside(&real_folders(&session, paths).await?, paths) };
        let real = links.answer(&self.hub, find).await?;
        self.walk(id, JobKind::ServerMode, items, real, task, links)
    }

    fn begin(
        &self,
        id: String,
        kind: JobKind,
        chosen: Chosen,
    ) -> Result<(Arc<Chosen>, Work), Fault> {
        let new = NewJob {
            id,
            kind,
            server: one_server(&chosen.paths)?.clone(),
            roots: chosen.paths.len(),
            bytes: 0,
        };
        let chosen = Arc::new(chosen);
        let work = self.jobs.begin(new, chosen.clone())?;
        Ok((chosen, work))
    }

    fn walk(
        &self,
        id: String,
        kind: JobKind,
        items: Selected,
        real: Vec<ServerPath>,
        task: Task,
        links: Links,
    ) -> Result<(), Fault> {
        let session = links.to()?.clone();
        let (target, Selected { paths, kinds }) = (None, items);
        if kinds
            .as_ref()
            .is_some_and(|kinds| kinds.len() != paths.len())
        {
            return Err(invalid());
        }
        let (chosen, work) = self.begin(id, kind, Chosen { paths, target })?;
        let crew = Crew::new(links, work.stop());
        tokio::spawn(async move {
            let steps = (0..chosen.paths.len() as u32).rev().map(Step::Look);
            let walk = Walk {
                crew,
                session,
                steps: steps.collect(),
                chosen,
                kinds,
                real,
                task,
                work: &work,
                above: HashMap::new(),
                folders: HashMap::new(),
                changed: HashMap::new(),
                count: 0,
                room: room(),
            };
            let failure = walk.run().await.err();
            work.end(failure);
        });
        Ok(())
    }
}

fn invalid() -> Fault {
    Fault::new(FaultCode::InvalidRequest)
}

/// The server that all of the paths are on.
fn one_server(paths: &[RemotePath]) -> Result<&ServerName, Fault> {
    let server = paths.first().ok_or_else(invalid)?.server();
    let is_one = paths.iter().all(|path| path.server() == server);
    is_one.then_some(server).ok_or_else(invalid)
}

/// The paths of these in the folders that they are in, one of those for each.
fn all_inside(folders: &[ServerPath], paths: &[RemotePath]) -> Result<Vec<ServerPath>, Fault> {
    let names = paths.iter().map(|path| path.name().unwrap_or_default());
    let all = folders.iter().zip(names);
    all.map(|(folder, name)| folder.inside(name)).collect()
}

/// The path for something new in a folder.
fn named(folder: &RemotePath, name: &str) -> Result<RemotePath, Fault> {
    let not_allowed = || Fault::new(FaultCode::NameNotAllowed);
    if let Some(code) = name_refusal(name.as_bytes(), folder.has_drive()) {
        return Err(Fault::new(code));
    }
    // Nothing could be done with such a name in the list.
    if name.contains(char::is_control) {
        return Err(not_allowed());
    }
    folder.join(name).map_err(|_| not_allowed())
}

/// Windows takes some names for others: `a.txt.` for `a.txt`. What has such a
/// name cannot be reached by it.
fn can_stand_for(session: &Session, name: &[u8]) -> Result<(), Fault> {
    let refusal = name_refusal(name, true).filter(|_| session.has_windows);
    refusal.map_or(Ok(()), |code| Err(Fault::new(code)))
}

/// What a job is about.
struct Chosen {
    paths: Vec<RemotePath>,
    /// The folder that they are moved to.
    target: Option<RemotePath>,
}

impl Chosen {
    fn new_path(&self, item: u32) -> Option<RemotePath> {
        let name = self.paths[item as usize].name()?;
        self.target.as_ref()?.join(name).ok()
    }
}

impl Items for Chosen {
    fn count(&self) -> usize {
        self.paths.len()
    }

    fn source(&self, item: u32) -> String {
        self.paths[item as usize].to_string()
    }

    fn destination(&self, item: u32) -> Option<String> {
        Some(self.new_path(item)?.to_string())
    }
}

/// Moves the chosen ones, each with its own path, out of their `folders` into
/// the folder `target`.
async fn move_all(
    mut crew: Crew<u32, (), WriteError>,
    lies: Vec<(ServerPath, Lies)>,
    folders: HashMap<ServerPath, Arc<Watched>>,
    target: &RealFolder,
    work: &Work,
) -> Result<(), Fault> {
    let (session, stop) = (crew.links.to()?.clone(), work.stop());
    let place = Arc::new(target.watched());
    let mut items = (0..).zip(lies);
    let tell = |item, status, reason| {
        work.record(About::Item(item), status, reason);
        work.root_done();
    };
    loop {
        while crew.has_room(links::Work::Change)
            && let Some((item, (from, lies))) = items.next()
        {
            match lies {
                Lies::Inside => tell(item, ItemStatus::Skipped, Some(FaultCode::SameFile)),
                Lies::Around => tell(item, ItemStatus::Failed, Some(FaultCode::IntoItself)),
                Lies::Elsewhere => {
                    let (session, stop) = (session.clone(), stop.clone());
                    let to = target.path.inside(from.name());
                    let places = Places::both(folders[&from.above()].clone(), place.clone());
                    crew.begin(links::Work::Change, item, async move {
                        can_stand_for(&session, from.name())?;
                        let to = to?;
                        let moved = put_at(&session, &from, &to, places, &stop).await;
                        let Err(error) = moved else {
                            return moved;
                        };
                        let is_refused =
                            !error.is_unclear() && error.fault.code == FaultCode::IoError;
                        match is_refused && are_on_other_disks(&session, &from, &to).await {
                            true => Err(Fault::new(FaultCode::OtherDisk).into()),
                            false => Err(error),
                        }
                    });
                }
            }
        }
        let Some((item, moved)) = crew.next().await else {
            return crew.end();
        };
        let Err(error) = moved else {
            tell(item, ItemStatus::Changed, None);
            continue;
        };
        let (is_unclear, fault) = (error.is_unclear(), error.fault);
        crew.failed(&fault);
        match is_unclear {
            true => work.record(About::Item(item), ItemStatus::Unknown, Some(fault.code)),
            // Nobody wants it any more, and it is where it was.
            false if crew.is_given_up(&fault) => continue,
            false => work.record(About::Item(item), ItemStatus::Failed, Some(fault.code)),
        };
        if !is_unclear {
            work.root_done();
        }
    }
}

/// Whether the folders of two paths are on different disks, if the server tells
/// it. It does not say that this is why it refuses to move something.
async fn are_on_other_disks(session: &Session, one: &ServerPath, other: &ServerPath) -> bool {
    if !session.extensions.contains_key(STATVFS) {
        return false;
    }
    let (one, other) = (one.above(), other.above());
    let disks = join!(session.sftp.statvfs(&one), session.sftp.statvfs(&other));
    matches!(disks, (Ok(one), Ok(other)) if one.fs_id != other.fs_id)
}

// ------------------------------------------------- everything in the folders

/// As many entries of a folder for each step at once get ready together.
const READY: usize = 8;

/// Larger files count as large when they are removed.
const LARGE: u64 = 64 << 20;

/// What was told longer ago than this does not say any more that there is nothing
/// to do.
const FRESH: Duration = Duration::from_secs(5);

/// What is done with each file, and with each folder after everything in it.
enum Task {
    Remove(Option<Windows>),
    SetMode { change: ModeChange, recursive: bool },
}

/// What has to be known to remove something on a server with Windows.
struct Windows {
    /// The junctions on the way to the chosen ones.
    known: Known,
    home: Option<Arc<HiddenHome>>,
}

/// A way through chosen files and folders.
struct Walk<'a> {
    crew: Crew<Step, Answer, WriteError>,
    session: Arc<Session>,
    chosen: Arc<Chosen>,
    /// See `Selected`.
    kinds: Option<Vec<EntryKind>>,
    /// The paths of the chosen ones, without links above them.
    real: Vec<ServerPath>,
    task: Task,
    work: &'a Work,
    /// What is to be done. The last goes first, so that a folder is done before
    /// the next one is read.
    steps: Vec<Step>,
    /// The folders that the chosen ones are in.
    above: HashMap<ServerPath, Arc<Watched>>,
    /// The folders that are not done yet, by their numbers.
    folders: HashMap<u32, Folder>,
    count: u32,
    /// The chosen ones that have got other permissions, or have something in them
    /// that has.
    changed: HashMap<u32, Change>,
    /// For the names in all of them.
    room: Arc<Semaphore>,
}

/// Where a file or folder was found.
#[derive(Clone, Copy)]
enum Above {
    /// It is one of the chosen.
    Nothing(u32),
    Folder(u32),
}

struct Entry {
    above: Above,
    /// The folder that it is in.
    place: Arc<Watched>,
    found: Found,
    /// Why nobody may touch it.
    refusal: Option<FaultCode>,
}

/// Something that was there when the server was asked.
struct Found {
    /// Without links on the way.
    path: ServerPath,
    told: RemoteStat,
    /// What a chosen link says, when the server does not tell where it leads.
    /// Everything else is about what is at its end.
    says: Option<Box<[u8]>>,
    asked: Instant,
}

struct Folder {
    entry: Entry,
    itself: Arc<Watched>,
    /// What is in it and did not have its turn yet.
    rest: vec::IntoIter<RemoteRow>,
    /// When the server was asked for that.
    asked: Instant,
    /// How many steps about what is in it are not done.
    left: usize,
    /// Something in it is still there.
    is_kept: bool,
    /// It has its new permissions already.
    is_changed: bool,
    /// There is something in it.
    is_full: bool,
    /// Why nobody knows what is in it.
    trouble: Option<Fault>,
    /// The room of what is in it.
    taken: Option<OwnedSemaphorePermit>,
}

enum Step {
    /// Asks what a chosen one is.
    Look(u32),
    /// Reads the names in a folder.
    Read(u32),
    /// More of what is in a folder has its turn.
    More(u32),
    /// Gives a folder its new permissions before it is read once more.
    Open(u32),
    /// Does it with a file or a link.
    File(Entry),
    /// Does it with a folder.
    Folder(u32),
}

/// What is asked of the server for a step.
enum Request {
    /// What a chosen one is, which was this on the screen.
    Look {
        path: ServerPath,
        shown: Option<EntryKind>,
        /// A link stands for what it leads to.
        follows: bool,
    },
    /// The names in a folder.
    Read(ServerPath),
    Remove {
        place: Arc<Watched>,
        itself: Option<Arc<Watched>>,
        path: ServerPath,
        kind: EntryKind,
        /// See `Removal`.
        asked: Option<Instant>,
        home: Option<Arc<HiddenHome>>,
    },
    SetMode {
        place: Arc<Watched>,
        path: ServerPath,
        kind: EntryKind,
        says: Option<Box<[u8]>>,
        change: ModeChange,
    },
    Nothing,
    /// It is not even asked.
    Refused(FaultCode),
}

enum Answer {
    /// With `None` it was right already.
    Done(Change),
    Is(Found),
    /// With the room that they have, and when the server was asked for them.
    Names(Vec<RemoteRow>, OwnedSemaphorePermit, Instant),
    /// It is a folder with something in it.
    Full,
    /// See `Removed`.
    Unmarked(ItemStatus, Fault),
    /// The folder that it is in is not the same one any more, or nobody can say
    /// it. So nothing was changed.
    Lost(Fault),
}

impl Walk<'_> {
    async fn run(mut self) -> Result<(), Fault> {
        loop {
            while let Some(work) = self.steps.last().map(|step| self.kind(step))
                && self.crew.has_room(work)
                && let Some(step) = self.steps.pop()
            {
                let request = self.request(&step);
                let is_asked = !matches!(request, Request::Nothing | Request::Refused(_));
                let (session, room) = (self.session.clone(), self.room.clone());
                let answer = ask(session, request, room, self.work.stop());
                match is_asked {
                    true => self.crew.begin(work, step, answer),
                    false => self.crew.begin_beside(step, answer),
                }
            }
            let Some((step, answer)) = self.crew.next().await else {
                return self.crew.end();
            };
            let error = match answer {
                Ok(answer) => {
                    self.answered(step, answer);
                    continue;
                }
                Err(error) => error,
            };
            let (is_unclear, fault) = (error.is_unclear(), error.fault);
            self.crew.failed(&fault);
            if is_unclear {
                self.leave_as_it_is(step, ItemStatus::Unknown, &fault);
            // Nothing was changed, and either nobody wants it any more or nobody
            // can go on.
            } else if fault.code != FaultCode::Cancelled && !is_about_all(&fault) {
                self.refused(step, fault);
            }
        }
    }

    fn kind(&self, step: &Step) -> links::Work {
        match (step, &self.task) {
            (Step::Look(_) | Step::Read(_) | Step::More(_), _) => links::Work::Look,
            (Step::File(entry), Task::Remove(_)) if entry.found.told.size >= Some(LARGE) => {
                links::Work::Remove
            }
            _ => links::Work::Change,
        }
    }

    fn request(&self, step: &Step) -> Request {
        let folder = |number: &u32| self.folders.get(number);
        let request = match step {
            Step::Look(item) => Some(self.look(*item)),
            Step::Read(number) => {
                folder(number).map(|it| Request::Read(it.entry.found.path.clone()))
            }
            Step::More(_) => None,
            Step::Open(number) | Step::Folder(number) => {
                folder(number).map(|it| self.change(&it.entry, Some(&it.itself)))
            }
            Step::File(entry) => Some(self.change(entry, None)),
        };
        request.unwrap_or(Request::Nothing)
    }

    fn look(&self, item: u32) -> Request {
        let path = self.real[item as usize].clone();
        if let Some(code) = self.refusal(path.name()) {
            return Request::Refused(code);
        }
        let kinds = self.kinds.as_ref();
        Request::Look {
            path,
            shown: kinds.map(|kinds| kinds[item as usize]),
            follows: matches!(self.task, Task::SetMode { .. }),
        }
    }

    /// What does it with a file, or with a folder, which was this at first.
    fn change(&self, entry: &Entry, itself: Option<&Arc<Watched>>) -> Request {
        if let Some(code) = entry.refusal {
            return Request::Refused(code);
        }
        let Found {
            path,
            told,
            says,
            asked,
        } = &entry.found;
        let (place, path, kind) = (entry.place.clone(), path.clone(), told.kind);
        match &self.task {
            Task::Remove(windows) => Request::Remove {
                place,
                itself: itself.cloned(),
                path,
                kind,
                // The server removes no full folder in its place.
                asked: (entry.is_chosen() && itself.is_none()).then_some(*asked),
                home: windows.as_ref().and_then(|windows| windows.home.clone()),
            },
            Task::SetMode { change, .. } => {
                let is_right = |mode: u32| change.of(mode) == mode & 0o7_777;
                match told.mode.is_some_and(is_right) && asked.elapsed() < FRESH {
                    true => Request::Nothing,
                    false => Request::SetMode {
                        place,
                        path,
                        kind,
                        says: says.clone(),
                        change: *change,
                    },
                }
            }
        }
    }

    /// The folder that something is in.
    fn place(&mut self, above: Above, path: &ServerPath) -> Option<Arc<Watched>> {
        if let Above::Folder(number) = above {
            return Some(self.folders.get(&number)?.itself.clone());
        }
        let windows = match &self.task {
            Task::Remove(windows) => windows.as_ref(),
            Task::SetMode { .. } => None,
        };
        let folder = path.above();
        let place = self.above.entry(folder.clone()).or_insert_with(|| {
            let way = windows.map(|windows| windows.known.way(&folder));
            Arc::new(Watched::chosen(folder, way))
        });
        Some(place.clone())
    }

    /// Something and all folders above it, up to the chosen one.
    fn way<'a>(&'a self, entry: &'a Entry) -> impl Iterator<Item = &'a Entry> {
        std::iter::successors(Some(entry), |entry| match entry.above {
            Above::Nothing(_) => None,
            Above::Folder(number) => self.folders.get(&number).map(|folder| &folder.entry),
        })
    }

    fn answered(&mut self, step: Step, answer: Answer) {
        match (step, answer) {
            (Step::Look(item), Answer::Is(found)) => {
                let is_all = found.path.trimmed().is_empty() && self.goes_in();
                let refusal = is_all.then_some(FaultCode::InvalidRequest);
                self.add(Above::Nothing(item), found, refusal);
            }
            (Step::Read(number), Answer::Names(names, taken, asked)) => {
                self.go_in(number, names, taken, asked);
            }
            (Step::More(number), _) => {
                self.go_on(number);
                self.one_less(number);
            }
            (step, Answer::Lost(fault)) => self.lost(step, fault),
            (step, Answer::Unmarked(status, fault)) => {
                self.crew.failed(&fault);
                let fault = Fault::new(FaultCode::ModeNotRestored);
                self.leave_as_it_is(step, status, &fault);
            }
            (Step::Open(number), Answer::Done(change)) => {
                if let Some(mut folder) = self.folders.remove(&number) {
                    self.count_in(&folder.entry, change);
                    folder.is_changed = true;
                    self.folders.insert(number, folder);
                }
                self.steps.push(Step::Read(number));
            }
            (Step::File(entry), Answer::Done(change)) => {
                self.count_in(&entry, change);
                self.finish(entry.above, true);
            }
            (Step::Folder(number), Answer::Done(change)) => {
                if let Some(folder) = self.folders.remove(&number) {
                    self.count_in(&folder.entry, change);
                    self.close(folder, true);
                }
            }
            (Step::Folder(number), Answer::Full) => self.empty(number),
            // The server has answered something else.
            (step, _) => self.refused(step, Fault::new(FaultCode::ProtocolError)),
        }
    }

    fn count_in(&mut self, entry: &Entry, change: Change) {
        if change == Change::None {
            return;
        }
        self.work.entry_done();
        // The chosen ones are told at their end.
        if change == Change::Partly && !entry.is_chosen() {
            let note = Fault::new(FaultCode::NotAllKept);
            self.record(self.about(entry), ItemStatus::Changed, &note);
        }
        let top = self.way(entry).last().map(|top| top.above);
        if let Some(Above::Nothing(item)) = top {
            let own = entry.is_chosen().then_some(change);
            let told = self.changed.entry(item).or_insert(Change::Done);
            *told = own.unwrap_or(Change::Done).max(*told);
        }
    }

    /// What a step was about that has none after it.
    fn last_entry(&mut self, step: Step) -> Option<Entry> {
        match step {
            Step::File(entry) => Some(entry),
            Step::Open(number) | Step::Folder(number) => {
                self.folders.remove(&number).map(|folder| folder.entry)
            }
            Step::Look(_) | Step::Read(_) | Step::More(_) => None,
        }
    }

    /// The folder that something is in is not the same one any more. All that
    /// is still in it stays as it is.
    fn lost(&mut self, step: Step, fault: Fault) {
        if is_about_all(&fault) {
            return self.crew.failed(&fault);
        }
        let Some(entry) = self.last_entry(step) else {
            return;
        };
        let Above::Folder(number) = entry.above else {
            return self.fail(entry, fault);
        };
        if let Some(folder) = self.folders.get_mut(&number) {
            folder.rest = Vec::new().into_iter();
            folder.trouble.get_or_insert(fault);
        }
        self.finish(entry.above, false);
    }

    /// Whether it is about everything in the folders too.
    fn goes_in(&self) -> bool {
        match self.task {
            Task::Remove(_) => true,
            Task::SetMode { recursive, .. } => recursive,
        }
    }

    /// Something was found, and what is to be done with it comes next.
    fn add(&mut self, above: Above, found: Found, refusal: Option<FaultCode>) {
        let Some(place) = self.place(above, &found.path) else {
            return;
        };
        let is_folder = found.told.kind == EntryKind::Folder;
        let entry = Entry {
            above,
            place,
            found,
            refusal,
        };
        if !is_folder || refusal.is_some() || !self.goes_in() {
            self.steps.push(Step::File(entry));
            return;
        }
        let Found {
            path, says, asked, ..
        } = &entry.found;
        let (says, asked) = (says.clone().map(Leads::Says), *asked);
        let itself = entry.place.inside(path.clone(), says.as_ref());
        self.count += 1;
        self.folders.insert(
            self.count,
            Folder {
                entry,
                itself: Arc::new(itself),
                rest: Vec::new().into_iter(),
                asked,
                left: 0,
                is_kept: false,
                is_changed: false,
                is_full: false,
                trouble: None,
                taken: None,
            },
        );
        self.steps.push(match self.task {
            // That is all for a junction. Nobody goes into one that has to stay.
            Task::Remove(Some(_)) => Step::Folder(self.count),
            _ => Step::Read(self.count),
        });
    }

    /// A folder on a server with Windows is not empty, so all that is in it goes
    /// first.
    fn empty(&mut self, number: u32) {
        let Some(folder) = self.folders.get_mut(&number) else {
            return;
        };
        if !folder.is_full {
            folder.is_full = true;
            self.steps.push(Step::Read(number));
        // Something has come into it again.
        } else if let Some(folder) = self.folders.remove(&number) {
            let full = || Fault::new(FaultCode::IoError);
            self.fail(folder.entry, folder.trouble.unwrap_or_else(full));
        }
    }

    fn go_in(
        &mut self,
        number: u32,
        mut names: Vec<RemoteRow>,
        taken: OwnedSemaphorePermit,
        asked: Instant,
    ) {
        if let Task::SetMode { .. } = self.task {
            // They have none of their own, and lead anywhere.
            names.retain(|row| row.stat.kind != EntryKind::Link);
        }
        // The files go before the folders.
        names.sort_by_key(|row| row.stat.kind == EntryKind::Folder);
        let Some(folder) = self.folders.get_mut(&number) else {
            return;
        };
        folder.rest = names.into_iter();
        folder.taken = Some(taken);
        folder.asked = asked;
        // This is a step as well. Otherwise the folder could be done with before
        // all of them had their turn.
        folder.left += 1;
        self.go_on(number);
        self.one_less(number);
    }

    /// The next ones in a folder have their turn.
    fn go_on(&mut self, number: u32) {
        let Some(folder) = self.folders.get_mut(&number) else {
            return;
        };
        let count = self.crew.at_once(links::Work::Change) * READY;
        let next: Vec<_> = folder.rest.by_ref().take(count).collect();
        let is_more = folder.rest.len() > 0;
        folder.left += next.len() + usize::from(is_more);
        let (path, asked) = (folder.entry.found.path.clone(), folder.asked);
        if is_more {
            self.steps.push(Step::More(number));
        }
        for RemoteRow { name, stat } in next.into_iter().rev() {
            let path = match self.refusal(&name) {
                Some(code) => Err(Fault::new(code)),
                None => path.inside(&name),
            };
            match path {
                Ok(path) => {
                    let found = Found {
                        path,
                        told: stat,
                        says: None,
                        asked,
                    };
                    self.add(Above::Folder(number), found, None);
                }
                Err(fault) => {
                    self.record(self.about_inside(number, &name), ItemStatus::Failed, &fault);
                    self.finish(Above::Folder(number), false);
                }
            }
        }
    }

    /// Why something cannot be reached by its name on this server.
    fn refusal(&self, name: &[u8]) -> Option<FaultCode> {
        name_refusal(name, true).filter(|_| self.session.has_windows)
    }

    fn one_less(&mut self, number: u32) {
        let Some(folder) = self.folders.get_mut(&number) else {
            return;
        };
        folder.left -= 1;
        if folder.left == 0 {
            self.leave(number);
        }
    }

    /// Everything in a folder is done.
    fn leave(&mut self, number: u32) {
        let Some(folder) = self.folders.get(&number) else {
            return;
        };
        let is_done = matches!(self.task, Task::SetMode { .. }) && folder.is_changed;
        // Something else can have its path now.
        let is_lost = folder.trouble.as_ref();
        let is_lost = is_lost.is_some_and(|fault| fault.code == FaultCode::RemoteChanged);
        let must_stay = matches!(self.task, Task::Remove(_)) && folder.is_kept;
        if !is_done && !is_lost && !must_stay {
            self.steps.push(Step::Folder(number));
        } else if let Some(folder) = self.folders.remove(&number) {
            self.close(folder, is_done);
        }
    }

    /// There is nothing more to do for a folder.
    fn close(&mut self, folder: Folder, is_done: bool) {
        let Folder { entry, trouble, .. } = folder;
        match (trouble, &self.task) {
            // It has been empty.
            (_, Task::Remove(_)) if is_done => self.finish(entry.above, true),
            (Some(fault), _) => self.fail(entry, fault),
            (None, _) if is_done => self.finish(entry.above, true),
            // Those in it that are still there are told already.
            (None, _) => match entry.above {
                Above::Nothing(_) => self.fail(entry, Fault::new(FaultCode::FolderKept)),
                Above::Folder(_) => self.finish(entry.above, false),
            },
        }
    }

    fn refused(&mut self, step: Step, fault: Fault) {
        match step {
            Step::Look(item) => {
                self.record(About::Item(item), ItemStatus::Failed, &fault);
                self.work.root_done();
            }
            Step::File(entry) => self.fail(entry, fault),
            Step::Read(number) => {
                let Some(folder) = self.folders.get_mut(&number) else {
                    return;
                };
                let may_help = match self.task {
                    Task::Remove(_) => false,
                    Task::SetMode { change, .. } => {
                        let mode = folder.entry.found.told.mode;
                        mode.is_none_or(|mode| change.of(mode) != mode & 0o7_777)
                    }
                };
                if fault.code == FaultCode::AccessDenied && may_help && !folder.is_changed {
                    self.steps.push(Step::Open(number));
                    return;
                }
                folder.trouble = Some(fault);
                self.leave(number);
            }
            Step::More(_) => {}
            Step::Open(number) | Step::Folder(number) => {
                if let Some(folder) = self.folders.remove(&number) {
                    self.fail(folder.entry, folder.trouble.unwrap_or(fault));
                }
            }
        }
    }

    /// It has not worked with a file or folder.
    fn fail(&mut self, entry: Entry, fault: Fault) {
        let is_gone = fault.code == FaultCode::NotFound && matches!(self.task, Task::Remove(_));
        if is_gone && !entry.is_chosen() {
            // Somebody else has removed it meanwhile.
            return self.finish(entry.above, true);
        }
        self.record(self.about(&entry), ItemStatus::Failed, &fault);
        self.finish(entry.above, false);
    }

    /// Something is not as it was, or nobody knows. That is told also when nobody
    /// wants the job any more.
    fn leave_as_it_is(&mut self, step: Step, status: ItemStatus, fault: &Fault) {
        let Some(entry) = self.last_entry(step) else {
            return;
        };
        self.record(self.about(&entry), status, fault);
        // The folder that it is in has to stay.
        let is_known = status != ItemStatus::Unknown;
        if self.crew.goes_on() && (is_known || !entry.is_chosen()) {
            self.finish(entry.above, false);
        }
    }

    fn about(&self, entry: &Entry) -> About {
        match entry.above {
            Above::Nothing(item) => About::Item(item),
            Above::Folder(number) => self.about_inside(number, entry.found.path.name()),
        }
    }

    /// Something in a folder is told by the path that the person knows, also when
    /// that leads over a link.
    fn about_inside(&self, number: u32, name: &[u8]) -> About {
        let folder = self.folders.get(&number).map(|folder| &folder.entry);
        let way: Vec<_> = folder.into_iter().flat_map(|it| self.way(it)).collect();
        let Some((folder, top)) = way.first().zip(way.last()) else {
            return About::Other(String::new());
        };
        let known = match top.above {
            Above::Nothing(item) => self.chosen.paths[item as usize].to_string(),
            Above::Folder(_) => String::new(),
        };
        let rest = folder.found.path.strip_prefix(top.found.path.trimmed());
        let rest = show_all(rest.unwrap_or_default());
        let known = [known.trim_end_matches('/'), rest.trim_end_matches('/')].concat();
        About::Other(format!("{known}/{}", show_name(name).0))
    }

    fn record(&self, about: About, status: ItemStatus, fault: &Fault) {
        self.work.record(about, status, Some(fault.code));
    }

    /// There is nothing more to do for something in `above`.
    fn finish(&mut self, above: Above, is_done: bool) {
        match above {
            Above::Nothing(item) => {
                if is_done {
                    self.tell(item);
                }
                self.work.root_done();
            }
            Above::Folder(number) => {
                if let Some(folder) = self.folders.get_mut(&number) {
                    folder.is_kept |= !is_done;
                }
                self.one_less(number);
            }
        }
    }

    /// All is done with a chosen one.
    fn tell(&mut self, item: u32) {
        let change = match self.task {
            Task::Remove(_) => Change::Done,
            Task::SetMode { .. } => self.changed.remove(&item).unwrap_or(Change::None),
        };
        let (status, note) = match change {
            Change::None => (ItemStatus::Skipped, Some(FaultCode::AlreadySo)),
            Change::Done => (ItemStatus::Changed, None),
            Change::Partly => (ItemStatus::Changed, Some(FaultCode::NotAllKept)),
        };
        self.work.record(About::Item(item), status, note);
    }
}

impl Entry {
    fn is_chosen(&self) -> bool {
        matches!(self.above, Above::Nothing(_))
    }
}

async fn ask(
    session: Arc<Session>,
    request: Request,
    room: Arc<Semaphore>,
    stop: Stop,
) -> Result<Answer, WriteError> {
    match request {
        Request::Nothing => Ok(Answer::Done(Change::None)),
        Request::Refused(code) => Err(Fault::new(code).into()),
        Request::Look {
            path,
            shown,
            follows,
        } => Ok(Answer::Is(look(&session, path, shown, follows).await?)),
        Request::Read(path) => {
            let asked = Instant::now();
            let read = async {
                let folder = Opened::folder(session.clone(), &path).await?;
                // All of them before the first one is removed, as a server can
                // lose its place in the list by that.
                all_names(folder, 4, &room).await
            };
            // A server can have very many of them.
            let (names, taken) = select! {
                read = read => read?,
                fault = stop.comes() => return Err(fault.into()),
            };
            Ok(Answer::Names(names, taken, asked))
        }
        Request::Remove {
            place,
            itself,
            path,
            kind,
            asked,
            home,
        } => {
            let removal = Removal {
                session: &session,
                place: &place,
                itself: itself.as_deref(),
                path: &path,
                kind,
                asked,
                home: home.as_deref(),
                stop: &stop,
            };
            match removal.run().await {
                Ok(Removed::Gone) => Ok(Answer::Done(Change::Done)),
                Ok(Removed::Full) => Ok(Answer::Full),
                Ok(Removed::Unmarked(status, fault)) => Ok(Answer::Unmarked(status, fault)),
                Err(error) => or_lost(error, &place).await,
            }
        }
        Request::SetMode {
            place,
            path,
            kind,
            says,
            change,
        } => {
            let entry = Permissions {
                session: &session,
                place: &place,
                path: &path,
                kind,
                says: says.as_deref(),
            };
            // Those that are to stay as they are would be lost.
            let to = |now: Option<u32>| now.map(|now| change.of(now));
            match entry.change(to, &stop).await {
                Ok(change) => Ok(Answer::Done(change)),
                Err(error) => or_lost(error, &place).await,
            }
        }
    }
}

/// It is more than that one thing when the folder that it is in is another one
/// by now.
async fn or_lost(error: WriteError, place: &Watched) -> Result<Answer, WriteError> {
    let is_known = !error.is_unclear() && error.fault.code != FaultCode::Cancelled;
    match place.lost().await.filter(|_| is_known) {
        Some(fault) => Ok(Answer::Lost(fault)),
        None => Err(error),
    }
}

/// What a chosen one is by now. Some servers do not tell what something is.
async fn look(
    session: &Session,
    path: ServerPath,
    shown: Option<EntryKind>,
    follows: bool,
) -> Result<Found, Fault> {
    let asked = Instant::now();
    let sftp = &session.sftp;
    let told = stat(&sftp.lstat(&path).await.map_err(fault)?.attrs);
    let is_known = |kind: &EntryKind| *kind != EntryKind::Unknown;
    let both = shown.filter(is_known).zip(Some(told.kind).filter(is_known));
    if both.is_some_and(|(shown, now)| shown != now) {
        return Err(changed());
    }
    if !follows || told.kind != EntryKind::Link {
        let says = None;
        return Ok(Found {
            path,
            told,
            says,
            asked,
        });
    }
    let (told, real) = join!(biased; sftp.stat(&path), sftp.realpath(&path));
    let told = stat(&told.map_err(fault)?.attrs);
    let real = ServerPath::told(real.map_err(fault)?)?;
    let says = match real == path {
        true => Some(says(session, &path).await?),
        false => None,
    };
    Ok(Found {
        path: real,
        told,
        says,
        asked,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        super::in_memory::{Slow, hub},
        *,
    };
    use crate::services::copy_jobs::{CopyStatus, Snapshot};
    use std::time::Duration;
    use tokio::time::{Instant, sleep};

    /// Removes a folder of a server, and gives up after `patience`.
    async fn delete(server: Slow, patience: Duration) -> Snapshot {
        let folder = RemotePath::parse("sftp://web/folder").unwrap().unwrap();
        let (hub, _root) = hub(folder.server(), server).await;
        let jobs = RemoteJobs::default();
        let files = RemoteFiles::new(hub, jobs.clone());
        files.delete("job".into(), vec![folder]).await.unwrap();
        let start = Instant::now();
        loop {
            let job = jobs.get("job").unwrap().job;
            if !job.status.active() {
                return job;
            }
            if start.elapsed() > patience {
                jobs.cancel("job");
                assert!(start.elapsed() < patience + Duration::from_secs(5));
            }
            sleep(Duration::from_millis(100)).await;
        }
    }

    /// No answer for a minute is taken for the end of the connection.
    #[tokio::test(start_paused = true)]
    async fn a_server_that_removes_files_slowly_is_not_taken_for_gone() {
        let always = Slow {
            entries: 40,
            removal: Some(|_| Duration::from_secs(9)),
            ..Slow::default()
        };
        let large_ones = Slow {
            entries: 40,
            large: Some(20),
            removal: Some(|n| Duration::from_secs(if n < 20 { 0 } else { 9 })),
            ..Slow::default()
        };
        let more_and_more = Slow {
            entries: 140,
            removal: Some(|n| {
                Duration::from_millis(match n {
                    0..100 => 10,
                    100..120 => 2_000,
                    _ => 9_000,
                })
            }),
            ..Slow::default()
        };
        for (what, server) in [
            ("always", always),
            ("large ones", large_ones),
            ("more and more", more_and_more),
        ] {
            let removed = server.entries as u64 + 1;
            let server = Slow {
                mode: 0o100_644,
                names: (300, Duration::ZERO),
                ..server
            };

            let job = delete(server, Duration::MAX).await;

            assert_eq!(job.failure, None, "{what}");
            assert_eq!(job.status, CopyStatus::Succeeded, "{what}");
            assert_eq!(job.entries_removed, removed, "{what}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_large_folder_is_not_read_to_its_end_after_a_cancel() {
        let server = Slow {
            entries: 400_000,
            mode: 0o100_644,
            names: (100, Duration::from_millis(100)),
            ..Slow::default()
        };

        let job = delete(server, Duration::from_secs(2)).await;

        assert_eq!(job.status, CopyStatus::Cancelled);
        assert_eq!((job.entries_removed, job.outcome_count), (0, 0));
    }
}
