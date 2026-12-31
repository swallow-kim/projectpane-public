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
    links::{Crew, Links, Route, Work::Change},
    logins::Session,
    paths::ServerPath,
    replace::{RemoteStamp, Source, WriteError, put, put_link, refusal},
    scan::{Item, Kind, Scan, Sources, Target, There, folded, scan, there_at},
    sftp::{Opened, all_names, fault, room},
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
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::Duration,
};
use tokio::{sync::watch, task::spawn_blocking, time::timeout};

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
    /// Folders become one, and whatever else is there stays.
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
        let (stop, mut stopped) = watch::channel(false);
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
            // Also when it is dropped.
            _ = stopped.wait_for(|stop| *stop) => Err(Fault::new(FaultCode::Cancelled)),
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
        let Route { from, to } = &ready.route;
        let server = to.as_ref().or(from.as_ref());
        let new = NewJob {
            id: id.to_owned(),
            kind: ready.kind,
            server: server
                .cloned()
                .ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?,
            roots: ready.scan.roots.len(),
            bytes: total(&ready.scan),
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
        let mut plan = Self {
            id,
            files: 0,
            folders: 0,
            bytes: total(scan),
            conflict_count: 0,
            conflicts: Vec::new(),
            skipped_count: 0,
        };
        for (number, item) in scan.items.iter().enumerate() {
            if item.trouble.is_some() {
                plan.skipped_count += 1;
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

/// How much there is to copy. A server can say anything.
fn total(scan: &Scan) -> u64 {
    let items = scan.items.iter().filter(|item| item.trouble.is_none());
    items.fold(0, |sum, item| sum.saturating_add(item.size))
}

/// Connects to the servers and looks at everything there.
async fn look(
    hub: &RemoteHub,
    request: TransferRequest,
    stopped: watch::Receiver<bool>,
) -> Result<Ready, Fault> {
    let server_of = |paths: &[RemotePath]| {
        let server = paths.first().map(RemotePath::server);
        let is_one = paths.iter().all(|path| Some(path.server()) == server);
        let server = server.filter(|_| is_one).cloned();
        server.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))
    };
    let (kind, from, to) = match &request {
        TransferRequest::Upload { sources, target } => {
            if sources.is_empty() {
                return Err(Fault::new(FaultCode::InvalidRequest));
            }
            (JobKind::Upload, None, Some(target.server().clone()))
        }
        TransferRequest::Download { sources, .. } => {
            (JobKind::Download, Some(server_of(sources)?), None)
        }
        TransferRequest::ServerCopy { sources, target } => (
            JobKind::ServerCopy,
            Some(server_of(sources)?),
            Some(target.server().clone()),
        ),
    };
    let route = Route { from, to };
    let mut links = Links::to_work(hub, &route).await?;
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
    let scan = links.answer(hub, scan(sources, target, stopped)).await?;
    let scan = Arc::new(scan);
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
        self.scan
            .target
            .on_server(self.scan.way(item, self.new_names()))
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
#[derive(Clone, Copy)]
enum Action {
    Make,
    /// The folder is there.
    Merge,
    Replace(There),
    Refuse,
}

impl Copy {
    async fn run(&self, work: &Work) -> Result<(), Fault> {
        let prepare = async {
            let mut links = Links::to_work(&self.hub, &self.route).await?;
            let to = links.to().ok().cloned();
            let new = links.answer(&self.hub, self.new_names(to)).await?;
            Ok::<_, Fault>((links, new))
        };
        let mut stopped = work.stopped();
        let (links, new) = tokio::select! {
            ready = prepare => ready?,
            _ = stopped.wait_for(|stop| *stop) => {
                return Err(Fault::new(FaultCode::Cancelled));
            }
        };
        let _ = self.named.new.set(new);
        let flow = Arc::new(Flow::new(links.is_shared(), work.stopped()));
        work.shows(&flow);
        let mut copying = Copying::new(self, links, &flow, work);
        let files = copying.make_folders().await;
        copying.copy_files(files).await;
        copying.set_modes().await;
        let done = copying.crew.end();
        self.clean_up(&flow, work).await;
        done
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
            let is_taken = self.choice == Choice::NewName && item.there != There::Nothing;
            item.trouble.is_none() && (scan.in_place[*root] || is_taken)
        };
        if !chosen().any(|item| needs(&item)) {
            return Ok(names);
        }
        let has_windows = scan.has_windows;
        let folded = |name: &[u8]| folded(name, has_windows);
        let mut taken: HashSet<_> = match to {
            Some(session) => {
                let path = scan.target.on_server([].into_iter())?;
                let folder = Opened::folder(session, &path).await?;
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

    fn action(&self, item: &Item) -> Action {
        let is_renamed = self.named.new_names()[item.root as usize].is_some();
        let overwrites = self.choice == Choice::Overwrite;
        match (item.kind, item.there) {
            _ if is_renamed => Action::Make,
            (_, There::Nothing) => Action::Make,
            (Kind::Folder, There::Folder) => Action::Merge,
            (Kind::File, there @ There::File(_)) if overwrites => Action::Replace(there),
            (Kind::Link, there @ (There::File(_) | There::Link)) if overwrites => {
                Action::Replace(there)
            }
            _ => Action::Refuse,
        }
    }

    /// Removes the files that did not become whole and are still there, over a
    /// new connection if that needs nobody.
    async fn clean_up(&self, flow: &Flow, work: &Work) {
        let parts: Vec<_> = flow.parts().iter().cloned().collect();
        let Some(server) = self.route.to.as_ref().filter(|_| !parts.is_empty()) else {
            return;
        };
        let remove = async {
            let links = Links::to_work(&self.hub, &Route::only(server)).await?;
            for part in &parts {
                let removed = links.to()?.sftp.remove(part).await.map_err(fault);
                let is_gone = |fault: &Fault| fault.code == FaultCode::NotFound;
                if removed.as_ref().err().is_none_or(is_gone) {
                    flow.parts().remove(part);
                }
            }
            Ok::<_, Fault>(())
        };
        let _ = timeout(CLEAN_UP, remove).await;
        let mut left: Vec<_> = flow.parts().iter().cloned().collect();
        left.sort_unstable();
        for part in left {
            let address = format!("sftp://{server}{}", part.show());
            work.record(
                About::Other(address),
                ItemStatus::Failed,
                Some(FaultCode::PartLeft),
            );
        }
    }
}

/// The number of an item, and whether it is new there.
type Done = (u32, Result<bool, WriteError>);

/// A copy that goes on.
struct Copying<'a> {
    copy: &'a Copy,
    crew: Crew<Done>,
    flow: &'a Arc<Flow>,
    work: &'a Work,
    /// The items that are not copied, so that nothing in them is.
    is_out: Vec<bool>,
    /// The folders that are new.
    is_new: Vec<bool>,
    /// How many items of each chosen one are left.
    left: Vec<usize>,
}

impl<'a> Copying<'a> {
    fn new(copy: &'a Copy, links: Links, flow: &'a Arc<Flow>, work: &'a Work) -> Self {
        let mut left = vec![0; copy.named.scan.roots.len()];
        for item in copy.items() {
            left[item.root as usize] += 1;
        }
        Self {
            copy,
            crew: Crew::new(links, work.stopped()),
            flow,
            work,
            is_out: vec![false; copy.items().len()],
            is_new: vec![false; copy.items().len()],
            left,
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
        let Err(WriteError { fault, partial }) = done else {
            self.work
                .record(About::Item(item), ItemStatus::Changed, None);
            return self.finish(item);
        };
        self.crew.failed(&fault);
        let reason = match partial {
            true => FaultCode::PartlyWritten,
            false => fault.code,
        };
        if !self.crew.is_given_up(&fault) {
            self.refuse(item, ItemStatus::Failed, reason);
        } else if partial {
            self.work
                .record(About::Item(item), ItemStatus::Failed, Some(reason));
        }
    }

    /// Makes the folders, those above before those inside. What is left are the
    /// files.
    async fn make_folders(&mut self) -> Vec<(u32, Action)> {
        let mut files = Vec::new();
        for level in &self.copy.named.scan.levels {
            for number in level.clone() {
                if !self.crew.goes_on() {
                    break;
                }
                let copy = self.copy;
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
                match (item.kind, copy.action(item)) {
                    (_, Action::Refuse) => {
                        let status = match copy.choice {
                            Choice::Skip => ItemStatus::Skipped,
                            _ => ItemStatus::Failed,
                        };
                        self.refuse(number, status, FaultCode::DestinationExists);
                    }
                    (Kind::Folder, Action::Make) => {
                        while !self.crew.has_room(Change)
                            && let Some(done) = self.crew.next().await
                        {
                            self.folder_done(done);
                        }
                        let make = self.make_folder(number);
                        self.crew.begin(Change, async move { (number, make.await) });
                    }
                    (Kind::Folder, _) => self.record((number, Ok(false))),
                    (_, action) => files.push((number, action)),
                }
            }
            while let Some(done) = self.crew.next().await {
                self.folder_done(done);
            }
        }
        files
    }

    fn folder_done(&mut self, done: Done) {
        self.is_new[done.0 as usize] = matches!(done.1, Ok(true));
        self.record(done);
    }

    fn make_folder(
        &self,
        item: u32,
    ) -> impl Future<Output = Result<bool, WriteError>> + Send + 'static {
        let named = self.copy.named.clone();
        let session = self.crew.links.to().ok().cloned();
        // Whoever makes a folder has to write into it, whatever is allowed in
        // the end.
        let mode = named.scan.items[item as usize].mode & 0o777 | 0o700;
        let mode = self.keeps_modes().then_some(mode);
        async move {
            let Some(session) = session else {
                let path = named.target_on_pc(item)?;
                let made = spawn_blocking(move || match fs::create_dir(&path) {
                    // It has come up meanwhile.
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                        let there = fs::symlink_metadata(&path);
                        match there.is_ok_and(|there| there.is_dir()) {
                            true => Ok(false),
                            false => Err(Fault::new(FaultCode::DestinationExists)),
                        }
                    }
                    made => made.map(|()| true).map_err(Fault::from),
                });
                return Ok(made.await.map_err(|_| Fault::new(FaultCode::IoError))??);
            };
            let path = named.target_on_server(item)?;
            let attributes = FileAttributes {
                permissions: mode,
                ..FileAttributes::empty()
            };
            let Err(error) = session.sftp.mkdir(&path, attributes).await else {
                return Ok(true);
            };
            let refused = refusal(&session, &path, error).await;
            if refused.code == FaultCode::DestinationExists
                && there_at(&session, &path, false).await? == There::Folder
            {
                return Ok(false);
            }
            Err(refused.into())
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
            let there = match action {
                Action::Replace(there) => there,
                _ => There::Nothing,
            };
            let copy = async {
                let item = &named.scan.items[number as usize];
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
                    return Ok(put_link(&flow, &to, path, &target, there).await?);
                }
                let expected: Option<RemoteStamp> = match there {
                    There::File(stamp) => Some(stamp),
                    _ => None,
                };
                put(&flow, &source, &to, &target, expected).await.map(drop)
            };
            (number, copy.await.map(|()| there == There::Nothing))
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
    /// after that. It is not worth a failure.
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
        for level in self.copy.named.scan.levels.iter().rev() {
            for item in level.clone() {
                if !self.is_new[item] {
                    continue;
                }
                let mode = self.copy.items()[item].mode & 0o777;
                let Ok(path) = self.copy.named.target_on_server(item as u32) else {
                    continue;
                };
                let attributes = FileAttributes {
                    permissions: Some(mode),
                    ..FileAttributes::empty()
                };
                while !self.crew.has_room(Change) {
                    if self.crew.next().await.is_none() {
                        return;
                    }
                }
                let session = to.clone();
                self.crew.begin(Change, async move {
                    let _ = session.sftp.setstat(&path, attributes).await;
                    (item as u32, Ok(true))
                });
            }
            while self.crew.next().await.is_some() {}
        }
    }
}
