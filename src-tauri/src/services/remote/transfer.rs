//! Copies files and folders to, from and between servers.
//!
//! A plan comes first. It says how much there is and which names are taken, so
//! that the person is asked once, before anything has changed. The copy itself
//! goes on as a job, whatever becomes of the single files.
use super::{
    RemoteHub,
    fetch::fetch,
    files::Flow,
    jobs::{About, Items, NewJob, RemoteJobs, Work},
    links::{
        self, Crew, Host, Links, Route,
        Work::{Change, Look},
    },
    logins::Session,
    names::{Left, Unheard, WriteError, refusal},
    paths::ServerPath,
    replace::{put, put_link},
    scan::{Item, Kind, Scan, Sources, Target, There, folded, scan, there_at},
    sftp::{Opened, all_names, fault, is_about_all, room},
    source::Source,
    turns::Stop,
};
use crate::{
    domain::{
        Fault, FaultCode,
        operations::{ItemStatus, valid_token},
        remote::RemotePath,
    },
    services::copy_jobs::{JobKind, NameLanguage, Units, new_name},
};
use russh_sftp::protocol::FileAttributes;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::ErrorKind,
    mem,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::Duration,
};
use tokio::{join, sync::watch, task::spawn_blocking, time::timeout};

/// As many plans wait for an answer of the person. The oldest one goes first.
const PLANS: usize = 4;
/// As many of the names that are taken are told.
const TOLD: usize = 100;
/// Larger files need many requests by themselves, so they come one by one.
const SMALL: u64 = 255 << 10;
/// How long it may take to connect again only to clean up.
const CLEAN_UP: Duration = Duration::from_secs(20);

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
    state: State,
}

enum State {
    /// Everything is still being looked at. True ends that.
    Looking(watch::Sender<bool>),
    Ready(Ready),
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
    /// it as well.
    pub async fn plan(&self, id: String, request: TransferRequest) -> Result<TransferPlan, Fault> {
        let (stop, stopped) = watch::channel(false);
        let stopped = Stop::when(stopped);
        {
            let mut plans = self.lock();
            let is_known = plans.iter().any(|plan| plan.id == id) || self.0.jobs.has(&id);
            if !valid_token(&id) || is_known {
                return Err(Fault::new(FaultCode::InvalidRequest));
            }
            if plans.len() == PLANS {
                plans.remove(0);
            }
            plans.push(Plan {
                id: id.clone(),
                state: State::Looking(stop),
            });
        }
        let look = look(&self.0.hub, request, stopped.clone());
        let ready = tokio::select! {
            ready = look => ready,
            fault = stopped.comes() => Err(fault),
        };
        let mut plans = self.lock();
        let Some(place) = plans.iter().position(|plan| plan.id == id) else {
            return Err(Fault::new(FaultCode::Cancelled));
        };
        match ready {
            Ok(ready) => {
                let plan = TransferPlan::of(id, &ready.scan);
                plans[place].state = State::Ready(ready);
                Ok(plan)
            }
            Err(fault) => {
                plans.remove(place);
                Err(fault)
            }
        }
    }

    /// Nothing will come of a plan, or of what is still being looked at.
    pub fn give_up(&self, id: &str) {
        self.lock().retain(|plan| {
            if let State::Looking(stop) = &plan.state
                && plan.id == id
            {
                stop.send_replace(true);
            }
            plan.id != id
        });
    }

