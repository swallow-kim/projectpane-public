//! Manages files on servers: makes new ones, gives them other names, places and
//! permissions, and removes them for good.
use super::{
    RemoteHub,
    jobs::{About, Items, NewJob, RemoteJobs, Work},
    links::{Crew, Links, Route},
    logins::Session,
    replace::{refusal, rename_new},
    scan::{
        Lies, MOST, find_itself, first, folded, is_in, name_refusal, real_folder, real_folders,
    },
    sftp::{Names, Opened, POSIX_RENAME, fault, is_about_all, stat},
    windows::Junctions,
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
use russh_sftp::protocol::{FileAttributes, OpenFlags, SftpString};
use serde::Deserialize;
use std::{collections::HashMap, sync::Arc};
use tokio::join;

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
        let path = SftpString::from(new.path());
        let make = |session: Arc<Session>| async move {
            let (sftp, attributes) = (&session.sftp, FileAttributes::empty());
            let made = match kind {
                NewKind::Folder => sftp.mkdir(&path, attributes).await.map(|_| None),
                NewKind::File => {
                    let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE;
                    sftp.open(&path, flags, attributes).await.map(Some)
                }
            };
            match made {
                Ok(None) => Ok(()),
                Ok(Some(file)) => sftp.close(file.handle).await.map(drop).map_err(fault),
                Err(error) => Err(refusal(&session, &path, error).await),
            }
        };
        self.hub.once(folder.server(), make).await?;
        Ok(new)
    }

    /// Gives something another name in its folder, unless something has it.
    pub async fn rename(&self, path: &RemotePath, name: &str) -> Result<RemotePath, Fault> {
        let folder = path.parent().ok_or_else(invalid)?;
        let new = named(&folder, name)?;
        if new.path() != path.path() {
            let (from, to) = (path.clone(), new.clone());
            let rename = |session: Arc<Session>| async move { put_at(&session, &from, &to).await };
            self.hub.once(path.server(), rename).await?;
        }
        Ok(new)
    }

    /// Moves files and folders into another folder of their server. Those whose
    /// name is taken there stay where they are.
    pub async fn move_into(
        &self,
        id: String,
        sources: Vec<RemotePath>,
        target: RemotePath,
    ) -> Result<(), Fault> {
        let server = one_server(&sources)?;
        if target.server() != server || sources.iter().any(|source| source.name().is_none()) {
            return Err(invalid());
        }
        let links = Links::to_work(&self.hub, &Route::only(server)).await?;
        let find = async {
            let session = links.to()?;
            let real = real_folder(session, &target).await?;
            find_itself(session, &sources, &real).await
        };
        let lies = self.answer(&links, find.await)?;
        let target = Some(target);
        let paths = sources;
        let (chosen, work) = self.begin(id, JobKind::ServerMove, Chosen { paths, target })?;
        let crew = Crew::new(&self.hub, links, work.stopped());
        tokio::spawn(async move {
            let failure = move_all(crew, &chosen, lies, &work).await.err();
            work.end(failure);
        });
        Ok(())
    }

    /// Removes files and folders for good, with everything in them. Of a link
    /// it is only the link.
    pub async fn delete(&self, id: String, paths: Vec<RemotePath>) -> Result<(), Fault> {
        let protected = || Fault::new(FaultCode::ProtectedFolder);
        let server = one_server(&paths)?;
        let names: Option<Vec<_>> = paths.iter().map(RemotePath::name).collect();
        let names = names.ok_or_else(protected)?;
        let is_drive = |path: &RemotePath| {
            let path = path.path().as_bytes();
            drive(path) == Some(path)
        };
        if paths.iter().any(is_drive) {
            return Err(protected());
        }
        let links = Links::to_work(&self.hub, &Route::only(server)).await?;
        let find = async {
            let session = links.to()?;
            let home = first(session.sftp.realpath(".").await.map_err(fault)?)?;
            let above = real_folders(session, &paths).await?;
            Ok((home, above, Junctions::beside(session, &paths[0]).await?))
        };
        let (home, above, junctions) = self.answer(&links, find.await)?;
        // Without the home folder nobody may be able to log in any more.
        let has_windows = paths.iter().any(RemotePath::has_drive);
        let home = folded(&home, has_windows);
        let mut real = above
            .iter()
            .zip(names)
            .map(|(above, name)| above.join(name));
        if real.any(|path| is_in(&home, &folded(&path, has_windows))) {
            return Err(protected());
        }
        self.walk(
            id,
            JobKind::ServerDelete,
            paths,
            Task::Remove(junctions),
            links,
        )
    }

    /// Changes the permissions, with `recursive` also of everything in the
    /// folders. A link that was chosen stands for what it leads to, and the
    /// others are left out.
    pub async fn set_mode(
        &self,
        id: String,
        paths: Vec<RemotePath>,
        change: ModeChange,
        recursive: bool,
    ) -> Result<(), Fault> {
        if !change.has_sense() {
            return Err(invalid());
        }
        let server = one_server(&paths)?;
        if paths.iter().any(RemotePath::has_drive) {
            // Windows has other ones, and only makes files read-only by these.
            return Err(Fault::new(FaultCode::UnsupportedProvider));
        }
        let links = Links::to_work(&self.hub, &Route::only(server)).await?;
        let task = Task::SetMode { change, recursive };
        self.walk(id, JobKind::ServerMode, paths, task, links)
    }

    /// An answer to what is asked before a job.
    fn answer<T>(&self, links: &Links, answer: Result<T, Fault>) -> Result<T, Fault> {
        if matches!(&answer, Err(fault) if fault.code == FaultCode::Timeout) {
            links.lose(&self.hub);
        }
        answer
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
        let crew = Crew::new(&self.hub, links, work.stopped());
        tokio::spawn(async move {
            let steps = (0..chosen.paths.len() as u32).rev().map(Step::Look);
            let walk = Walk {
                crew,
                session,
                steps: steps.collect(),
                chosen,
                task,
                work: &work,
                folders: HashMap::new(),
                count: 0,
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

/// Gives something another path on its server, where nothing is.
async fn put_at(session: &Arc<Session>, from: &RemotePath, to: &RemotePath) -> Result<(), Fault> {
    let (old, new) = (SftpString::from(from.path()), SftpString::from(to.path()));
    // Some servers would replace what is there.
    match session.sftp.lstat(&new).await.map_err(fault) {
        Err(fault) if fault.code != FaultCode::NotFound => return Err(fault),
        Err(_) => return rename_new(session, &old, &new).await,
        Ok(_) => {}
    }
    // Windows and macOS find a file also by its name in other letters. Then it
    // is this one, and has the name already for the usual way to rename it.
    let lower = |path: &RemotePath| path.path().to_lowercase();
    let is_itself = lower(from) == lower(to) && !is_listed(session, to).await?;
    if is_itself && session.extensions.contains_key(POSIX_RENAME) {
        let renamed = session.sftp.posix_rename(old, new).await;
        return renamed.map(drop).map_err(fault);
    }
    Err(Fault::new(FaultCode::DestinationExists))
}

/// Whether its folder has the name exactly so.
async fn is_listed(session: &Arc<Session>, path: &RemotePath) -> Result<bool, Fault> {
    let (folder, name) = path.parent().zip(path.name()).ok_or_else(invalid)?;
    let folder = Opened::folder(session.clone(), folder.path()).await?;
    let names = read(folder).await?;
    Ok(names.iter().any(|row| row.name == name.as_bytes()))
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
    fn source(&self, item: u32) -> String {
        self.paths[item as usize].to_string()
    }

    fn destination(&self, item: u32) -> Option<String> {
        Some(self.new_path(item)?.to_string())
    }
}

async fn move_all(
    mut crew: Crew<(u32, Result<(), Fault>)>,
    chosen: &Arc<Chosen>,
    lies: Vec<Lies>,
    work: &Work,
) -> Result<(), Fault> {
    let session = crew.links.to()?.clone();
    let mut items = (0..).zip(lies);
    let tell = |item, status, reason| {
        work.record(About::Item(item), status, reason);
        work.root_done();
    };
    loop {
        while crew.has_room(0)
            && let Some((item, lies)) = items.next()
        {
            match lies {
                Lies::Inside => tell(item, ItemStatus::Skipped, Some(FaultCode::SameFile)),
                Lies::Around => tell(item, ItemStatus::Failed, Some(FaultCode::IntoItself)),
                Lies::Elsewhere => {
                    let (chosen, session) = (chosen.clone(), session.clone());
                    crew.begin(async move {
                        let from = &chosen.paths[item as usize];
                        let moved = match chosen.new_path(item) {
                            Some(to) => put_at(&session, from, &to).await,
                            None => Err(Fault::new(FaultCode::NameNotAllowed)),
                        };
                        (item, moved)
                    });
                }
            }
        }
        let Some((item, moved)) = crew.next().await else {
            return crew.end();
        };
        match moved {
            Ok(()) => tell(item, ItemStatus::Changed, None),
            Err(fault) if is_about_all(&fault) => crew.failed(&fault),
            Err(fault) => tell(item, ItemStatus::Failed, Some(fault.code)),
        }
    }
}

// ------------------------------------------------- everything in the folders

/// What is done with each file, and with each folder after everything in it.
#[derive(Clone, Copy)]
enum Task {
    /// With this on a server with Windows.
    Remove(Option<Junctions>),
    SetMode {
        change: ModeChange,
        recursive: bool,
    },
}

/// A way through chosen files and folders.
struct Walk<'a> {
    crew: Crew<(Step, Result<Answer, Fault>)>,
    session: Arc<Session>,
    chosen: Arc<Chosen>,
    task: Task,
    work: &'a Work,
    /// What is to be done. The last goes first, so that a folder is done before
    /// the next one is read.
    steps: Vec<Step>,
    /// The folders that are not done yet, by their numbers.
    folders: HashMap<u32, Folder>,
    count: u32,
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
    path: SftpString,
    kind: EntryKind,
    mode: u32,
}

struct Folder {
    entry: Entry,
    /// How many of those in it are not done.
    left: usize,
    /// Something in it is still there.
    is_kept: bool,
    /// It has its new permissions already.
    is_changed: bool,
    /// There is something in it.
    is_full: bool,
    /// Why nobody knows what is in it.
    trouble: Option<Fault>,
}

enum Step {
    /// Asks what a chosen one is.
    Look(u32),
    /// Reads the names in a folder.
    Read(u32),
    /// Gives a folder its new permissions before it is read once more.
    Open(u32),
    /// Does it with a file or a link.
    File(Entry),
    /// Does it with a folder.
    Folder(u32),
}

/// What is asked of the server for a step.
enum Request {
    /// What is there, with `follow` at the end of a link.
    Look {
        path: SftpString,
        follow: bool,
    },
    /// The names in a folder.
    Read {
        path: SftpString,
        enter: Enter,
    },
    Remove {
        path: SftpString,
        kind: EntryKind,
        /// Only for Windows.
        mode: Option<u32>,
    },
    SetMode(SftpString, u32),
    Nothing,
    /// The server does not tell what would have to be known for it.
    Impossible,
}

/// Which folders are read.
enum Enter {
    Any,
    /// None that lead to another one.
    Itself(Option<Junctions>),
}

enum Answer {
    Done,
    Is(RemoteStat),
    Names(Vec<RemoteRow>),
}

impl Walk<'_> {
    async fn run(mut self) -> Result<(), Fault> {
        loop {
            while self.crew.has_room(0)
                && let Some(step) = self.steps.pop()
            {
                let answer = ask(self.session.clone(), self.request(&step));
                self.crew.begin(async move { (step, answer.await) });
            }
            let Some((step, answer)) = self.crew.next().await else {
                return self.crew.end();
            };
            match answer {
                Ok(answer) => self.answered(step, answer),
                Err(fault) if is_about_all(&fault) => self.crew.failed(&fault),
                Err(fault) => self.refused(step, fault),
            }
        }
    }

    fn request(&self, step: &Step) -> Request {
        match (step, self.task) {
            (Step::Look(item), task) => Request::Look {
                path: self.chosen.paths[*item as usize].path().into(),
                follow: !matches!(task, Task::Remove(_)),
            },
            (Step::File(entry), Task::Remove(junctions)) => entry.removed(junctions.is_some()),
            (Step::File(entry), Task::SetMode { change, .. }) => entry.changed(change),
            (Step::Read(number) | Step::Open(number) | Step::Folder(number), task) => {
                let Some(Folder { entry, .. }) = self.folders.get(number) else {
                    return Request::Nothing;
                };
                match (step, task) {
                    (Step::Read(_), task) => Request::Read {
                        path: entry.path.clone(),
                        enter: match task {
                            Task::Remove(junctions) => Enter::Itself(junctions),
                            Task::SetMode { .. } if entry.is_chosen() => Enter::Any,
                            Task::SetMode { .. } => Enter::Itself(None),
                        },
                    },
                    (_, Task::SetMode { change, .. }) => entry.changed(change),
                    (_, Task::Remove(junctions)) => entry.removed(junctions.is_some()),
                }
            }
        }
    }

    fn answered(&mut self, step: Step, answer: Answer) {
        match (step, answer) {
            (Step::Look(item), Answer::Is(told)) => {
                let above = Above::Nothing(item);
                let path = self.chosen.paths[item as usize].path().into();
                self.add(above, path, told);
            }
            (Step::Read(number), Answer::Names(names)) => self.go_in(number, names),
            (Step::Open(number), _) => {
                self.work.entry_done();
                if let Some(folder) = self.folders.get_mut(&number) {
                    folder.is_changed = true;
                }
                self.steps.push(Step::Read(number));
            }
            (Step::File(entry), _) => {
                self.work.entry_done();
                self.finish(entry.above, true);
            }
            (Step::Folder(number), _) => {
                if let Some(folder) = self.folders.remove(&number) {
                    self.work.entry_done();
                    self.close(folder);
                }
            }
            // The server has answered something else.
            (step, _) => self.refused(step, Fault::new(FaultCode::ProtocolError)),
        }
    }

    /// Something was found, and what is to be done with it comes next.
    fn add(&mut self, above: Above, path: SftpString, told: RemoteStat) {
        let entry = Entry {
            above,
            path,
            kind: told.kind,
            mode: told.mode,
        };
        let goes_in = !matches!(
            self.task,
            Task::SetMode {
                recursive: false,
                ..
            }
        );
        if told.kind != EntryKind::Folder || !goes_in {
            self.steps.push(Step::File(entry));
            return;
        }
        self.count += 1;
        self.folders.insert(
            self.count,
            Folder {
                entry,
                left: 0,
                is_kept: false,
                is_changed: false,
                is_full: false,
                trouble: None,
            },
        );
        self.steps.push(match self.task {
            // That is all for a junction. Nobody goes into one that has to stay.
            Task::Remove(Some(_)) => Step::Folder(self.count),
            _ => Step::Read(self.count),
        });
    }

    fn go_in(&mut self, number: u32, mut names: Vec<RemoteRow>) {
        let Some(folder) = self.folders.get_mut(&number) else {
            return;
        };
        if let Task::SetMode { .. } = self.task {
            // They have none of their own, and lead anywhere.
            names.retain(|row| row.stat.kind != EntryKind::Link);
        }
        folder.left = names.len();
        if names.is_empty() {
            return self.leave(number);
        }
        let path = folder.entry.path.clone();
        // The files go before the folders.
        names.sort_by_key(|row| row.stat.kind != EntryKind::Folder);
        for row in names {
            self.add(Above::Folder(number), path.join(row.name), row.stat);
        }
    }

    /// Everything in a folder is done.
    fn leave(&mut self, number: u32) {
        let Some(folder) = self.folders.get(&number) else {
            return;
        };
        let is_over = match self.task {
            Task::Remove(_) => folder.is_kept,
            Task::SetMode { .. } => folder.is_changed,
        };
        if !is_over {
            self.steps.push(Step::Folder(number));
        } else if let Some(folder) = self.folders.remove(&number) {
            self.close(folder);
        }
    }

    /// There is nothing more to do for a folder.
    fn close(&mut self, folder: Folder) {
        match (folder.trouble, self.task) {
            // It has been empty.
            (_, Task::Remove(_)) => self.finish(folder.entry.above, !folder.is_kept),
            (Some(fault), _) => self.fail(folder.entry, fault),
            (None, _) => self.finish(folder.entry.above, true),
        }
    }

    fn refused(&mut self, step: Step, fault: Fault) {
        match step {
            Step::Look(item) => {
                self.record(About::Item(item), fault);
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
                        change.of(folder.entry.mode) != folder.entry.mode & 0o7_777
                    }
                };
                if fault.code == FaultCode::AccessDenied && may_help && !folder.is_changed {
                    self.steps.push(Step::Open(number));
                    return;
                }
                folder.trouble = Some(fault);
                self.leave(number);
            }
            Step::Open(number) | Step::Folder(number) => {
                let Some(mut folder) = self.folders.remove(&number) else {
                    return;
                };
                // So says Windows about one that is not empty.
                let is_full = fault.code == FaultCode::IoError && !folder.is_full;
                if matches!(self.task, Task::Remove(Some(_))) && is_full {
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
        match entry.above {
            Above::Nothing(item) => self.record(About::Item(item), fault),
            Above::Folder(_) => {
                let server = self.chosen.paths[0].server();
                let path = show_name(&entry.path).0;
                self.record(About::Other(format!("sftp://{server}{path}")), fault);
            }
        }
        self.finish(entry.above, false);
    }

    fn record(&self, about: About, fault: Fault) {
        self.work
            .record(about, ItemStatus::Failed, Some(fault.code));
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
                let Some(folder) = self.folders.get_mut(&number) else {
                    return;
                };
                folder.left -= 1;
                folder.is_kept |= !is_done;
                if folder.left == 0 {
                    self.leave(number);
                }
            }
        }
    }
}

impl Entry {
    fn is_chosen(&self) -> bool {
        matches!(self.above, Above::Nothing(_))
    }

    fn removed(&self, has_windows: bool) -> Request {
        Request::Remove {
            path: self.path.clone(),
            kind: self.kind,
            mode: has_windows.then_some(self.mode),
        }
    }

    fn changed(&self, change: ModeChange) -> Request {
        match change.of(self.mode) {
            // Those that are to stay as they are would be lost.
            _ if self.mode == 0 => Request::Impossible,
            mode if mode == self.mode & 0o7_777 => Request::Nothing,
            mode => Request::SetMode(self.path.clone(), mode),
        }
    }
}

async fn ask(session: Arc<Session>, request: Request) -> Result<Answer, Fault> {
    let sftp = &session.sftp;
    let done = match request {
        Request::Nothing => return Ok(Answer::Done),
        Request::Impossible => return Err(Fault::new(FaultCode::UnsupportedProvider)),
        Request::Look { path, follow } => {
            let told = match follow {
                true => sftp.stat(path).await,
                false => sftp.lstat(path).await,
            };
            return Ok(Answer::Is(stat(&told.map_err(fault)?.attrs)));
        }
        Request::Read { path, enter } => {
            let folder = Opened::folder(session.clone(), &path).await?;
            let (may_enter, names) = join!(biased; check(&session, &path, enter), read(folder));
            may_enter?;
            return Ok(Answer::Names(names?));
        }
        Request::Remove { path, kind, mode } => remove(&session, &path, kind, mode).await,
        Request::SetMode(path, mode) => set_mode(&session, &path, mode).await,
    };
    done.map(|()| Answer::Done)
}

/// Something else can have put a link in the place of a folder meanwhile, and
/// nobody has chosen what is there.
async fn check(session: &Session, path: &SftpString, enter: Enter) -> Result<(), Fault> {
    let Enter::Itself(junctions) = enter else {
        return Ok(());
    };
    let told = session.sftp.lstat(path).await.map_err(fault)?;
    let is_other = match junctions {
        _ if stat(&told.attrs).kind != EntryKind::Folder => true,
        Some(junctions) => junctions.is_one(session, path).await?,
        None => false,
    };
    match is_other {
        true => Err(Fault::new(FaultCode::RemoteChanged)),
        false => Ok(()),
    }
}

async fn set_mode(session: &Session, path: &SftpString, mode: u32) -> Result<(), Fault> {
    let attributes = FileAttributes {
        permissions: Some(mode),
        ..FileAttributes::empty()
    };
    let set = session.sftp.setstat(path, attributes).await;
    set.map(drop).map_err(fault)
}

/// With the `mode` of a server with Windows it also removes what is marked as
/// read-only there, as on this PC, and links to folders.
async fn remove(
    session: &Session,
    path: &SftpString,
    kind: EntryKind,
    mode: Option<u32>,
) -> Result<(), Fault> {
    let remove = async |is_folder: bool| {
        let removed = match is_folder {
            true => session.sftp.rmdir(path).await,
            false => session.sftp.remove(path).await,
        };
        removed.map(drop).map_err(fault)
    };
    let is_folder = kind == EntryKind::Folder;
    let refused = match (remove(is_folder).await, mode) {
        (Err(refused), Some(mode)) if refused.code == FaultCode::AccessDenied => (refused, mode),
        (removed, _) => return removed,
    };
    let (refused, mode) = refused;
    if kind == EntryKind::Link {
        return remove(true).await.map_err(|_| refused);
    }
    if mode & 0o200 != 0
        || set_mode(session, path, mode & 0o7_777 | 0o200)
            .await
            .is_err()
    {
        return Err(refused);
    }
    let removed = remove(is_folder).await;
    if removed.is_err() {
        let _ = set_mode(session, path, mode & 0o7_777).await;
    }
    removed
}

/// All names in a folder. They are read before the first one is removed, as a
/// server can lose its place in the list by that.
async fn read(folder: Opened) -> Result<Vec<RemoteRow>, Fault> {
    let mut names = Names::of(folder, 4);
    let mut rows = Vec::new();
    while let Some(more) = names.next().await? {
        rows.extend(more);
        if rows.len() > MOST {
            return Err(Fault::new(FaultCode::ResourceLimit));
        }
    }
    Ok(rows)
}
