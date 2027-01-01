//! Copies files and folders to, from and between servers.
//!
//! A plan comes first. It says how much there is and which names are taken, so
//! that the person is asked once, before anything has changed. The copy itself
//! goes on as a job, whatever becomes of the single files.
use super::{
    RemoteHub,
    changes::{self, Left, WriteError},
    fetch::fetch,
    files::Flow,
    jobs::{About, Items, NewJob, RemoteJobs, Work},
    links::{
        self, Crew, Host, Links, Route,
        Work::{Change, Look},
    },
    logins::Session,
    modes::{self, Permissions},
    names::{Removal, Unheard, refusal, remove_ours},
    paths::ServerPath,
    replace::{Put, put, put_link},
    scan::{Item, Kind, Leads, Scan, Sources, Target, There, folded, names_on_pc, scan, there_at},
    sftp::{Opened, all_names, is_about_all, room},
    source::Source,
    turns::{Key, Stop},
    watched::{Watched, changed},
};
use crate::{
    domain::{EntryKind, Fault, FaultCode, operations::ItemStatus, remote::RemotePath},
    platform::file_operations::PlannedPath,
    services::copy_jobs::{JobKind, NameLanguage, Units, new_name},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    mem,
    path::PathBuf,
    pin::pin,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::Duration,
};
use tokio::{join, task::spawn_blocking, time::timeout};

/// As many plans wait for an answer of the person. The oldest one goes first.
const PLANS: usize = 4;
/// As many of the names that are taken are told.
const TOLD: usize = 100;
/// Larger files need many requests by themselves, so they come one by one.
const SMALL: u64 = 255 << 10;
/// A job that waits longer than this for another one says so.
const WAITS: Duration = Duration::from_millis(300);
/// How long it may take to connect again only to clean up.
pub(super) const CLEAN_UP: Duration = Duration::from_secs(20);

#[derive(Clone, Debug)]
pub enum TransferRequest {
    Upload {
        sources: Vec<PathBuf>,
        target: RemotePath,
    },
    Download {
        sources: Vec<RemotePath>,
        target: PathBuf,
    },
    /// On one server, or from one to another.
    ServerCopy {
        sources: Vec<RemotePath>,
        target: RemotePath,
    },
}

/// What to do with names that are taken.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    /// Files take the place of files, and folders become one. Not on this PC.
    Overwrite,
    /// What is there stays as it is, and nothing goes into its folders either.
    Skip,
    /// The chosen files and folders get other names.
    NewName,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TransferPlan {
    pub id: String,
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    pub conflict_count: u64,
    /// The first of them.
    pub conflicts: Vec<Conflict>,
    /// Those that are not copied whatever the person says.
    pub skipped_count: u64,
}

/// A name that is taken.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Conflict {
    /// From the chosen one on, such as `site/index.html`.
    pub name: String,
    pub folder: bool,
}

#[derive(Clone)]
pub struct RemoteTransfers(Arc<Shared>);

struct Shared {
    hub: RemoteHub,
    jobs: RemoteJobs,
    /// In the order they were asked for.
    plans: Mutex<Vec<Plan>>,
}

struct Plan {
    id: String,
    /// `None` as long as everything is still being looked at.
    ready: Option<Ready>,
}

/// Copies nothing yet, and needs no connection.
#[derive(Clone)]
struct Ready {
    kind: JobKind,
    route: Route,
    scan: Arc<Scan>,
}

