//! The part of the app that works on servers, with files on this PC that only
//! belong to the test.

// Each test file uses a part of this.
#![allow(dead_code)]

use std::{
    env,
    fs::{self, FileTimes},
    future::ready,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};

use projectpane_core::{
    domain::{
        Fault, FaultCode,
        operations::ItemStatus,
        remote::{RemotePath, SavedServer, ServerAuth, ServerName},
    },
    persistence::servers::ServerStore,
    platform::{credentials::Secret, file_operations::capture_source},
    services::{
        copy_jobs::{NameLanguage, OutcomeFilter, Snapshot},
        remote::{
            ConnectHow, RemoteHub,
            jobs::RemoteJobs,
            logins::LoginAnswer,
            manage::{ModeChange, RemoteFiles},
            transfer::{Choice, RemoteTransfers, TransferPlan, TransferRequest},
        },
    },
};
use tempfile::TempDir;
use tokio::time::timeout;

use crate::{
    credentials::MemoryCredentials,
    ssh_client::{self, HELPER, SOON, home, host, run, until},
    ssh_server::{self, TestServer},
};

/// More than one request can hold.
pub const LARGE: usize = 1_000_000;

/// Says in which folder the files of this PC are. So the same tests can run in a
/// shared folder, on a drive that stands for one, and in a folder of WSL. Those
/// with links fail in the last one, because Windows follows none there.
const ELSEWHERE: &str = "PROJECTPANE_TRANSFER_FIXTURE_PARENT";

pub struct App {
    pub hub: RemoteHub,
    pub jobs: RemoteJobs,
    pub transfers: RemoteTransfers,
    pub files: RemoteFiles,
    ids: AtomicUsize,
    /// A folder on this PC with the files of the test.
    pub pc: TempDir,
    home: TempDir,
    data: TempDir,
}

pub struct Done {
    pub job: Snapshot,
    /// The source, the target, what became of it and why.
    pub outcomes: Vec<(String, Option<String>, ItemStatus, Option<FaultCode>)>,
}

impl Done {
    /// Where the items with this status are now.
    pub fn of(&self, status: ItemStatus) -> Vec<&str> {
        let same = self.outcomes.iter().filter(|it| it.2 == status);
        same.map(|it| it.1.as_deref().unwrap()).collect()
    }

    pub fn sources(&self, status: ItemStatus) -> Vec<&str> {
        let same = self.outcomes.iter().filter(|it| it.2 == status);
        same.map(|it| &*it.0).collect()
    }

    /// The names of all that did not work, in order, and why.
    pub fn problems(&self) -> Vec<(&str, FaultCode)> {
        let why = self.reasons(|status| status != ItemStatus::Changed);
        let why = why.into_iter();
        why.map(|(name, reason)| (name, reason.expect("a reason")))
            .collect()
    }

    /// The names of all that have worked, but not in every way, and what is
    /// amiss.
    pub fn notes(&self) -> Vec<(&str, FaultCode)> {
        let why = self.reasons(|status| status == ItemStatus::Changed);
        let why = why.into_iter();
        why.filter_map(|(name, reason)| Some((name, reason?)))
            .collect()
    }

    fn reasons(&self, which: impl Fn(ItemStatus) -> bool) -> Vec<(&str, Option<FaultCode>)> {
        let those = self.outcomes.iter().filter(|it| which(it.2));
        let mut those: Vec<_> = those
            .map(|(source, _, _, reason)| {
                // On a server a name can have a backslash.
                let is_remote = source.starts_with("sftp://");
                let slash = if is_remote { '/' } else { '\\' };
                (source.rsplit(slash).next().unwrap(), *reason)
            })
            .collect();
        those.sort_by_key(|(name, _)| *name);
        those
    }
}

impl App {
    pub fn new<const N: usize>(servers: [(&str, &TestServer); N]) -> Self {
        let hosts = servers.map(|(name, server)| host(name, server));
        let home = home(&hosts.concat());
        let data = tempfile::tempdir().unwrap();
        let ssh = {
            let home = home.path().to_owned();
            move || Ok(ssh_client::client(&home, HELPER.into()))
        };
        let hub = RemoteHub::new(
            ssh,
            home.path().to_owned(),
            ServerStore::open(data.path()),
            Arc::<MemoryCredentials>::default(),
        );
        let jobs = RemoteJobs::default();
        Self {
            transfers: RemoteTransfers::new(hub.clone(), jobs.clone()),
            files: RemoteFiles::new(hub.clone(), jobs.clone()),
            jobs,
            hub,
            ids: AtomicUsize::default(),
            pc: env::var_os(ELSEWHERE)
                .map_or_else(tempfile::tempdir, tempfile::tempdir_in)
                .unwrap(),
            home,
            data,
        }
    }

    pub async fn log_in(&self, password: &str) {
        self.log_in_to("web", password).await;
    }

