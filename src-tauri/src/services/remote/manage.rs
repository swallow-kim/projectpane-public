//! Manages files on servers: makes new ones, gives them other names, places and
//! permissions, and removes them for good.
use super::{
    RemoteHub,
    changes::{self, WriteError},
    jobs::{About, Items, NewJob, RemoteJobs, Work},
    links::{self, Crew, Host, Links, Route},
    logins::Session,
    modes::Permissions,
    names::{Places, put_at, refusal},
    paths::{ServerPath, show_all},
    scan::{Lies, RealFolder, find_itself, folded, is_in, name_refusal, real_folders},
    sftp::{Opened, all_names, fault, is_about_all, room, stat},
    turns::Stop,
    watched::Watched,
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
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    vec,
};
use tokio::{
    join, select,
    sync::{OwnedSemaphorePermit, Semaphore},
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
    /// What each of them was on the screen, as far as that is known. A link
    /// counts as one there wherever it leads.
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
                // It is closed as soon as nobody needs it.
                NewKind::File => {
                    let made = changes::make_file(&session, &path, None, &never).await;
                    made.map(drop)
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
            let (from, to) = (ServerPath::from(&from), ServerPath::from(&to));
            let rename = |session: Arc<Session>| async move {
                for path in [&from, &to] {
                    can_stand_for(&session, path.name())?;
                }
                // Nobody knows by what the folder could be known again.
                let places = Places::default();
                put_at(&session, &from, &to, places, &Stop::never()).await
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
            let folders: HashSet<_> = lies.iter().map(|(path, _)| path.above()).collect();
            let known = Known::of(&session, folders.iter()).await?;
            let watched = |folder: ServerPath| {
                let way = known.as_ref().and_then(|known| known.way_if_told(&folder));
                (folder.clone(), Arc::new(Watched::chosen(folder, way)))
            };
            let folders: HashMap<_, _> = folders.into_iter().map(watched).collect();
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
        asked
            .wait(self.begin_to_delete(id, items.into().paths))
            .await
    }

    async fn begin_to_delete(&self, id: String, paths: Vec<RemotePath>) -> Result<(), Fault> {
        let protected = || Fault::new(FaultCode::ProtectedFolder);
        let server = one_server(&paths)?;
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
            let above = real_folders(&session, &paths).await?;
            let names = paths.iter().map(|path| path.name().unwrap_or_default());
            let real = above.iter().zip(names);
            let real = real.map(|(above, name)| above.inside(name));
            let real: Vec<_> = real.collect::<Result<_, _>>()?;
            // Without the home folder nobody may be able to log in any more. Not
            // every server says that it takes upper and lower case for the same.
            let fold = |path: &ServerPath| folded(path, true);
            if real.iter().any(|path| is_in(&fold(&home), &fold(path))) {
                return Err(protected());
            }
            // The home folder has another path too when a junction is on the way
            // to it or to the chosen ones.
            let Some(known) = Known::of(&session, above.iter().chain([&home])).await? else {
                return Ok((real, None));
            };
            let is_hidden = known.may_have_some();
            let home = is_hidden.then(|| Arc::new(HiddenHome(home)));
            Ok((real, Some(Windows { known, home })))
        };
        let (real, windows) = links.answer(&self.hub, find).await?;
        let task = Task::Remove { real, windows };
        self.walk(id, JobKind::ServerDelete, paths, task, links)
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
        let paths = items.into().paths;
        asked.wait(self.begin_to_set_mode(id, paths, task)).await
    }

    async fn begin_to_set_mode(
        &self,
        id: String,
        paths: Vec<RemotePath>,
        task: Task,
    ) -> Result<(), Fault> {
        if matches!(&task, Task::SetMode { change, .. } if !change.has_sense()) {
            return Err(invalid());
        }
        let route = Route::only(Host::new(one_server(&paths)?));
        let links = Links::to_work(&self.hub, &route).await?;
        if links.to()?.has_windows {
            // It has other ones, and only makes files read-only by these.
            return Err(Fault::new(FaultCode::UnsupportedProvider));
        }
        self.walk(id, JobKind::ServerMode, paths, task, links)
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
        paths: Vec<RemotePath>,
        task: Task,
        links: Links,
    ) -> Result<(), Fault> {
        let session = links.to()?.clone();
        let target = None;
        let (chosen, work) = self.begin(id, kind, Chosen { paths, target })?;
        let crew = Crew::new(links, work.stop());
        tokio::spawn(async move {
            let steps = (0..chosen.paths.len() as u32).rev().map(Step::Look);
            let walk = Walk {
                crew,
                session,
                steps: steps.collect(),
                chosen,
                task,
                work: &work,
                above: HashMap::new(),
                folders: HashMap::new(),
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
                        put_at(&session, &from, &to?, places, &stop).await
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

// ------------------------------------------------- everything in the folders

/// As many entries of a folder for each step at once get ready together.
const READY: usize = 8;

/// Larger files count as large when they are removed.
const LARGE: u64 = 64 << 20;

/// What is done with each file, and with each folder after everything in it.
enum Task {
    Remove {
        /// The paths of the chosen ones, without links above them.
        real: Vec<ServerPath>,
        windows: Option<Windows>,
    },
    SetMode {
        change: ModeChange,
        recursive: bool,
    },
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
    /// Without links on the way.
    path: ServerPath,
    told: RemoteStat,
    /// Why nobody may touch it.
    refusal: Option<FaultCode>,
}

struct Folder {
    entry: Entry,
    itself: Arc<Watched>,
    /// What is in it and did not have its turn yet.
    rest: vec::IntoIter<RemoteRow>,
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
    /// What is there itself.
    Look(ServerPath),
    /// What is there at the end of all links.
    Follow(ServerPath),
    /// The names in a folder.
    Read(ServerPath),
    Remove {
        place: Arc<Watched>,
        path: ServerPath,
        kind: EntryKind,
        /// Only for Windows.
        mode: Option<u32>,
        home: Option<Arc<HiddenHome>>,
    },
    SetMode {
        place: Arc<Watched>,
        path: ServerPath,
        kind: EntryKind,
        may_be_link: bool,
        change: ModeChange,
    },
    Nothing,
    /// It is not even asked.
    Refused(FaultCode),
}

enum Answer {
    Done,
    /// It was right already.
    AsItWas,
    Is(ServerPath, RemoteStat),
    /// With the room that they have.
    Names(Vec<RemoteRow>, OwnedSemaphorePermit),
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
                self.unclear(step, &fault);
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
            (Step::File(entry), Task::Remove { .. }) if entry.told.size >= Some(LARGE) => {
                links::Work::Remove
            }
            _ => links::Work::Change,
        }
    }

    fn request(&self, step: &Step) -> Request {
        let folder = |number: &u32| self.folders.get(number);
        let request = match step {
            Step::Look(item) => Some(self.look(*item)),
            Step::Read(number) => folder(number).map(|it| Request::Read(it.entry.path.clone())),
            Step::More(_) => None,
            Step::Open(number) | Step::Folder(number) => {
                folder(number).map(|it| self.change(&it.entry))
            }
            Step::File(entry) => Some(self.change(entry)),
        };
        request.unwrap_or(Request::Nothing)
    }

    fn look(&self, item: u32) -> Request {
        let path = &self.chosen.paths[item as usize];
        match &self.task {
            Task::SetMode { .. } => Request::Follow(path.into()),
            Task::Remove { real, .. } => {
                let name = path.name().unwrap_or_default().as_bytes();
                self.refusal(name).map_or_else(
                    || Request::Look(real[item as usize].clone()),
                    Request::Refused,
                )
            }
        }
    }

    /// What does it with a file or folder.
    fn change(&self, entry: &Entry) -> Request {
        let (place, path) = (entry.place.clone(), entry.path.clone());
        let kind = entry.told.kind;
        match &self.task {
            _ if entry.refusal.is_some() => {
                entry.refusal.map_or(Request::Nothing, Request::Refused)
            }
            Task::Remove { windows, .. } => Request::Remove {
                place,
                path,
                kind,
                mode: entry.told.mode.filter(|_| windows.is_some()),
                home: windows.as_ref().and_then(|windows| windows.home.clone()),
            },
            Task::SetMode { change, .. } => match entry.told.mode {
                Some(mode) if change.of(mode) == mode & 0o7_777 => Request::Nothing,
                _ => Request::SetMode {
                    place,
                    path,
                    kind,
                    may_be_link: self.may_be_link(entry.above),
                    change: *change,
                },
            },
        }
    }

    /// Not every server tells where a link leads that was chosen.
    fn may_be_link(&self, above: Above) -> bool {
        matches!(
            (above, &self.task),
            (Above::Nothing(_), Task::SetMode { .. })
        )
    }

    /// The folder that something is in.
    fn place(&mut self, above: Above, path: &ServerPath) -> Option<Arc<Watched>> {
        if let Above::Folder(number) = above {
            return Some(self.folders.get(&number)?.itself.clone());
        }
        let windows = match &self.task {
            Task::Remove { windows, .. } => windows.as_ref(),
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
            (Step::Look(item), Answer::Is(path, told)) => {
                let is_all = path.trimmed().is_empty() && self.goes_in();
                let refusal = is_all.then_some(FaultCode::InvalidRequest);
                self.add(Above::Nothing(item), path, told, refusal);
            }
            (Step::Read(number), Answer::Names(names, taken)) => self.go_in(number, names, taken),
            (Step::More(number), _) => {
                self.go_on(number);
                self.one_less(number);
            }
            (step, Answer::Lost(fault)) => self.lost(step, fault),
            (Step::Open(number), answer) => {
                self.count_in(&answer);
                if let Some(folder) = self.folders.get_mut(&number) {
                    folder.is_changed = true;
                }
                self.steps.push(Step::Read(number));
            }
            (Step::File(entry), answer) => {
                self.count_in(&answer);
                self.finish(entry.above, true);
            }
            (Step::Folder(number), answer) => {
                if let Some(folder) = self.folders.remove(&number) {
                    self.count_in(&answer);
                    self.close(folder, true);
                }
            }
            // The server has answered something else.
            (step, _) => self.refused(step, Fault::new(FaultCode::ProtocolError)),
        }
    }

    fn count_in(&self, answer: &Answer) {
        if matches!(answer, Answer::Done) {
            self.work.entry_done();
        }
    }

    /// The folder that something is in is not the same one any more. All that
    /// is still in it stays as it is.
    fn lost(&mut self, step: Step, fault: Fault) {
        if is_about_all(&fault) {
            return self.crew.failed(&fault);
        }
        let entry = match step {
            Step::File(entry) => Some(entry),
            Step::Open(number) | Step::Folder(number) => {
                self.folders.remove(&number).map(|folder| folder.entry)
            }
            Step::Look(_) | Step::Read(_) | Step::More(_) => None,
        };
        let Some(entry) = entry else {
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
            Task::Remove { .. } => true,
            Task::SetMode { recursive, .. } => recursive,
        }
    }

    /// Something was found, and what is to be done with it comes next.
    fn add(
        &mut self,
        above: Above,
        path: ServerPath,
        told: RemoteStat,
        refusal: Option<FaultCode>,
    ) {
        let Some(place) = self.place(above, &path) else {
            return;
        };
        let entry = Entry {
            above,
            place,
            path,
            told,
            refusal,
        };
        if told.kind != EntryKind::Folder || refusal.is_some() || !self.goes_in() {
            self.steps.push(Step::File(entry));
            return;
        }
        let itself = match self.may_be_link(above) {
            true => entry.place.chosen_inside(entry.path.clone()),
            false => entry.place.inside(entry.path.clone(), None),
        };
        self.count += 1;
        self.folders.insert(
            self.count,
            Folder {
                entry,
                itself: Arc::new(itself),
                rest: Vec::new().into_iter(),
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
            Task::Remove {
                windows: Some(_), ..
            } => Step::Folder(self.count),
            _ => Step::Read(self.count),
        });
    }

    fn go_in(&mut self, number: u32, mut names: Vec<RemoteRow>, taken: OwnedSemaphorePermit) {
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
        let path = folder.entry.path.clone();
        if is_more {
            self.steps.push(Step::More(number));
        }
        for RemoteRow { name, stat } in next.into_iter().rev() {
            let place = match self.refusal(&name) {
                Some(code) => Err(Fault::new(code)),
                None => path.inside(&name),
            };
            match place {
                Ok(place) => self.add(Above::Folder(number), place, stat, None),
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
        let must_stay = matches!(self.task, Task::Remove { .. }) && folder.is_kept;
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
            (_, Task::Remove { .. }) if is_done => self.finish(entry.above, true),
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
                    Task::Remove { .. } => false,
                    Task::SetMode { change, .. } => {
                        let mode = folder.entry.told.mode;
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
                let Some(mut folder) = self.folders.remove(&number) else {
                    return;
                };
                // So says Windows about one that is not empty.
                let is_full = fault.code == FaultCode::IoError && !folder.is_full;
                if self.session.has_windows && is_full {
                    folder.is_full = true;
                    self.folders.insert(number, folder);
                    self.steps.push(Step::Read(number));
                    return;
                }
                self.fail(folder.entry, folder.trouble.unwrap_or(fault));
            }
        }
    }

    /// It has not worked with a file or folder.
    fn fail(&mut self, entry: Entry, fault: Fault) {
        if fault.code == FaultCode::NotFound && !entry.is_chosen() {
            // Somebody else has removed it meanwhile.
            return self.finish(entry.above, true);
        }
        self.record(self.about(&entry), ItemStatus::Failed, &fault);
        self.finish(entry.above, false);
    }

    /// The server has not said whether it has done something.
    fn unclear(&mut self, step: Step, fault: &Fault) {
        let entry = match step {
            Step::File(entry) => Some(entry),
            Step::Open(number) | Step::Folder(number) => {
                self.folders.remove(&number).map(|folder| folder.entry)
            }
            Step::Look(_) | Step::Read(_) | Step::More(_) => None,
        };
        if let Some(entry) = entry {
            self.record(self.about(&entry), ItemStatus::Unknown, fault);
            // The folder that it is in has to stay.
            if self.crew.goes_on() && !entry.is_chosen() {
                self.finish(entry.above, false);
            }
        }
    }

    fn about(&self, entry: &Entry) -> About {
        match entry.above {
            Above::Nothing(item) => About::Item(item),
            Above::Folder(number) => self.about_inside(number, entry.path.name()),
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
        let rest = folder.path.strip_prefix(top.path.trimmed());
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
                    let about = About::Item(item);
                    self.work.record(about, ItemStatus::Changed, None);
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
    let sftp = &session.sftp;
    match request {
        Request::Nothing => Ok(Answer::AsItWas),
        Request::Refused(code) => Err(Fault::new(code).into()),
        Request::Look(path) => {
            let told = sftp.lstat(&path).await.map_err(fault)?;
            Ok(Answer::Is(path, stat(&told.attrs)))
        }
        Request::Follow(path) => {
            let (told, real) = join!(biased; sftp.stat(&path), sftp.realpath(&path));
            let told = stat(&told.map_err(fault)?.attrs);
            Ok(Answer::Is(ServerPath::told(real.map_err(fault)?)?, told))
        }
        Request::Read(path) => {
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
            Ok(Answer::Names(names, taken))
        }
        Request::Remove {
            place,
            path,
            kind,
            mode,
            home,
        } => {
            let is_home = async {
                match home.filter(|_| kind == EntryKind::Folder) {
                    Some(home) => home.is_at(&session, &path).await,
                    None => Ok(false),
                }
            };
            let (look, is_home) = join!(biased; place.look(&session), is_home);
            if let Err(fault) = look {
                return Ok(Answer::Lost(fault));
            }
            if is_home? {
                return Err(Fault::new(FaultCode::ProtectedFolder).into());
            }
            let removed = remove(&session, &path, kind, mode, &stop).await;
            removed.map(|()| Answer::Done)
        }
        Request::SetMode {
            place,
            path,
            kind,
            may_be_link,
            change,
        } => {
            let entry = Permissions {
                session: &session,
                path: &path,
                kind,
                may_be_link,
            };
            let (look, now) = join!(biased; place.look(&session), entry.now());
            if let Err(fault) = look {
                return Ok(Answer::Lost(fault));
            }
            // Those that are to stay as they are would be lost.
            let to = |now: Option<u32>| now.map(|now| change.of(now));
            match entry.change(now?, to, &stop).await? {
                true => Ok(Answer::Done),
                false => Ok(Answer::AsItWas),
            }
        }
    }
}

/// With the `mode` of a server with Windows it also removes what is marked as
/// read-only there, as on this PC, and links to folders.
async fn remove(
    session: &Session,
    path: &ServerPath,
    kind: EntryKind,
    mode: Option<u32>,
    stop: &Stop,
) -> Result<(), WriteError> {
    let remove = async |is_folder: bool| match is_folder {
        true => changes::remove_folder(session, path, stop).await,
        false => changes::remove(session, path, stop).await,
    };
    let is_folder = kind == EntryKind::Folder;
    let (refused, mode) = match (remove(is_folder).await, mode) {
        (Err(refused), Some(mode)) if refused.fault.code == FaultCode::AccessDenied => {
            (refused, mode)
        }
        (removed, _) => return removed,
    };
    stop.check()?;
    if kind == EntryKind::Link {
        let removed = remove(true).await;
        return removed.map_err(|error| if error.is_unclear() { error } else { refused });
    }
    let writable = mode & 0o7_777 | 0o200;
    if mode & 0o200 != 0
        || changes::set_mode(session, path, writable, stop)
            .await
            .is_err()
    {
        return Err(refused);
    }
    let removed = remove(is_folder).await;
    if removed.is_err() {
        let _ = changes::set_mode(session, path, mode & 0o7_777, &Stop::never()).await;
    }
    removed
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