    /// Copies everything in a plan, which is used up by that.
    pub fn start(&self, id: &str, choice: Choice, language: NameLanguage) -> Result<(), Fault> {
        let mut plans = self.lock();
        let ready = plans.iter().enumerate().find_map(|(place, plan)| {
            let State::Ready(ready) = &plan.state else {
                return None;
            };
            (plan.id == id).then(|| (place, ready.clone()))
        });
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
    items.fold(0, |sum, (item, _)| sum.saturating_add(item.size))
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

    fn target_on_pc(&self, item: u32) -> Result<PathBuf, Fault> {
        self.scan
            .target
            .on_pc(self.scan.way(item, self.new_names()))
    }

    fn target_on_server(&self, item: u32) -> Result<ServerPath, Fault> {
        self.scan.target_on_server(item, self.new_names())
    }
}

impl Items for Named {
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
        let prepare = async {
            let mut links = Links::to_work(&self.hub, &self.route).await?;
            let to = links.to().ok().cloned();
            let find = async {
                if let Some(session) = &to {
                    self.named.scan.is_there(session).await?;
                }
                self.new_names(to).await
            };
            let new = links.answer(&self.hub, find).await?;
            Ok::<_, Fault>((links, new))
        };
        let stop = work.stop();
        let (links, new) = tokio::select! {
            ready = prepare => ready?,
            fault = stop.comes() => return Err(fault),
        };
        let _ = self.named.new.set(new);
        let flow = Arc::new(Flow::new(links.is_shared(), stop));
        work.shows(&flow);
        let mut copying = Copying::new(self, links, &flow, work);
        let files = copying.make_folders().await;
        copying.copy_files(files).await;
        copying.set_modes().await;
        copying.end().await
    }

    fn items(&self) -> &[Item] {
        &self.named.scan.items
    }