impl RemoteTransfers {
    pub fn new(hub: RemoteHub, jobs: RemoteJobs) -> Self {
        let plans = Mutex::default();
        Self(Arc::new(Shared { hub, jobs, plans }))
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Plan>> {
        self.0.plans.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Looks at everything that would be copied. `id` is new, and the job gets
    /// it as well. `collect` tells what is asked for.
    pub async fn plan<F>(
        &self,
        id: String,
        collect: impl FnOnce(Stop) -> F,
    ) -> Result<TransferPlan, Fault>
    where
        F: Future<Output = Result<TransferRequest, Fault>>,
    {
        let asked = self.0.jobs.ask(&id)?;
        {
            let mut plans = self.lock();
            if plans.iter().any(|plan| plan.id == id) {
                return Err(Fault::new(FaultCode::InvalidRequest));
            }
            if plans.len() == PLANS {
                self.0.jobs.cancel(&plans.remove(0).id);
            }
            plans.push(Plan {
                id: id.clone(),
                ready: None,
            });
        }
        let look = async {
            let request = collect(asked.stop.clone()).await?;
            look(&self.0.hub, request, asked.stop.clone()).await
        };
        let ready = asked.wait(look).await;
        let mut plans = self.lock();
        let Some(place) = plans.iter().position(|plan| plan.id == id) else {
            return Err(Fault::new(FaultCode::Cancelled));
        };
        match ready {
            Ok(ready) => {
                let plan = TransferPlan::of(id, &ready.scan);
                plans[place].ready = Some(ready);
                Ok(plan)
            }
            Err(fault) => {
                plans.remove(place);
                Err(fault)
            }
        }
    }

    /// Nobody wants any more what has this id, also when it is no copy.
    pub fn cancel(&self, id: &str) {
        self.lock().retain(|plan| plan.id != id);
        self.0.jobs.cancel(id);
    }

    /// Copies everything in a plan, which is used up by that.
    pub fn start(&self, id: &str, choice: Choice, language: NameLanguage) -> Result<(), Fault> {
        let mut plans = self.lock();
        let place = plans.iter().position(|plan| plan.id == id);
        let ready = place.and_then(|place| Some((place, plans[place].ready.clone()?)));
        let (place, ready) = ready.ok_or_else(|| Fault::new(FaultCode::StaleRequest))?;
        if ready.route.to.is_none() && choice == Choice::Overwrite {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        let scan = &ready.scan;
        let out = scan.left_out(|item| choice.action(scan, item) == Action::Refuse);
        let Route { from, to } = &ready.route;
        let host = to.as_ref().or(from.as_ref());
        let host = host.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
        let new = NewJob {
            id: id.to_owned(),
            kind: ready.kind,
            server: host.name.clone(),
            roots: scan.roots.len(),
            bytes: total(scan, &out),
        };
        let named = Arc::new(Named {
            scan: ready.scan,
            new: OnceLock::new(),
        });
        let work = self.0.jobs.begin(new, named.clone())?;
        plans.remove(place);
        let copy = Copy {
            hub: self.0.hub.clone(),
            route: ready.route,
            named,
            choice,
            language,
        };
        tokio::spawn(async move {
            let failure = copy.run(&work).await.err();
            work.end(failure);
        });
        Ok(())
    }
}

impl TransferPlan {
    fn of(id: String, scan: &Scan) -> Self {
        let out = scan.left_out(|item| item.trouble.is_some());
        let mut plan = Self {
            id,
            files: 0,
            folders: 0,
            bytes: total(scan, &out),
            conflict_count: 0,
            conflicts: Vec::new(),
            skipped_count: 0,
        };
        for (number, item) in scan.items.iter().enumerate() {
            if out[number] {
                let is_in_one = item.parent.is_some_and(|parent| out[parent as usize]);
                plan.skipped_count += u64::from(!is_in_one);
                continue;
            }
            let folder = item.kind == Kind::Folder;
            *(if folder {
                &mut plan.folders
            } else {
                &mut plan.files
            }) += 1;
            if item.there != There::Nothing {
                plan.conflict_count += 1;
                if plan.conflicts.len() < TOLD {
                    let name = scan.show_name(number as u32);
                    plan.conflicts.push(Conflict { name, folder });
                }
            }
        }
        plan
    }
}

/// How much there is to copy without what is left out. A server can say
/// anything.
fn total(scan: &Scan, out: &[bool]) -> u64 {
    let items = scan.items.iter().zip(out).filter(|(_, is_out)| !**is_out);
    items.fold(0, |sum, (item, _)| {
        sum.saturating_add(item.size.unwrap_or_default())
    })
}

/// Connects to the servers and looks at everything there.
async fn look(hub: &RemoteHub, request: TransferRequest, stop: Stop) -> Result<Ready, Fault> {
    let server_of = |paths: &[RemotePath]| {
        let server = paths.first().map(RemotePath::server);
        let is_one = paths.iter().all(|path| Some(path.server()) == server);
        let server = server.filter(|_| is_one).map(Host::new);
        server.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))
    };
    let (kind, from, to) = match &request {
        TransferRequest::Upload { sources, target } => {
            if sources.is_empty() {
                return Err(Fault::new(FaultCode::InvalidRequest));
            }
            (JobKind::Upload, None, Some(Host::new(target.server())))
        }
        TransferRequest::Download { sources, .. } => {
            (JobKind::Download, Some(server_of(sources)?), None)
        }
        TransferRequest::ServerCopy { sources, target } => (
            JobKind::ServerCopy,
            Some(server_of(sources)?),
            Some(Host::new(target.server())),
        ),
    };
    let mut links = Links::to_work(hub, &Route { from, to }).await?;
    let (sources, target) = match request {
        TransferRequest::Upload { sources, target } => (
            Sources::Pc(sources),
            Target::Server(links.to()?.clone(), target),
        ),
        TransferRequest::Download { sources, target } => (
            Sources::Server(links.from()?.clone(), sources),
            Target::Pc(target),
        ),
        TransferRequest::ServerCopy { sources, target } => (
            Sources::Server(links.from()?.clone(), sources),
            Target::Server(links.to()?.clone(), target),
        ),
    };
    let scan = links.answer(hub, scan(sources, target, stop)).await?;
    let (route, scan) = (links.route(), Arc::new(scan));
    Ok(Ready { kind, route, scan })
}

// ------------------------------------------------------------------ the job

/// The items of a job with the names that the chosen ones got.
struct Named {
    scan: Arc<Scan>,
    new: OnceLock<Vec<Option<String>>>,
}

impl Named {
    fn new_names(&self) -> &[Option<String>] {
        self.new.get().map_or(&[], Vec::as_slice)
    }

