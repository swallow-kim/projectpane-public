//! Servers over SSH: one connection for each, shared by all tabs and projects.
//!
//! A connection is made when something needs it, and it ends when nothing has
//! needed it for a while. As long as a server opens without the person it is
//! connected again by itself. Otherwise it waits until the person wants it, so
//! a dialog never comes up on its own.
mod budget;
mod changes;
mod directory;
mod edit_copies;
mod edit_upload;
pub mod edits;
mod fetch;
mod files;
#[cfg(test)]
mod in_memory;
pub mod jobs;
mod links;
pub mod listing;
pub mod logins;
pub mod manage;
mod modes;
mod names;
mod paths;
mod removal;
pub mod replace;
mod scan;
pub mod search;
mod sftp;
mod source;
pub mod transfer;
pub mod trees;
mod turns;
mod watched;
mod windows;

pub use turns::Stop;

use crate::{
    domain::{
        Fault, FaultCode,
        remote::{RemoteFavorite, RemotePath, SavedLogin, SavedServer, ServerAuth, ServerName},
    },
    persistence::servers::ServerStore,
    platform::{
        credentials::CredentialStore,
        ssh::{
            askpass::MAX_ANSWER_BYTES,
            launch::{LoginMode, SshClient, SshEnd, SshTarget},
        },
    },
};
use changes::WriteError;
use directory::{Directory, Listing};
use logins::{Connection, Failure, LoginAnswer, LoginPrompt, Logins, Prompt, Session};
use russh_sftp::protocol::Name;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    mem,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};
use tokio::{
    runtime::Handle,
    sync::{Notify, mpsc, oneshot, watch},
    task::{JoinSet, spawn_blocking},
    time::{Instant, sleep_until},
};

/// How long a connection stays when nothing needs it.
pub const IDLE_CLOSE: Duration = Duration::from_secs(30 * 60);
/// How long a server may take for the easiest question.
const QUICK_ANSWER: Duration = Duration::from_secs(5);
/// As long as a tree waits for a server that says nothing at all, and a search
/// over the connection that the panes use.
const ANSWER: Duration = Duration::from_secs(8);

/// What needs the connection to a server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServerUse {
    /// A tab of the project on the screen.
    pub active: bool,
    /// A tab of another project that was open in this run.
    pub parked: bool,
    /// Something is edited, transferred or searched there.
    pub held: bool,
    /// Another login would ask the person again.
    pub typed: bool,
}