    /// Gives other names to chosen ones whose own name is taken.
    async fn new_names(&self, to: Option<Arc<Session>>) -> Result<Vec<Option<String>>, Fault> {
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
                let folder = Opened::folder(session, folder).await?;
                let (names, _) = all_names(folder, 8, &room()).await?;
                names.iter().map(|row| folded(&row.name)).collect()
            }
            None => {
                let path = scan.target.on_pc([].into_iter())?;
                let read = move || -> std::io::Result<Vec<_>> {
                    let entries = fs::read_dir(path)?;
                    entries.map(|entry| Ok(entry?.file_name())).collect()
                };
                let read = spawn_blocking(read).await;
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

/// An item that is there now.
struct Made {
    is_new: bool,
    /// What is amiss with it.
    note: Option<FaultCode>,
}

impl Made {
    fn new() -> Self {
        let (is_new, note) = (true, None);
        Self { is_new, note }
    }
}

/// An item of which nobody has heard whether it was done.
struct Unclear {
    item: u32,
    fault: Fault,
    /// When it can be found out afterwards.
    file: Option<Unheard>,
    has_worked: Option<bool>,
}

/// A copy that goes on.
struct Copying<'a> {
    copy: &'a Copy,
    crew: Crew<Done>,
    flow: &'a Arc<Flow>,
    work: &'a Work,
    /// The items that are not copied, so that nothing in them is.
    is_out: Vec<bool>,
    /// The numbers of the outcomes of the folders that are new.
    made: Vec<Option<usize>>,
    /// How many items of each chosen one are left.
    left: Vec<usize>,
    unclear: Vec<Unclear>,
    /// Something has failed only because the connection has ended.
    is_lost: bool,
}

impl<'a> Copying<'a> {
    fn new(copy: &'a Copy, links: Links, flow: &'a Arc<Flow>, work: &'a Work) -> Self {
        let mut left = vec![0; copy.named.scan.roots.len()];
        for item in copy.items() {
            left[item.root as usize] += 1;
        }
        Self {
            copy,
            crew: Crew::new(links, work.stop()),
            flow,
            work,
            is_out: vec![false; copy.items().len()],
            made: vec![None; copy.items().len()],
            left,
            unclear: Vec::new(),
            is_lost: false,
        }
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
            Ok(Made { note, .. }) => {
                self.work
                    .record(About::Item(item), ItemStatus::Changed, note);
                return self.finish(item);
            }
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
        let flow = self.flow;
        let Some(server) = &self.copy.route.to else {
            return;
        };
        let mut unclear = mem::take(&mut self.unclear);
        if !flow.parts().is_empty() {
            let look = look_after(&self.copy.hub, server.clone(), flow, &mut unclear);
            let _ = timeout(CLEAN_UP, look).await;
        }
        for Unclear {
            item,
            fault,
            file,
            has_worked,
        } in unclear
        {
            if let Some(file) = file {
                // If it is still there nobody knows.
                flow.parts().remove(&file.part);
            }
            match has_worked {
                Some(true) => self.record((item, Ok(Made::new()))),
                Some(false) => self.record((item, Err(fault.into()))),
                None => {
                    self.is_lost = true;
                    let (about, reason) = (About::Item(item), Some(fault.code));
                    self.work.record(about, ItemStatus::Unknown, reason);
                }
            }
        }
        let mut left: Vec<_> = flow.parts().iter().cloned().collect();
        left.sort_unstable();
        for part in left {
            let address = format!("sftp://{}{}", server.name, part.show());
            self.work.record(
                About::Other(address),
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
                            self.crew.begin(Change, async move { (number, make.await) });
                        }
                    }
                    (Kind::Folder, _) => {
                        if self.has_room(Look).await {
                            let look = self.look_again(number);
                            self.crew.begin(Look, async move { (number, look.await) });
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
        if let Ok(Made { is_new: true, .. }) = done {
            let made = self
                .work
                .record(About::Item(item), ItemStatus::Changed, None);
            self.made[item as usize] = Some(made);
            return self.finish(item);
        }
        self.record((item, done));
    }

    /// Fails when a folder that others go into is another one than the person
    /// was asked about.
    fn look_again(
        &self,
        item: u32,
    ) -> impl Future<Output = Result<Made, WriteError>> + Send + use<> {
        let named = self.copy.named.clone();
        let session = self.crew.links.to().cloned();
        async move {
            let path = named.target_on_server(item)?;
            let there = there_at(&*session?, &path, false).await?;
            if there != named.scan.items[item as usize].there {
                return Err(Fault::new(FaultCode::RemoteChanged).into());
            }
            let (is_new, note) = (false, None);
            Ok(Made { is_new, note })
        }
    }

    /// Whatever has the name by then is not the folder.
    fn make_folder(
        &self,
        item: u32,
    ) -> impl Future<Output = Result<Made, WriteError>> + Send + use<> {
        let named = self.copy.named.clone();
        let stop = self.flow.stop().clone();
        let session = self.crew.links.to().ok().cloned();
        // Whoever makes a folder has to write into it, whatever is allowed in
        // the end.
        let mode = named.scan.items[item as usize].mode;
        let mode = mode.filter(|_| self.keeps_modes());
        let mode = mode.map(|mode| mode & 0o777 | 0o700);
        async move {
            let Some(session) = session else {
                let path = named.target_on_pc(item)?;
                let make = move || {
                    stop.check()?;
                    fs::create_dir(&path).map_err(|error| match error.kind() {
                        ErrorKind::AlreadyExists => Fault::new(FaultCode::DestinationExists),
                        _ => error.into(),
                    })
                };
                let made = spawn_blocking(make).await;
                made.map_err(|_| Fault::new(FaultCode::IoError))??;
                return Ok(Made::new());
            };
            let path = named.target_on_server(item)?;
            let attributes = FileAttributes {
                permissions: mode,
                ..FileAttributes::empty()
            };
            stop.check()?;
            match session.sftp.mkdir(&path, attributes).await {
                Ok(_) => Ok(Made::new()),
                Err(error) => Err(WriteError::after(refusal(&session, &path, error).await)),
            }
        }
    }

    async fn copy_files(&mut self, files: Vec<(u32, Action)>) {
        let is_small = |(item, _): &&(u32, Action)| self.copy.items()[*item as usize].size <= SMALL;
        let (small, large): (Vec<_>, Vec<_>) = files.iter().partition(is_small);
        let (mut small, mut large) = (small.into_iter(), large.into_iter());
        let mut large_one = None;
        loop {
            while self.crew.has_room(Change)
                && let Some((item, action)) = small.next()
            {
                let copy = self.copy_file(item, action);
                self.crew.begin(Change, copy);
            }
            if self.crew.goes_on()
                && large_one.is_none()
                && let Some((item, action)) = large.next()
            {
                large_one = Some(item);
                let copy = self.copy_file(item, action);
                self.crew.begin_beside(copy);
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

    fn copy_file(&self, number: u32, action: Action) -> impl Future<Output = Done> + Send + use<> {
        let named = self.copy.named.clone();
        let flow = self.flow.clone();
        let from = self.crew.links.from().ok().cloned();
        let to = self.crew.links.to().ok().cloned();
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
                        path: named.scan.source_on_server(number)?,
                        session,
                        size: item.size,
                        mode: item.mode,
                    },
                };
                let Some(to) = to else {
                    let target = named.target_on_pc(number)?;
                    return Ok(fetch(&flow, &source, target).await?);
                };
                let target = named.target_on_server(number)?;
                if let (Kind::Link, Source::Server { path, .. }) = (item.kind, &source) {
                    let link = put_link(&flow, &to, path, &target, there).await;
                    return link.map(|()| None);
                }
                put(&flow, &source, &to, &target, there).await
            };
            let is_new = action == Action::Make;
            (number, copy.await.map(|note| Made { is_new, note }))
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
    /// after that. It is not worth a failure, but it is told.
    async fn set_modes(&mut self) {
        let Some(to) = self
            .crew
            .links
            .to()
            .ok()
            .cloned()
            .filter(|_| self.keeps_modes())
        else {
            return;
        };
        if !self.crew.goes_on() {
            self.is_lost |= self.made.iter().any(Option::is_some);
            return;
        }
        for level in self.copy.named.scan.levels.iter().rev() {
            for item in level.clone() {
                let Some(made) = self.made[item] else {
                    continue;
                };
                let path = self.copy.named.target_on_server(item as u32);
                let mode = self.copy.items()[item].mode;
                let Some((path, mode)) = path.ok().zip(mode) else {
                    self.work.note(made, FaultCode::NotAllKept);
                    continue;
                };
                while !self.crew.has_room(Change) {
                    let Some(done) = self.crew.next().await else {
                        return;
                    };
                    self.mode_set(done);
                }
                let (session, stop) = (to.clone(), self.flow.stop().clone());
                self.crew.begin(Change, async move {
                    // Nobody takes the folder for a whole copy after a cancel.
                    let is_set = stop.has_come() || set_mode(&session, &path, mode & 0o777).await;
                    let note = (!is_set).then_some(FaultCode::NotAllKept);
                    (item as u32, Ok(Made { is_new: true, note }))
                });
            }
            while let Some(done) = self.crew.next().await {
                self.mode_set(done);
            }
        }
    }

    fn mode_set(&self, (item, done): Done) {
        if let (
            Some(made),
            Ok(Made {
                note: Some(note), ..
            }),
        ) = (self.made[item as usize], done)
        {
            self.work.note(made, note);
        }
    }
}

/// Tells whether the folder has these permissions after that, as far as the
/// server tells it.
async fn set_mode(session: &Session, path: &ServerPath, mode: u32) -> bool {
    let attributes = FileAttributes {
        permissions: Some(mode),
        ..FileAttributes::empty()
    };
    let set = session.sftp.setstat(path, attributes);
    if !session.answers_in_order() {
        return set.await.is_ok();
    }
    let (set, there) = join!(biased; set, session.sftp.lstat(path));
    let there = there.ok().and_then(|there| there.attrs.permissions);
    set.is_ok() && there.is_none_or(|there| there & 0o777 == mode)
}

/// Removes the files that did not become whole and are still there, and finds
/// out whether those that nobody has heard of have got their names. It takes a
/// new connection if that needs nobody.
async fn look_after(
    hub: &RemoteHub,
    server: Host,
    flow: &Flow,
    unclear: &mut [Unclear],
) -> Result<(), Fault> {
    let links = Links::to_work(hub, &Route::only(server)).await?;
    let session = links.to()?;
    for item in unclear {
        if let Some(file) = &item.file {
            item.has_worked = file.settle(session).await.ok();
        }
    }
    let parts: Vec<_> = flow.parts().iter().cloned().collect();
    for part in &parts {
        let removed = session.sftp.remove(part).await.map_err(fault);
        let is_gone = |fault: Fault| fault.code == FaultCode::NotFound;
        if removed.err().is_none_or(is_gone) {
            flow.parts().remove(part);
        }
    }
    Ok(())
}