    fn target_on_pc(&self, item: u32) -> Result<PlannedPath, Fault> {
        self.scan
            .target
            .on_pc(self.scan.way(item, self.new_names()))
    }

    fn target_on_server(&self, item: u32) -> Result<ServerPath, Fault> {
        self.scan.target_on_server(item, self.new_names())
    }
}

impl Items for Named {
    fn count(&self) -> usize {
        self.scan.items.len()
    }

    fn source(&self, item: u32) -> String {
        self.scan.show_source(item)
    }

    fn destination(&self, item: u32) -> Option<String> {
        if self.scan.items[item as usize].trouble.is_some() || self.new.get().is_none() {
            return None;
        }
        Some(self.scan.target.show(self.scan.way(item, self.new_names())))
    }
}

struct Copy {
    hub: RemoteHub,
    route: Route,
    named: Arc<Named>,
    choice: Choice,
    language: NameLanguage,
}

/// What to do with an item.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Make,
    /// The folder is there.
    Merge,
    Replace,
    Refuse,
}

impl Choice {
    /// Whether a chosen one gets a name that nothing has.
    fn renames(self, scan: &Scan, root: usize) -> bool {
        let is_taken = scan.items[root].there != There::Nothing;
        scan.in_place[root] || (self == Self::NewName && is_taken)
    }

    /// What is not looked at because of a trouble is refused.
    fn action(self, scan: &Scan, item: &Item) -> Action {
        let overwrites = self == Self::Overwrite;
        match (item.kind, &item.there) {
            _ if item.trouble.is_some() => Action::Refuse,
            _ if self.renames(scan, item.root as usize) => Action::Make,
            (_, There::Nothing) => Action::Make,
            (Kind::Folder, There::Folder(_)) if overwrites => Action::Merge,
            (Kind::File, There::File(..)) if overwrites => Action::Replace,
            (Kind::Link, There::File(..) | There::Link(_)) if overwrites => Action::Replace,
            _ => Action::Refuse,
        }
    }
}

impl Copy {
    async fn run(&self, work: &Work) -> Result<(), Fault> {
        let stop = work.stop();
        let prepare = async {
            let mut links = Links::to_work(&self.hub, &self.route).await?;
            let to = links.to().ok().cloned();
            let find = async {
                let target = match &to {
                    Some(session) => Some(self.named.scan.is_there(session).await?),
                    None => None,
                };
                Ok((target, self.new_names(to, &stop).await?))
            };
            let (target, new) = links.answer(&self.hub, find).await?;
            Ok::<_, Fault>((links, target, new))
        };
        let (links, target, new) = tokio::select! {
            ready = prepare => ready?,
            fault = stop.comes() => return Err(fault),
        };
        let _ = self.named.new.set(new);
        let flow = Arc::new(Flow::new(links.budgets(), stop));
        work.shows(&flow);
        let target = target.map(Arc::new);
        let mut copying = Copying::new(self, links, target, &flow, work);
        let files = copying.make_folders().await;
        copying.copy_files(files).await;
        copying.set_modes().await;
        copying.end().await
    }

    fn items(&self) -> &[Item] {
        &self.named.scan.items
    }