    pub async fn log_in_to(&self, server: &str, password: &str) {
        let (hub, server) = (self.hub.clone(), name(server));
        let person = tokio::spawn(async move { hub.connect(&server, ConnectHow::Ask).await });
        until(|| !self.hub.prompts().is_empty()).await;
        let answer = LoginAnswer {
            secret: Secret::new(password),
            save: false,
        };
        let id = self.hub.prompts().remove(0).id;
        self.hub.answer(&id, Some(answer)).unwrap();
        person.await.unwrap().unwrap();
    }

    /// As Windows tells it. The folder for temporary files can have a short name.
    pub fn pc(&self, path: &str) -> PathBuf {
        let path = path.replace('/', "\\");
        if env::var_os(ELSEWHERE).is_some() {
            return self.pc.path().join(path);
        }
        let real = fs::canonicalize(self.pc.path()).unwrap();
        let real = real.to_str().unwrap().strip_prefix(r"\\?\").unwrap();
        Path::new(real).join(path)
    }

    /// Writes a file on this PC, with the folders above it.
    pub fn file(&self, path: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.pc(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    pub fn read(&self, path: &str) -> Vec<u8> {
        fs::read(self.pc(path)).unwrap()
    }

    pub fn names(&self, folder: &str) -> Vec<String> {
        names(&self.pc(folder))
    }

    /// Everything on this PC that belongs to this app.
    pub fn all_files(&self) -> Vec<PathBuf> {
        let folders = [&self.pc, &self.home, &self.data];
        folders.iter().flat_map(|it| all_files(it.path())).collect()
    }

    pub fn up<P: AsRef<Path>, const N: usize>(
        &self,
        sources: [P; N],
        target: &str,
    ) -> TransferRequest {
        let sources = sources.map(|path| path.as_ref().to_owned());
        up_to(&format!("web{target}"), sources)
    }

    pub fn down<const N: usize>(&self, sources: [&str; N], target: &str) -> TransferRequest {
        fs::create_dir_all(self.pc(target)).unwrap();
        TransferRequest::Download {
            sources: sources.map(|path| on(&format!("web{path}"))).into(),
            target: self.pc(target),
        }
    }

    pub fn over<const N: usize>(&self, sources: [&str; N], target: &str) -> TransferRequest {
        TransferRequest::ServerCopy {
            sources: sources.map(on).into(),
            target: on(target),
        }
    }

    pub async fn plan(&self, request: TransferRequest) -> Result<TransferPlan, Fault> {
        self.plan_as(self.new_id(), request).await
    }

    pub async fn plan_as(
        &self,
        id: String,
        request: TransferRequest,
    ) -> Result<TransferPlan, Fault> {
        let plan = self.transfers.plan(id, |_| ready(Ok(request)));
        timeout(SOON, plan).await.expect("a plan soon")
    }

    /// Gives what is at `path` another name.
    pub async fn rename(&self, path: &RemotePath, name: &str) -> Result<RemotePath, Fault> {
        let folder = path.parent().unwrap();
        self.files.rename(&folder, path.name().unwrap(), name).await
    }

    pub fn new_id(&self) -> String {
        format!("job-{}", self.ids.fetch_add(1, Ordering::Relaxed))
    }

    pub fn begin(&self, plan: &TransferPlan, choice: Choice) -> Result<(), Fault> {
        self.transfers.start(&plan.id, choice, NameLanguage::Ko)
    }

    pub fn job(&self, id: &str) -> Snapshot {
        self.jobs.get(id).unwrap().job
    }

    pub async fn end(&self, id: &str) -> Done {
        until(|| !self.job(id).status.active()).await;
        let mut outcomes = Vec::new();
        loop {
            let offset = outcomes.len() as u64;
            let page = self.jobs.outcomes(id, offset, 128, OutcomeFilter::All);
            let page = page.unwrap();
            for item in page.items {
                outcomes.push((item.source, item.destination, item.status, item.reason));
            }
            if page.done {
                break;
            }
        }
        Done {
            job: self.job(id),
            outcomes,
        }
    }

    pub async fn start(&self, plan: &TransferPlan, choice: Choice) -> Done {
        self.begin(plan, choice).unwrap();
        self.end(&plan.id).await
    }

    pub async fn run(&self, request: TransferRequest, choice: Choice) -> Done {
        let plan = self.plan(request).await.unwrap();
        self.start(&plan, choice).await
    }

    pub async fn upload<P: AsRef<Path>, const N: usize>(
        &self,
        sources: [P; N],
        target: &str,
        choice: Choice,
    ) -> Done {
        self.run(self.up(sources, target), choice).await
    }

    pub async fn download<const N: usize>(
        &self,
        sources: [&str; N],
        target: &str,
        choice: Choice,
    ) -> Done {
        self.run(self.down(sources, target), choice).await
    }

    pub async fn copy<const N: usize>(
        &self,
        sources: [&str; N],
        target: &str,
        choice: Choice,
    ) -> Done {
        self.run(self.over(sources, target), choice).await
    }
}

/// Why something was refused.
pub fn code<T>(result: Result<T, Fault>) -> FaultCode {
    match result {
        Ok(_) => panic!("it has worked"),
        Err(fault) => fault.code,
    }
}

pub async fn move_into<const N: usize>(
    app: &App,
    sources: [&str; N],
    target: &str,
) -> Result<Done, Fault> {
    let id = app.new_id();
    let sources = sources.map(on).into();
    app.files.move_into(id.clone(), sources, on(target)).await?;
    Ok(app.end(&id).await)
}

pub async fn delete(app: &App, paths: impl IntoIterator<Item = &str>) -> Result<Done, Fault> {
    let id = app.new_id();
    let paths: Vec<_> = paths.into_iter().map(on).collect();
    app.files.delete(id.clone(), paths).await?;
    Ok(app.end(&id).await)
}

pub async fn set_mode<const N: usize>(
    app: &App,
    paths: [&str; N],
    set: u32,
    clear: u32,
    recursive: bool,
) -> Result<Done, Fault> {
    let id = app.new_id();
    let change = ModeChange { set, clear };
    let paths = Vec::from(paths.map(on));
    app.files
        .set_mode(id.clone(), paths, change, recursive)
        .await?;
    Ok(app.end(&id).await)
}

/// Makes a junction on this PC. There are none in the folders of WSL.
pub fn junction(path: &Path, target: &Path) {
    let (path, target) = (on_its_drive(path), on_its_drive(target));
    let mut make = Command::new("cmd");
    run(make.args(["/c", "mklink", "/J"]).arg(path).arg(target));
}

/// The app takes files of this PC as they were captured. On a drive that stands
/// for a shared folder they have another path then.
pub fn up_to(target: &str, sources: impl IntoIterator<Item = PathBuf>) -> TransferRequest {
    let is_elsewhere = env::var_os(ELSEWHERE).is_some();
    let captured = |path: PathBuf| {
        let source = is_elsewhere.then(|| capture_source(path.to_str().unwrap()));
        match source {
            Some(Ok(source)) => source.path.into(),
            _ => path,
        }
    };
    TransferRequest::Upload {
        sources: sources.into_iter().map(captured).collect(),
        target: on(target),
    }
}

/// Nobody can make a junction through a shared folder. This PC can, where it has
/// the folder.
fn on_its_drive(path: &Path) -> PathBuf {
    let folder = path.parent().and_then(Path::to_str).unwrap();
    let real = capture_source(folder).map(|folder| folder.path);
    let real = real.as_deref().unwrap_or(folder);
    let shared = real.strip_prefix(r"\\localhost\");
    match shared.and_then(|path| path.split_once(r"$\")) {
        Some((drive, folder)) => {
            let folder = PathBuf::from(format!(r"{drive}:\{folder}"));
            folder.join(path.file_name().unwrap())
        }
        None => path.to_owned(),
    }
}

/// Somebody moves the folder away and puts a junction in its place.
pub fn swap_for_junction(path: &Path, target: &Path) {
    let mut away = path.as_os_str().to_owned();
    away.push(".old");
    fs::rename(path, away).unwrap();
    junction(path, target);
}

/// Everything in a folder on this PC and in the folders there.
pub fn all_files(folder: &Path) -> Vec<PathBuf> {
    let mut left = vec![folder.to_owned()];
    let mut files = Vec::new();
    while let Some(path) = left.pop() {
        if path.is_dir() {
            left.extend(names(&path).iter().map(|name| path.join(name)));
        }
        files.push(path);
    }
    files
}

pub fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

/// An entry of the list with this name.
pub fn saved(name: &str, server: &TestServer) -> SavedServer {
    SavedServer {
        name: self::name(name),
        host: "127.0.0.1".into(),
        port: server.port,
        user: "tester".into(),
        start_path: String::new(),
        auth: ServerAuth::Auto,
    }
}

pub fn name(server: &str) -> ServerName {
    ServerName::parse(server).unwrap()
}

/// `web/srv` is `/srv` on the server `web`.
pub fn on(path: &str) -> RemotePath {
    let path = RemotePath::parse(&format!("sftp://{path}"));
    path.unwrap().unwrap()
}

/// Different in every place, so that no part of it can be somewhere else.
pub fn large() -> Vec<u8> {
    let numbers = 0..LARGE as u32 / 4;
    numbers.flat_map(u32::to_le_bytes).collect()
}

pub fn time(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

pub fn set_time(file: &Path, seconds: u64) {
    let file = fs::File::options().write(true).open(file).unwrap();
    let times = FileTimes::new().set_modified(time(seconds));
    file.set_times(times).unwrap();
}

/// How many requests begin like this.
pub fn count(server: &ssh_server::Shared, request: &str) -> usize {
    let requests = server.requests();
    requests.iter().filter(|it| it.starts_with(request)).count()
}