/// How long to keep a connection. `None` is for as long as this does not change.
pub fn close_after(used: ServerUse) -> Option<Duration> {
    let stays = used.active || used.held || (used.parked && used.typed);
    (!stays).then_some(IDLE_CLOSE)
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConnectHow {
    /// Only if nobody has to be asked.
    Silent,
    /// The person wants it now, and answers questions.
    Ask,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ServerState {
    Idle,
    Connecting,
    Connected,
    /// The connection ended by itself.
    Lost,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ServerRow {
    pub name: ServerName,
    /// `None` for a host of the ssh config.
    pub saved: Option<SavedServer>,
    pub state: ServerState,
    /// Why the last login did not work.
    pub fault: Option<FaultCode>,
    /// Windows keeps a password for it.
    pub saved_login: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ServerList {
    pub servers: Vec<ServerRow>,
    /// The favorite folders on servers.
    pub favorites: Vec<RemoteFavorite>,
    /// Why the saved servers and the favorites are missing.
    pub fault: Option<FaultCode>,
}

/// What the person should know about a login that has worked.
#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LoginNote {
    /// Windows did not take the password that should have been stored.
    pub not_stored: bool,
}

/// A connection to transfer files over. The server stays connected as long as
/// this lives.
pub struct TransferLink {
    pub session: Arc<Session>,
    /// Folders are read over it as well, so a transfer has to leave room.
    pub shared: bool,
    hold: ServerHold,
    claim: Option<Arc<()>>,
}

impl TransferLink {
    /// Nobody waits any more for what was asked over this. If the server is
    /// stuck with it, all that comes next would wait too, so the connection
    /// ends then. It does not when somebody else works over it.
    fn leave(&mut self) {
        let hub = self.hold.hub.upgrade().map(RemoteHub);
        let Some((hub, _)) = hub.zip(self.claim.take()) else {
            return;
        };
        let (server, session) = (self.hold.server.clone(), self.session.clone());
        tokio::spawn(async move {
            let answer = session.sftp.realpath(".");
            let answer = session.unless_silent(2 * QUICK_ANSWER, answer).await;
            if answer.is_none() && !session.is_in_use() {
                hub.lose(&server, &session);
            }
        });
    }
}

/// Keeps a server connected as long as this lives.
pub struct ServerHold {
    hub: Weak<Shared>,
    server: ServerName,
}

impl Drop for ServerHold {
    fn drop(&mut self) {
        let Some(hub) = self.hub.upgrade() else {
            return;
        };
        let mut state = hub.lock();
        if let Some(holds) = state.holds.get_mut(&self.server) {
            *holds -= 1;
            if *holds == 0 {
                state.holds.remove(&self.server);
            }
        }
        state.set_clocks();
    }
}

/// An answer of the server. When this is dropped before it `has_come`, nobody
/// waits for it any more, and the server may be stuck with it.
struct Awaited {
    hub: RemoteHub,
    server: ServerName,
    session: Option<Arc<Session>>,
}

impl Awaited {
    fn new(hub: &RemoteHub, server: &ServerName, session: &Arc<Session>) -> Self {
        Self {
            hub: hub.clone(),
            server: server.clone(),
            session: Some(session.clone()),
        }
    }

    fn has_come(mut self) {
        self.session = None;
    }
}

impl Drop for Awaited {
    fn drop(&mut self) {
        if let (Some(session), Ok(runtime)) = (self.session.take(), Handle::try_current()) {
            let (hub, server) = (self.hub.clone(), self.server.clone());
            runtime.spawn(async move { hub.revive(&server, &session).await });
        }
    }
}

#[derive(Clone)]
pub struct RemoteHub(Arc<Shared>);

struct Shared {
    find_ssh: Box<dyn Fn() -> Result<SshClient, Fault> + Send + Sync>,
    directory: Directory,
    logins: Arc<Logins>,
    state: Mutex<State>,
    changed: Notify,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Default)]
struct State {
    shut: bool,
    links: HashMap<LinkKey, Link>,
    /// In the order they came.
    prompts: Vec<LoginPrompt>,
    active: HashSet<ServerName>,
    parked: HashSet<ServerName>,
    holds: HashMap<ServerName, usize>,
    /// Tried out in the dialog for a new server, and not added yet.
    trial: Option<SavedServer>,
    /// The number of the last trial that was begun or ended.
    trials: u64,
    /// The logins, and one for every connection.
    tasks: JoinSet<()>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct LinkKey {
    server: ServerName,
    purpose: Purpose,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Purpose {
    /// Folders and everything else that is quick.
    Browse,
    /// On its own, so that a folder opens while a large file is on its way.
    Transfer,
}

enum Link {
    Down {
        lost: bool,
        /// With one it waits for the person.
        fault: Option<Fault>,
    },
    Connecting {
        how: ConnectHow,
        /// The connection before this one ended by itself.
        lost: bool,
        result: watch::Receiver<Option<Result<Entered, Fault>>>,
        /// The login ends when this is dropped.
        _wanted: oneshot::Sender<()>,
    },
    Up(Live),
}

struct Live {
    entered: Entered,
    /// When to close it. The connection ends when this is dropped.
    clock: watch::Sender<Option<Instant>>,
}

#[derive(Clone)]
struct Entered {
    session: Arc<Session>,
    /// Another login would ask the person again.
    typed: bool,
    note: LoginNote,
}

impl Entered {
    /// What is left when the connection ends by itself. A silent login cannot
    /// work where the person had to type, so none is tried.
    fn lost(&self) -> Link {
        let fault = self.typed.then(|| Fault::new(FaultCode::LoginNeeded));
        Link::Down { lost: true, fault }
    }
}

impl State {
    /// Starts and stops the clocks after a change of what needs a server. One
    /// that runs already goes on.
    fn set_clocks(&self) {
        for (LinkKey { server, purpose }, link) in &self.links {
            let Link::Up(live) = link else { continue };
            let held = self.holds.contains_key(server);
            let after = close_after(match purpose {
                Purpose::Browse => ServerUse {
                    active: self.active.contains(server),
                    parked: self.parked.contains(server),
                    held,
                    typed: live.entered.typed,
                },
                Purpose::Transfer => ServerUse {
                    held,
                    ..ServerUse::default()
                },
            });
            live.clock.send_if_modified(|clock| {
                let changes = clock.is_some() != after.is_some();
                if changes {
                    *clock = after.map(|time| Instant::now() + time);
                }
                changes
            });
        }
    }

    fn drop_links(&mut self, server: &ServerName) {
        self.links.retain(|key, _| &key.server != server);
    }

    /// No trial until now goes on. Gives the server that was tried last.
    fn end_trials(&mut self) -> Option<SavedServer> {
        self.trials += 1;
        self.trial.take()
    }

    fn spawn(&mut self, task: impl Future<Output = ()> + Send + 'static) {
        while self.tasks.try_join_next().is_some() {}
        self.tasks.spawn(task);
    }
}

impl RemoteHub {
    /// `find_ssh` is asked for every login, as OpenSSH can be installed while
    /// the app runs. `home` is where `.ssh\config` is.
    pub fn new(
        find_ssh: impl Fn() -> Result<SshClient, Fault> + Send + Sync + 'static,
        home: PathBuf,
        store: ServerStore,
        credentials: Arc<dyn CredentialStore>,
    ) -> Self {
        let logins = Arc::new(Logins::new(credentials));
        Self(Arc::new(Shared {
            find_ssh: Box::new(find_ssh),
            directory: Directory::new(home, store, logins.clone()),
            logins,
            state: Mutex::default(),
            changed: Notify::new(),
        }))
    }

    /// Resolves after the next change of a state, a question or the list, or at
    /// once after one that nobody has waited for.
    pub async fn changed(&self) {
        self.0.changed.notified().await;
    }

    /// For what waits for the disk.
    async fn directory<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Directory) -> T + Send + 'static,
    ) -> Result<T, Fault> {
        let shared = self.0.clone();
        let done = spawn_blocking(move || work(&shared.directory)).await;
        done.map_err(|_| Fault::new(FaultCode::IoError))
    }

    // ------------------------------------------------------------- the list

    pub async fn servers(&self) -> ServerList {
        let list = self.directory(Directory::list).await;
        let list = list.unwrap_or_else(|fault| Listing {
            fault: Some(fault.code),
            ..Listing::default()
        });
        let state = self.0.lock();
        let rows = list.servers.into_iter().map(|listed| {
            let (state, fault) = match state.links.get(&browse(&listed.name)) {
                None => (ServerState::Idle, None),
                Some(Link::Down { lost: false, fault }) => (ServerState::Idle, fault.as_ref()),
                Some(Link::Down { lost: true, fault }) => (ServerState::Lost, fault.as_ref()),
                Some(Link::Connecting { .. }) => (ServerState::Connecting, None),
                Some(Link::Up(_)) => (ServerState::Connected, None),
            };
            ServerRow {
                name: listed.name,
                saved: listed.saved,
                state,
                fault: fault.map(|fault| fault.code),
                saved_login: listed.saved_login,
            }
        });
        ServerList {
            servers: rows.collect(),
            favorites: list.favorites,
            fault: list.fault,
        }
    }

    /// Adds a favorite folder or, with `replaces`, changes the one of that path.
    pub async fn save_favorite(
        &self,
        favorite: RemoteFavorite,
        replaces: Option<RemotePath>,
    ) -> Result<(), Fault> {
        self.directory(move |list| list.save_favorite(favorite, replaces.as_ref()))
            .await??;
        self.0.changed.notify_one();
        Ok(())
    }

    pub async fn remove_favorite(&self, path: &RemotePath) -> Result<(), Fault> {
        let path = path.clone();
        self.directory(move |list| list.remove_favorite(&path))
            .await??;
        self.0.changed.notify_one();
        Ok(())
    }

    /// Adds a server or, with `replace`, changes the one of this name.
    pub async fn save_server(&self, server: SavedServer, replace: bool) -> Result<(), Fault> {
        server.validate()?;
        let new = server.clone();
        let old = self
            .directory(move |directory| match replace {
                true => directory.replace(new).map(Some),
                false => directory.add(new).map(|()| None),
            })
            .await??;
        let tried = self.0.lock().end_trials();
        let is_known =
            |known: &SavedServer| known.name == server.name && is_same_login(known, &server);
        // The list has the server by now. A password that could not be removed
        // is still shown there.
        if !old.iter().chain(&tried).any(is_known) {
            let _ = self.leave_for_good(&server.name).await;
        }
        match tried {
            Some(tried) if tried.name == server.name => {}
            Some(tried) if is_same_login(&tried, &server) => {
                // The connection has the old name, but what is stored is right.
                self.leave(&tried.name).await;
                let names = (tried.name.clone(), server.name);
                let moved = self.directory(move |list| list.move_login(&names.0, &names.1));
                if !matches!(moved.await, Ok(Ok(()))) {
                    let _ = self.leave_for_good(&tried.name).await;
                }
            }
            Some(tried) => {
                let _ = self.leave_for_good(&tried.name).await;
            }
            None => {}
        }
        self.0.changed.notify_one();
        Ok(())
    }

    /// Removes a server that was added in the app, with its stored password.
    pub async fn remove_server(&self, server: &ServerName) -> Result<(), Fault> {
        let name = server.clone();
        self.directory(move |directory| directory.remove(&name))
            .await??;
        self.0.changed.notify_one();
        // No login begins any more. One that had begun can have stored its
        // password after that.
        self.leave_for_good(server).await
    }

    /// Removes the stored passwords of a server, for all servers that open with
    /// them. The connections stay.
    pub async fn forget_login(&self, server: &ServerName) -> Result<(), Fault> {
        let name = server.clone();
        let sharing = self.directory(move |directory| directory.sharing(&name));
        let sharing = sharing.await??;
        for server in sharing.iter().chain([server]) {
            // A login would write them down again.
            self.end_links(server, |link| matches!(link, Link::Connecting { .. }))
                .await;
        }
        let name = server.clone();
        let changed = self.directory(move |directory| directory.forget_login(&name));
        let changed = changed.await??;
        let mut state = self.0.lock();
        for server in &changed {
            if let Some(Link::Up(live)) = state.links.get_mut(&browse(server)) {
                live.entered.typed = true;
            }
        }
        state.set_clocks();
        drop(state);
        self.0.changed.notify_one();
        Ok(())
    }

    /// Logs in to a server that is not in the list, to see whether that works.
    /// It keeps the connection and the stored password if it is added next.
    pub async fn try_server(&self, server: SavedServer) -> Result<LoginNote, Fault> {
        server.validate()?;
        let (before, number) = {
            let mut state = self.0.lock();
            (state.end_trials(), state.trials)
        };
        if let Some(before) = before {
            self.leave_for_good(&before.name).await?;
        }
        let name = server.name.clone();
        let is_taken = {
            let name = name.clone();
            self.directory(move |directory| directory.is_taken(&name))
        };
        if is_taken.await?? {
            return Err(Fault::new(FaultCode::DestinationExists));
        }
        {
            let mut state = self.0.lock();
            if state.trials != number {
                // The person did not wait for it.
                return Err(Fault::new(FaultCode::Cancelled));
            }
            state.trial = Some(server);
        }
        self.connect(&name, ConnectHow::Ask).await
    }

    /// The server that was tried last is not going to be added.
    pub async fn end_trial(&self) -> Result<(), Fault> {
        let tried = self.0.lock().end_trials();
        match tried {
            Some(server) => self.leave_for_good(&server.name).await,
            None => Ok(()),
        }
    }

    // ----------------------------------------------------------- connections

    pub async fn connect(&self, server: &ServerName, how: ConnectHow) -> Result<LoginNote, Fault> {
        let entered = self.enter(browse(server), how, true).await?;
        Ok(entered.note)
    }

    /// Ends the connection and a login that is under way. It is not connected
    /// again until the person wants it.
    pub fn disconnect(&self, server: &ServerName) {
        let mut state = self.0.lock();
        state.drop_links(server);
        let down = Link::Down {
            lost: false,
            fault: Some(Fault::new(FaultCode::RemoteDisconnected)),
        };
        state.links.insert(browse(server), down);
        drop(state);
        self.0.changed.notify_one();
    }

    /// The connection for folders and everything else that is quick. Connects
    /// silently if that has not failed before.
    pub async fn browse(&self, server: &ServerName) -> Result<Arc<Session>, Fault> {
        let entered = self
            .enter(browse(server), ConnectHow::Silent, false)
            .await?;
        Ok(entered.session)
    }

    /// The same, if there is one. Nobody tries to connect for it.
    fn connected(&self, server: &ServerName) -> Option<Arc<Session>> {
        match self.0.lock().links.get(&browse(server)) {
            Some(Link::Up(live)) => Some(live.entered.session.clone()),
            _ => None,
        }
    }

    /// Lets whoever needs a server next try it again, although it was not there
    /// the last time. One that somebody has disconnected goes on waiting for
    /// them, and so does one that only a person can log in to.
    fn forget_failure(&self, server: &ServerName) {
        let mut state = self.0.lock();
        let Some(Link::Down { lost, fault }) = state.links.get_mut(&browse(server)) else {
            return;
        };
        let may_be_back = fault.as_ref().is_some_and(|fault| {
            is_about_the_way(fault) && (*lost || fault.code != FaultCode::RemoteDisconnected)
        });
        if may_be_back {
            *fault = None;
        }
    }

    /// Where a server is, for a program that logs in there by itself.
    pub async fn target(&self, server: &ServerName) -> Result<SshTarget, Fault> {
        let name = server.clone();
        let found = self.directory(move |directory| directory.find(&name));
        Ok(found.await??.0)
    }

    /// Whether the server of a folder has Windows. Without a connection only a
    /// drive says so.
    pub fn has_windows(&self, folder: &RemotePath) -> bool {
        match self.0.lock().links.get(&browse(folder.server())) {
            Some(Link::Up(live)) => live.entered.session.has_windows,
            _ => folder.has_drive(),
        }
    }

    /// Where a server opens. Nobody is asked anything for it.
    pub async fn start_folder(&self, server: &ServerName) -> Result<RemotePath, Fault> {
        let name = server.clone();
        let wanted = self.directory(move |directory| directory.first_folder(&name));
        if let Some(wanted) = wanted.await? {
            return Ok(wanted);
        }
        let ask = |session: Arc<Session>| async move {
            let answer = session.sftp.realpath(".").await;
            answer.map_err(sftp::fault)
        };
        let home = home_folder(server, &self.with_session(server, ask).await?);
        // The top is always there.
        home.map_or_else(|| RemotePath::new(server.clone(), "/"), Ok)
    }

    /// Does something quick on a server. A connection that turns out to have
    /// ended is made again, once and if nobody has to be asked.
    async fn with_session<T, F: Future<Output = Result<T, Fault>>>(
        &self,
        server: &ServerName,
        work: impl Fn(Arc<Session>) -> F,
    ) -> Result<T, Fault> {
        let mut session = self.browse(server).await?;
        let mut done = work(session.clone()).await;
        if is(&done, FaultCode::RemoteDisconnected) {
            session = self.renew(server, &session).await?;
            done = work(session.clone()).await;
        }
        if is(&done, FaultCode::Timeout) {
            self.give_up(server, &session);
        }
        done
    }

    /// Changes something on a server by something quick that must not be done
    /// twice. So it is certain before that the connection has not ended.
    async fn once<T, F: Future<Output = Result<T, WriteError>>>(
        &self,
        server: &ServerName,
        work: impl FnOnce(Arc<Session>) -> F,
    ) -> Result<T, Fault> {
        let ask = |session: Arc<Session>| async move {
            let answer = session.sftp.realpath(".").await;
            answer.map_err(sftp::fault)?;
            Ok(session)
        };
        let session = self.with_session(server, ask).await?;
        let done = work(session.clone()).await;
        if let Err(WriteError { fault, .. }) = &done
            && fault.code == FaultCode::Timeout
        {
            self.give_up(server, &session);
        }
        done.map_err(WriteError::into_fault)
    }

    /// The connection for folders after `gone` has turned out to have ended.
    pub async fn renew(
        &self,
        server: &ServerName,
        gone: &Arc<Session>,
    ) -> Result<Arc<Session>, Fault> {
        self.lose(server, gone);
        self.browse(server).await
    }

    /// The server has not answered in time. What comes next needs another
    /// connection, unless something goes on over this one.
    fn give_up(&self, server: &ServerName, silent: &Arc<Session>) {
        if !silent.is_in_use() {
            self.lose(server, silent);
        }
    }

    /// Nobody waits any more for something that was asked over `session`. If
    /// the server is stuck with it, all that comes after it would wait too, so
    /// the server is connected again: as long as that needs nobody and disturbs
    /// nothing.
    pub async fn revive(&self, server: &ServerName, session: &Arc<Session>) {
        let answer = session.sftp.realpath(".");
        let answer = session.unless_silent(QUICK_ANSWER, answer).await;
        let is_free = answer.is_none() && {
            let state = self.0.lock();
            let mut links = state.links.values();
            let is_typed = links.any(|link| match link {
                Link::Up(Live { entered, .. }) => {
                    entered.typed && Arc::ptr_eq(&entered.session, session)
                }
                _ => false,
            });
            !is_typed && !session.is_in_use()
        };
        if is_free {
            let _ = self.renew(server, session).await;
        }
    }

    /// Forgets `session`, if it is still in use. What goes on over it fails.
    fn lose(&self, server: &ServerName, session: &Arc<Session>) {
        let mut state = self.0.lock();
        for purpose in [Purpose::Browse, Purpose::Transfer] {
            let server = server.clone();
            if let Some(link) = state.links.get_mut(&LinkKey { server, purpose })
                && let Link::Up(live) = &*link
                && Arc::ptr_eq(&live.entered.session, session)
            {
                *link = live.entered.lost();
                self.0.changed.notify_one();
            }
        }
    }

    /// A connection to transfer files over: a second one if it can be had
    /// without the person.
    pub async fn transfer(&self, server: &ServerName) -> Result<TransferLink, Fault> {
        let hold = self.hold(server);
        let first = self
            .enter(browse(server), ConnectHow::Silent, false)
            .await?;
        let key = LinkKey {
            server: server.clone(),
            purpose: Purpose::Transfer,
        };
        let second = self.enter(key, ConnectHow::Silent, false).await.ok();
        let shared = second.is_none();
        let session = second.unwrap_or(first).session;
        Ok(TransferLink {
            claim: Some(session.claim()),
            session,
            shared,
            hold,
        })
    }

    /// Which servers the tabs show: `active` those of the project on the screen
    /// and `parked` those of the other projects that were open in this run.
    pub fn set_tabs(&self, active: Vec<ServerName>, parked: Vec<ServerName>) {
        let mut state = self.0.lock();
        state.active = active.into_iter().collect();
        state.parked = parked.into_iter().collect();
        state.set_clocks();
    }

    /// Keeps a server connected while something is edited, transferred or
    /// searched there.
    pub fn hold(&self, server: &ServerName) -> ServerHold {
        let mut state = self.0.lock();
        *state.holds.entry(server.clone()).or_default() += 1;
        state.set_clocks();
        ServerHold {
            hub: Arc::downgrade(&self.0),
            server: server.clone(),
        }
    }

    /// Ends every connection, and refuses new ones. Nothing stays of a server
    /// that was only tried.
    pub async fn shutdown(&self) {
        let (mut tasks, tried) = {
            let mut state = self.0.lock();
            state.shut = true;
            state.links.clear();
            (mem::take(&mut state.tasks), state.end_trials())
        };
        while tasks.join_next().await.is_some() {}
        if let Some(tried) = tried {
            let _ = self.leave_for_good(&tried.name).await;
        }
    }

    // --------------------------------------------------------- the questions

    /// What the person is asked. The first one is the oldest.
    pub fn prompts(&self) -> Vec<Prompt> {
        let state = self.0.lock();
        let prompts = state.prompts.iter();
        prompts.map(|asked| asked.prompt.clone()).collect()
    }

    /// `None` cancels the login.
    pub fn answer(&self, id: &str, answer: Option<LoginAnswer>) -> Result<(), Fault> {
        let is_long = |answer: &LoginAnswer| answer.secret.expose().len() > MAX_ANSWER_BYTES;
        if answer.as_ref().is_some_and(is_long) {
            return Err(Fault::new(FaultCode::PayloadLimit));
        }
        let late = || Fault::new(FaultCode::StaleRequest);
        let asked = {
            let mut state = self.0.lock();
            let mut prompts = state.prompts.iter();
            let place = prompts.position(|asked| asked.prompt.id == id);
            state.prompts.remove(place.ok_or_else(late)?)
        };
        self.0.changed.notify_one();
        asked.answer.send(answer).map_err(|_| late())
    }

    // ------------------------------------------------------------- the logins

    /// Uses the connection there is, or makes one for all who wait for it. With
    /// `again` also after it did not work.
    async fn enter(&self, key: LinkKey, how: ConnectHow, again: bool) -> Result<Entered, Fault> {
        loop {
            let (mut result, by) = {
                let mut state = self.0.lock();
                if state.shut {
                    return Err(Fault::new(FaultCode::WorkerUnavailable));
                }
                match state.links.get(&key) {
                    Some(Link::Up(live)) => {
                        // It is needed, so a clock that runs begins again.
                        live.clock.send_if_modified(|clock| {
                            *clock = clock.map(|_| Instant::now() + IDLE_CLOSE);
                            clock.is_some()
                        });
                        // Only those who waited for the login are told about it.
                        let note = LoginNote::default();
                        let entered = live.entered.clone();
                        return Ok(Entered { note, ..entered });
                    }
                    Some(Link::Connecting { result, how, .. }) => (result.clone(), *how),
                    Some(Link::Down {
                        fault: Some(fault), ..
                    }) if !again => return Err(fault.clone()),
                    _ => (self.start(&mut state, key.clone(), how), how),
                }
            };
            let result = result.wait_for(Option::is_some).await;
            let result = result.ok().and_then(|result| result.clone());
            match result.unwrap_or(Err(Fault::new(FaultCode::Cancelled))) {
                // It was a silent one, and now there is a person.
                Err(Fault {
                    code: FaultCode::LoginNeeded,
                }) if by == ConnectHow::Silent && how == ConnectHow::Ask => {}
                result => return result,
            }
        }
    }

    fn start(
        &self,
        state: &mut State,
        key: LinkKey,
        how: ConnectHow,
    ) -> watch::Receiver<Option<Result<Entered, Fault>>> {
        let (tell, result) = watch::channel(None);
        let (wanted, unwanted) = oneshot::channel();
        let lost = matches!(state.links.get(&key), Some(Link::Down { lost: true, .. }));
        let link = Link::Connecting {
            how,
            lost,
            result: result.clone(),
            _wanted: wanted,
        };
        state.links.insert(key.clone(), link);
        let hub = self.clone();
        state.spawn(async move {
            let result = hub.log_in(key, how, unwanted).await;
            tell.send_replace(Some(result));
        });
        self.0.changed.notify_one();
        result
    }

    async fn log_in(
        &self,
        key: LinkKey,
        how: ConnectHow,
        mut unwanted: oneshot::Receiver<()>,
    ) -> Result<Entered, Fault> {
        let tried = tokio::select! {
            tried = self.try_to_log_in(&key, how) => tried,
            _ = &mut unwanted => Err(Fault::new(FaultCode::Cancelled).into()),
        };
        // Also when nobody wants the login any more, as Windows has the
        // password by now.
        let connection = self.learn(&key, tried).await;
        let mut state = self.0.lock();
        // Those of a login that has ended.
        state.prompts.retain(|asked| !asked.answer.is_closed());
        self.0.changed.notify_one();
        if unwanted.try_recv() != Err(oneshot::error::TryRecvError::Empty) {
            return Err(Fault::new(FaultCode::Cancelled));
        }
        let lost = matches!(
            state.links.get(&key),
            Some(Link::Connecting { lost: true, .. })
        );
        let result = connection.map(|connection| self.set_up(&mut state, &key, connection));
        if let Err(fault) = &result {
            let fault = Some(fault.clone());
            state.links.insert(key, Link::Down { lost, fault });
        }
        result
    }

    async fn try_to_log_in(&self, key: &LinkKey, how: ConnectHow) -> Result<Connection, Failure> {
        let (target, login) = self.find(&key.server).await?;
        if login.refused {
            self.0.logins.refuse(&key.server);
        }
        let saved = !login.credentials.is_empty();
        let mode = match how {
            ConnectHow::Ask => LoginMode::Ask,
            ConnectHow::Silent if login.needs_person => {
                return Err(Fault::new(FaultCode::LoginNeeded).into());
            }
            ConnectHow::Silent => LoginMode::Silent { saved },
        };
        let ssh = (self.0.find_ssh)()?;
        if key.purpose == Purpose::Transfer {
            let connection = self.0.logins.connect_again(&ssh, &target, saved).await;
            return Ok(connection?);
        }
        let (prompts, mut asked) = mpsc::channel(1);
        let connect = self.0.logins.connect(&ssh, &target, mode, &prompts);
        tokio::pin!(connect);
        loop {
            tokio::select! {
                result = &mut connect => return result,
                Some(prompt) = asked.recv() => {
                    self.0.lock().prompts.push(prompt);
                    self.0.changed.notify_one();
                }
            }
        }
    }

    /// Writes down what a login says about the next one.
    async fn learn(
        &self,
        key: &LinkKey,
        tried: Result<Connection, Failure>,
    ) -> Result<Connection, Fault> {
        if key.purpose == Purpose::Transfer {
            // The first connection has said it all.
            return tried.map_err(|failure| failure.fault);
        }
        let server = key.server.clone();
        let mut connection = match tried {
            Ok(connection) => connection,
            Err(Failure {
                fault,
                needs_person,
            }) => {
                let failed = move |list: &Directory| list.remember_failure(&server, needs_person);
                let _ = self.directory(failed).await;
                return Err(fault);
            }
        };
        let login = &mut connection.login;
        let learned = login.clone();
        let worked = move |list: &Directory| list.remember(&server, &learned);
        match self.directory(worked).await {
            Ok(Ok(all_there)) => login.typed |= !all_there,
            Ok(Err(_)) | Err(_) => {
                for key in mem::take(&mut login.new) {
                    // Nobody would know that it is there.
                    let _ = self.0.logins.forget(&key);
                    (login.typed, login.not_stored) = (true, true);
                }
            }
        }
        Ok(connection)
    }

    async fn find(&self, server: &ServerName) -> Result<(SshTarget, SavedLogin), Fault> {
        let trial = self.0.lock().trial.clone();
        let trial = trial.filter(|trial| &trial.name == server);
        let name = server.clone();
        self.directory(move |directory| match trial {
            Some(trial) => Ok((SshTarget::Saved(trial), directory.login(&name))),
            None => directory.find(&name),
        })
        .await?
    }

    fn set_up(&self, state: &mut State, key: &LinkKey, connection: Connection) -> Entered {
        let entered = Entered {
            session: Arc::new(connection.session),
            typed: connection.login.typed,
            note: LoginNote {
                not_stored: connection.login.not_stored,
            },
        };
        let (clock, watched) = watch::channel(None);
        let hub = Arc::downgrade(&self.0);
        state.spawn(watch_over(hub, key.clone(), connection.end, watched));
        // Worth another try.
        state
            .links
            .retain(|other, link| other.server != key.server || !matches!(link, Link::Down { .. }));
        let live = Live {
            entered: entered.clone(),
            clock,
        };
        state.links.insert(key.clone(), Link::Up(live));
        state.set_clocks();
        entered
    }

    /// Ends the connections to a server. A login that is under way has ended
    /// when this returns.
    async fn leave(&self, server: &ServerName) {
        self.end_links(server, |_| true).await;
    }

    /// Ends those that `which` picks. The logins among them have ended when this
    /// returns.
    async fn end_links(&self, server: &ServerName, which: impl Fn(&Link) -> bool) {
        let logins: Vec<_> = {
            let mut state = self.0.lock();
            let picked = |key: &LinkKey, link: &mut Link| &key.server == server && which(link);
            let ended = state.links.extract_if(picked).map(|(_, link)| link);
            ended
                .filter_map(|link| match link {
                    Link::Connecting { result, .. } => Some(result),
                    Link::Up(_) | Link::Down { .. } => None,
                })
                .collect()
        };
        for mut result in logins {
            while result.changed().await.is_ok() {}
        }
    }

    /// Nothing that was known about the login is right any more.
    async fn leave_for_good(&self, server: &ServerName) -> Result<(), Fault> {
        self.leave(server).await;
        let name = server.clone();
        self.directory(move |directory| directory.drop_login(&name))
            .await??;
        self.0.changed.notify_one();
        Ok(())
    }
}

/// Where a login begins, unless no path can say it.
fn home_folder(server: &ServerName, answer: &Name) -> Option<RemotePath> {
    let home = answer.files.first()?.filename.as_bytes();
    RemotePath::new(server.clone(), str::from_utf8(home).ok()?).ok()
}

/// Whether only the way to a server was cut. It can be there again at any time
/// without anybody doing something for it.
fn is_about_the_way(fault: &Fault) -> bool {
    use FaultCode::*;
    matches!(
        fault.code,
        RemoteDisconnected | Timeout | HostUnreachable | HostNotFound
    )
}

fn is<T>(done: &Result<T, Fault>, code: FaultCode) -> bool {
    done.as_ref().is_err_and(|fault| fault.code == code)
}

fn browse(server: &ServerName) -> LinkKey {
    LinkKey {
        server: server.clone(),
        purpose: Purpose::Browse,
    }
}

/// Whatever they are called and wherever they start.
fn is_same_login(one: &SavedServer, other: &SavedServer) -> bool {
    fn login(server: &SavedServer) -> (&str, u16, &str, &ServerAuth) {
        (&server.host, server.port, &server.user, &server.auth)
    }
    login(one) == login(other)
}

/// Holds ssh.exe until it ends, its time is up or nobody has the clock any more.
async fn watch_over(
    hub: Weak<Shared>,
    key: LinkKey,
    mut end: SshEnd,
    mut clock: watch::Receiver<Option<Instant>>,
) {
    loop {
        let at = *clock.borrow_and_update();
        let lost = tokio::select! {
            _ = end.ended() => true,
            changed = clock.changed() => match changed {
                Ok(()) => continue,
                Err(_) => return,
            },
            () = sleep_until(at.unwrap_or_else(Instant::now)), if at.is_some() => false,
        };
        let Some(hub) = hub.upgrade() else {
            return;
        };
        let mut state = hub.lock();
        match clock.has_changed() {
            // Needed again at the last moment.
            Ok(true) if !lost => continue,
            Ok(_) => {}
            // The link is another one by now.
            Err(_) => return,
        }
        let ended = state.links.remove(&key);
        if lost && let Some(Link::Up(live)) = ended {
            state.links.insert(key, live.entered.lost());
        }
        drop(state);
        hub.changed.notify_one();
        return;
    }
}