    /// Gives other names to chosen ones whose own name is taken.
    async fn new_names(
        &self,
        to: Option<Arc<Session>>,
        stop: &Stop,
    ) -> Result<Vec<Option<String>>, Fault> {
        let scan = &self.named.scan;
        let mut names = vec![None; scan.roots.len()];
        let chosen = || self.items().iter().take(names.len()).enumerate();
        let needs = |(root, item): &(usize, &Item)| {
            item.trouble.is_none() && self.choice.renames(scan, *root)
        };
        if !chosen().any(|item| needs(&item)) {
            return Ok(names);
        }
        let has_windows = scan.has_windows;
        let folded = |name: &[u8]| folded(name, has_windows);
        let mut taken: HashSet<_> = match to {
            Some(session) => {
                let folder = scan.real.as_ref();
                let folder = folder.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
                let folder = Opened::folder(session, &folder.path).await?;
                let (names, _) = all_names(folder, 8, &room()).await?;
                names.iter().map(|row| folded(&row.name)).collect()
            }
            None => {
                let folder = scan.target.on_pc([].into_iter())?;
                let stop = stop.clone();
                let read = spawn_blocking(move || names_on_pc(&folder, &stop)).await;
                let read = read.map_err(|_| Fault::new(FaultCode::IoError))??;
                let names = read.iter().map(|name| name.to_string_lossy());
                names.map(|name| folded(name.as_bytes())).collect()
            }
        };
        let others = chosen().filter(|item| !needs(item));
        taken.extend(others.map(|(_, item)| folded(&item.name)));
        let units = match has_windows {
            true => Units::Windows,
            false => Units::Bytes,
        };
        let needing: Vec<_> = chosen().filter(needs).collect();
        for (root, item) in needing {
            let name = String::from_utf8_lossy(&item.name);
            let is_folder = item.kind == Kind::Folder;
            let is_taken = |name: &str| Ok(taken.contains(&folded(name.as_bytes())));
            let name = new_name(&name, is_folder, self.language, units, is_taken)?;
            taken.insert(folded(name.as_bytes()));
            names[root] = Some(name);
        }
        Ok(names)
    }
}

/// The number of an item, and what has come of it.
type Done = (u32, Result<Made, WriteError>);

enum Made {
    /// It is there now.
    There {
        is_new: bool,
        /// What is amiss with it.
        note: Option<FaultCode>,
    },
    /// Its content has to go into the file that is there.
    Later,
}

impl Made {
    fn new() -> Self {
        let (is_new, note) = (true, None);
        Self::There { is_new, note }
    }
}

/// An item of which nobody has heard whether it was done.
struct Unclear {
    item: u32,
    fault: Fault,
    /// When it can be found out afterwards.
    file: Option<Box<Unheard>>,
    has_worked: Option<bool>,
}

/// A copy that goes on.
struct Copying<'a> {
    copy: &'a Copy,
    crew: Crew<u32, Made, WriteError>,
    /// The folders on a server that something goes into, by their numbers. The
    /// target folder has none.
    places: Folders,
    /// Those that something comes from, when the copy stays on its server.
    sources: Folders,
    flow: &'a Arc<Flow>,
    work: &'a Work,
    /// The items that are not copied, so that nothing in them is.
    is_out: Vec<bool>,
    /// The numbers of the outcomes of the new folders that have not got their
    /// permissions yet.
    made: Vec<Option<usize>>,
    /// How many items of each chosen one are left.
    left: Vec<usize>,
    /// The files that are written where they are.
    later: Vec<(u32, Action)>,
    unclear: Vec<Unclear>,
    /// Something has failed only because the connection has ended.
    is_lost: bool,
}

/// The folders of a job by their numbers.
type Folders = HashMap<Option<u32>, Arc<Watched>>;

/// The one with this number. It is made from the one that it is in, if that has
/// a number or is known.
fn find_folder(
    known: &mut Folders,
    items: &[Item],
    folder: Option<u32>,
    make: impl Fn(u32, Option<&Watched>) -> Result<Watched, Fault>,
) -> Result<Arc<Watched>, Fault> {
    // Those above it come first. There can be very many.
    let mut way = Vec::new();
    let mut next = folder;
    while let Some(number) = next.filter(|_| !known.contains_key(&next)) {
        way.push(number);
        next = items[number as usize].parent;
    }
    for number in way.into_iter().rev() {
        let above = known.get(&items[number as usize].parent);
        let made = make(number, above.map(Arc::as_ref))?;
        known.insert(Some(number), Arc::new(made));
    }
    let found = known.get(&folder).cloned();
    found.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))
}

impl<'a> Copying<'a> {
    fn new(
        copy: &'a Copy,
        links: Links,
        target: Option<Arc<Watched>>,
        flow: &'a Arc<Flow>,
        work: &'a Work,
    ) -> Self {
        let mut left = vec![0; copy.named.scan.roots.len()];
        for item in copy.items() {
            left[item.root as usize] += 1;
        }
        Self {
            copy,
            crew: Crew::new(links, work.stop()),
            places: target.into_iter().map(|target| (None, target)).collect(),
            sources: Folders::new(),
            flow,
            work,
            is_out: vec![false; copy.items().len()],
            made: vec![None; copy.items().len()],
            left,
            later: Vec::new(),
            unclear: Vec::new(),
            is_lost: false,
        }
    }

    /// The folder with this number on a server, or the target folder.
    fn place(&mut self, folder: Option<u32>) -> Result<Arc<Watched>, Fault> {
        let named = &self.copy.named;
        find_folder(
            &mut self.places,
            self.copy.items(),
            folder,
            |number, above| {
                let above = above.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
                Ok(match named.scan.leads(number, named.new_names()) {
                    Some(Leads::To(real)) => Watched::planned(real.clone(), None, None),
                    leads => above.inside(named.target_on_server(number)?, leads),
                })
            },
        )
    }

    /// The folder that an item comes from, when its copy stays on its server.
    fn source_of(&mut self, item: u32) -> Result<Option<Arc<Watched>>, Fault> {
        let scan = &self.copy.named.scan;
        let (Some(chosen), parent) = (scan.origin_folder(item), scan.items[item as usize].parent)
        else {
            return Ok(None);
        };
        if parent.is_none() {
            return Ok(Some(chosen.clone()));
        }
        let make = |number, above: Option<&Watched>| scan.source_folder(number, above);
        find_folder(&mut self.sources, &scan.items, parent, make).map(Some)
    }

    /// The folder on a server that an item goes into.
    fn place_of(&mut self, item: u32) -> Result<Arc<Watched>, Fault> {
        self.place(self.copy.items()[item as usize].parent)
    }

    /// There is nothing more to do for an item.
    fn finish(&mut self, item: u32) {
        let root = self.copy.items()[item as usize].root as usize;
        self.left[root] -= 1;
        if self.left[root] == 0 {
            self.work.root_done();
        }
    }

    fn refuse(&mut self, item: u32, status: ItemStatus, reason: FaultCode) {
        self.is_out[item as usize] = true;
        self.work.record(About::Item(item), status, Some(reason));
        self.finish(item);
    }

    fn record(&mut self, (item, done): Done) {
        let WriteError { fault, left } = match done {
            Ok(Made::There { note, .. }) => {
                self.work
                    .record(About::Item(item), ItemStatus::Changed, note);
                return self.finish(item);
            }
            Ok(Made::Later) => return self.later.push((item, Action::Replace)),
            Err(error) => error,
        };
        self.crew.failed(&fault);
        let is_partly = match left {
            Left::Same => false,
            Left::Partly => true,
            Left::Unclear(file) => {
                self.is_out[item as usize] = true;
                return self.unclear.push(Unclear {
                    item,
                    fault,
                    file,
                    has_worked: None,
                });
            }
        };
        self.is_lost |= is_about_all(&fault);
        let reason = match is_partly {
            true => FaultCode::PartlyWritten,
            false => fault.code,
        };
        if !self.crew.is_given_up(&fault) {
            self.refuse(item, ItemStatus::Failed, reason);
        } else if is_partly {
            self.work
                .record(About::Item(item), ItemStatus::Failed, Some(reason));
        }
    }

    async fn end(mut self) -> Result<(), Fault> {
        let done = self.crew.end();
        self.clean_up().await;
        // As it has turned out the connection has only ended after everything.
        let is_all = !self.is_lost && self.left.iter().all(|left| *left == 0);
        match is_all {
            true => Ok(()),
            false => done,
        }
    }

    /// Tells what has become of everything that was not done to its end.
    async fn clean_up(&mut self) {
        let (flow, server) = (self.flow, &self.copy.route.to);
        let mut unclear = mem::take(&mut self.unclear);
        if let Some(server) = server
            && !flow.parts().is_empty()
        {
            let files = unclear.iter_mut();
            let files =
                files.filter_map(|item| Some((item.file.as_deref()?, &mut item.has_worked)));
            let look = look_after(&self.copy.hub, server.clone(), flow, files);
            let _ = timeout(CLEAN_UP, look).await;
        }
        for Unclear {
            item,
            fault,
            file,
            has_worked,
        } in unclear
        {
            let note = file.and_then(|file| file.note);
            match has_worked {
                Some(true) => {
                    let is_new = true;
                    self.record((item, Ok(Made::There { is_new, note })));
                }
                Some(false) => self.record((item, Err(fault.into()))),
                None => {
                    self.is_lost = true;
                    let (about, reason) = (About::Item(item), Some(fault.code));
                    self.work.record(about, ItemStatus::Unknown, reason);
                }
            }
        }
        // Nobody was able to remove these, or to look whether they are there.
        let mut left: Vec<_> = flow
            .left_here()
            .drain(..)
            .map(|part| part.to_string_lossy().into_owned())
            .collect();
        if let Some(Host { name, .. }) = server {
            let parts = flow.parts();
            let parts = parts.keys().map(ServerPath::show);
            left.extend(parts.map(|part| format!("sftp://{name}{part}")));
        }
        left.sort_unstable();
        for part in left {
            self.work.record(
                About::Other(part),
                ItemStatus::Failed,
                Some(FaultCode::PartLeft),
            );
        }
    }

    /// Whether one more may begin after those before it are done. Otherwise
    /// nothing begins any more.
    async fn has_room(&mut self, work: links::Work) -> bool {
        while !self.crew.has_room(work) {
            let Some(done) = self.crew.next().await else {
                return false;
            };
            self.folder_done(done);
        }
        true
    }

    /// Makes the folders, those above before those inside. What is left are the
    /// files.
    async fn make_folders(&mut self) -> Vec<(u32, Action)> {
        let mut files = Vec::new();
        let copy = self.copy;
        for level in &copy.named.scan.levels {
            for number in level.clone() {
                if !self.crew.goes_on() {
                    break;
                }
                let (item, number) = (&copy.items()[number], number as u32);
                if let Some(parent) = item.parent
                    && self.is_out[parent as usize]
                {
                    self.is_out[number as usize] = true;
                    self.finish(number);
                    continue;
                }
                if let Some(trouble) = item.trouble {
                    self.refuse(number, trouble.status, trouble.reason);
                    continue;
                }
                match (item.kind, copy.choice.action(&copy.named.scan, item)) {
                    (_, Action::Refuse) => {
                        let status = match copy.choice {
                            Choice::Skip => ItemStatus::Skipped,
                            _ => ItemStatus::Failed,
                        };
                        self.refuse(number, status, FaultCode::DestinationExists);
                    }
                    (Kind::Folder, Action::Make) => {
                        if self.has_room(Change).await {
                            let make = self.make_folder(number);
                            self.crew.begin(Change, number, make);
                        }
                    }
                    (Kind::Folder, _) => {
                        if self.has_room(Look).await {
                            let look = self.look_again(number);
                            self.crew.begin(Look, number, look);
                        }
                    }
                    (_, action) => files.push((number, action)),
                }
            }
            while let Some(done) = self.crew.next().await {
                self.folder_done(done);
            }
        }
        files
    }

    fn folder_done(&mut self, (item, done): Done) {
        if let Ok(Made::There { is_new: true, .. }) = done {
            let made = self
                .work
                .record(About::Item(item), ItemStatus::Changed, None);
            // It is not done before it has its permissions.
            match self.keeps_modes() {
                true => self.made[item as usize] = Some(made),
                false => self.finish(item),
            }
            return;
        }
        self.record((item, done));
    }

    /// Fails when a folder that others go into is another one than the person
    /// was asked about.
    fn look_again(
        &mut self,
        item: u32,
    ) -> impl Future<Output = Result<Made, WriteError>> + Send + use<> {
        let named = self.copy.named.clone();
        let session = self.crew.links.to().cloned();
        let itself = self.place(Some(item));
        async move {
            let (session, itself) = (session?, itself?);
            let path = named.target_on_server(item)?;
            let there = there_at(&session, &path, false);
            let (is_there, there) = join!(biased; itself.look(&session), there);
            if there? != named.scan.items[item as usize].there {
                return Err(changed().into());
            }
            is_there?;
            let (is_new, note) = (false, None);
            Ok(Made::There { is_new, note })
        }
    }

    /// Whatever has the name by then is not the folder.
    fn make_folder(
        &mut self,
        item: u32,
    ) -> impl Future<Output = Result<Made, WriteError>> + Send + use<> {
        let named = self.copy.named.clone();
        let stop = self.flow.stop().clone();
        let session = self.crew.links.to().ok().cloned();
        let places = (self.place_of(item), self.place(Some(item)));
        // Whoever makes a folder has to write into it, whatever is allowed in
        // the end.
        // And nobody else goes into it when nobody tells what is allowed.
        let mode = named.scan.items[item as usize].mode;
        let mode = mode.unwrap_or_default() & 0o777 | 0o700;
        let mode = self.keeps_modes().then_some(mode);
        async move {
            let Some(session) = session else {
                let folder = named.target_on_pc(item)?;
                let make = move || {
                    stop.check()?;
                    folder.make_folder()
                };
                let made = spawn_blocking(make).await;
                made.map_err(|_| Fault::new(FaultCode::IoError))??;
                return Ok(Made::new());
            };
            let (place, itself) = (places.0?, places.1?);
            let path = named.target_on_server(item)?;
            place.look(&session).await?;
            match changes::make_folder(&session, &path, mode, &stop).await {
                Ok(()) => {
                    itself.is_made(&session).await;
                    Ok(Made::new())
                }
                Err(error) => Err(refusal(&session, &path, error).await),
            }
        }
    }

    async fn copy_files(&mut self, files: Vec<(u32, Action)>) {
        self.copy_each(files, false).await;
        let later = mem::take(&mut self.later);
        if later.is_empty() || !self.crew.goes_on() {
            return;
        }
        let Ok(to) = self.crew.links.to().cloned() else {
            return;
        };
        // Nobody tells which names are those of one file. So only one job at a
        // time writes into files of a machine, and it knows which of its own look
        // the same. It has nothing else under way as long as it waits.
        let turn = to.turns.take([Key::in_place(&to)], self.flow.stop());
        let mut turn = pin!(turn);
        let turn = match timeout(WAITS, &mut turn).await {
            Ok(turn) => turn,
            // Whoever looks at the list wants to know why nothing goes on.
            Err(_) => {
                self.work.waits(true);
                let turn = turn.await;
                self.work.waits(false);
                turn
            }
        };
        if let Ok(_turn) = turn {
            self.copy_each(later, true).await;
        }
    }

    async fn copy_each(&mut self, files: Vec<(u32, Action)>, in_place: bool) {
        let is_small = |(item, _): &&(u32, Action)| {
            let size = self.copy.items()[*item as usize].size;
            size.is_none_or(|size| size <= SMALL)
        };
        let (small, large): (Vec<_>, Vec<_>) = files.iter().partition(is_small);
        let (mut small, mut large) = (small.into_iter(), large.into_iter());
        let mut large_one = None;
        loop {
            while self.crew.has_room(Change)
                && let Some((item, action)) = small.next()
            {
                let copy = self.copy_file(item, action, in_place);
                self.crew.begin(Change, item, copy);
            }
            if self.crew.goes_on()
                && large_one.is_none()
                && let Some((item, action)) = large.next()
            {
                large_one = Some(item);
                let copy = self.copy_file(item, action, in_place);
                self.crew.begin_large(item, copy);
            }
            let Some(done) = self.crew.next().await else {
                return;
            };
            if large_one == Some(done.0) {
                large_one = None;
            }
            self.record(done);
        }
    }

    fn copy_file(
        &mut self,
        number: u32,
        action: Action,
        in_place: bool,
    ) -> impl Future<Output = Result<Made, WriteError>> + Send + use<> {
        let named = self.copy.named.clone();
        let flow = self.flow.clone();
        let from = self.crew.links.from().ok().cloned();
        let to = self.crew.links.to().ok().cloned();
        let (source, place) = (self.source_of(number), self.place_of(number));
        let is_new = action == Action::Make;
        async move {
            let copy = async {
                let item = &named.scan.items[number as usize];
                let there = match action {
                    Action::Replace => &item.there,
                    _ => &There::Nothing,
                };
                let source = match from {
                    None => Source::Pc(named.scan.source_on_pc(number)?),
                    Some(session) => Source::Server {
                        session,
                        path: named.scan.source_on_server(number)?,
                        size: item.size,
                        mode: item.mode,
                        place: source?,
                    },
                };
                let Some(to) = to else {
                    let target = named.target_on_pc(number)?;
                    let shown = PathBuf::from(named.destination(number).unwrap_or_default());
                    let note = fetch(&flow, &source, target, &shown).await?;
                    return Ok(Made::There { is_new, note });
                };
                let (place, target) = (place?, named.target_on_server(number)?);
                if item.kind == Kind::Link {
                    // Only such a copy has them.
                    let Source::Server {
                        path,
                        place: Some(from),
                        ..
                    } = &source
                    else {
                        return Err(Fault::new(FaultCode::InvalidRequest).into());
                    };
                    put_link(&flow, &to, (path, from), &target, &place, there).await?;
                    return Ok(Made::There { is_new, note: None });
                }
                let put = put(&flow, &source, &to, &target, &place, there, in_place);
                Ok(match put.await? {
                    Put::Done { note, .. } => Made::There { is_new, note },
                    Put::Later => Made::Later,
                })
            };
            copy.await
        }
    }

    /// Whether new folders get the permissions of those they are copies of.
    /// Windows has other ones.
    fn keeps_modes(&self) -> bool {
        let links = [self.crew.links.from(), self.crew.links.to()];
        let mut links = links.into_iter();
        links.all(|link| link.is_ok_and(|session| !session.has_windows))
    }

    /// Gives the new folders on a server the permissions of those they are
    /// copies of. Those inside come before those above, which can be closed
    /// after that.
    async fn set_modes(&mut self) {
        self.set_each_mode().await;
        // Nobody takes one of these for a whole copy.
        for made in self.made.iter_mut().filter_map(Option::take) {
            self.work.note(made, FaultCode::NotAllKept);
        }
    }

    async fn set_each_mode(&mut self) {
        let Ok(to) = self.crew.links.to().cloned() else {
            return;
        };
        for level in self.copy.named.scan.levels.iter().rev() {
            for item in level.clone() {
                if self.made[item].is_none() {
                    continue;
                }
                let number = item as u32;
                let path = self.copy.named.target_on_server(number);
                let mode = self.copy.items()[item].mode;
                let Some((path, mode)) = path.ok().zip(mode) else {
                    // Nobody tells which ones it should have.
                    self.mode_set((number, Err(Fault::new(FaultCode::NotAllKept).into())));
                    continue;
                };
                while !self.crew.has_room(Change) {
                    let Some(done) = self.crew.next().await else {
                        return;
                    };
                    self.mode_set(done);
                }
                let (session, stop) = (to.clone(), self.flow.stop().clone());
                let itself = self.place(Some(number));
                self.crew.begin(Change, number, async move {
                    let itself = itself?;
                    let set = set_mode(&session, &itself, &path, mode, &stop).await;
                    set.map(|()| Made::new()).map_err(WriteError::from)
                });
            }
            while let Some(done) = self.crew.next().await {
                self.mode_set(done);
            }
        }
    }

    /// It is not worth a failure when a folder does not get its permissions, but
    /// it is told. It is one when the folder is gone.
    fn mode_set(&mut self, (item, done): Done) {
        let fault = done.err().map(|error| error.fault);
        if let Some(fault) = &fault {
            self.crew.failed(fault);
            // Another try could still do it.
            if fault.code == FaultCode::Cancelled || is_about_all(fault) {
                return;
            }
        }
        if let Some(made) = self.made[item as usize].take() {
            match fault.map(|fault| fault.code) {
                None => {}
                Some(code @ (FaultCode::NotFound | FaultCode::RemoteChanged)) => {
                    self.work.lost(made, code);
                }
                Some(_) => self.work.note(made, FaultCode::NotAllKept),
            }
            self.finish(item);
        }
    }
}

/// Gives a new folder the permissions `mode`. It keeps the marks that it has
/// from the folder above.
async fn set_mode(
    session: &Arc<Session>,
    itself: &Watched,
    path: &ServerPath,
    mode: u32,
    stop: &Stop,
) -> Result<(), Fault> {
    let folder = Permissions {
        session,
        place: itself,
        path,
        kind: EntryKind::Folder,
        says: None,
    };
    let to = |now: Option<u32>| Some(now.unwrap_or_default() & 0o7_000 | mode & 0o777);
    match folder.change(to, stop).await {
        Ok(modes::Change::Partly) => Err(Fault::new(FaultCode::NotAllKept)),
        Ok(_) => Ok(()),
        Err(error) => Err(error.fault),
    }
}

/// Removes the files that did not become whole and are still there, and finds
/// out whether those that nobody has heard of have got their names. It takes a
/// new connection if that needs nobody.
pub(super) async fn look_after(
    hub: &RemoteHub,
    server: Host,
    flow: &Flow,
    unheard: impl Iterator<Item = (&Unheard, &mut Option<bool>)>,
) -> Result<(), Fault> {
    let links = Links::to_work(hub, &Route::only(server)).await?;
    let session = links.to()?;
    let mut parts = flow.parts().clone();
    for (file, has_worked) in unheard {
        parts.remove(&file.part);
        *has_worked = file.settle(session, flow).await.unwrap_or_default();
    }
    for (part, ours) in parts {
        let removed = remove_ours(session, &part, &ours).await;
        if removed.is_ok_and(|removal| removal != Removal::Other) {
            flow.parts().remove(&part);
        }
    }
    Ok(())
}
