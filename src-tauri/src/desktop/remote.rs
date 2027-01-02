//! Servers over SSH for the main window. Nothing here runs, and no file is
//! read, before the window asks for the servers the first time.
//!
//! `projectpane-remote` is sent without a payload after every change: of the
//! list, of a connection or of a question. The window then reads what it shows
//! with `list_servers` and `login_prompts`. `projectpane-edits` is the same for
//! the files that are edited here.
use super::operation_runtime::{DesktopOperations, main_window};
use projectpane_core::{
    domain::{
        Fault, FaultCode,
        remote::{RemoteFavorite, RemotePath, SavedServer, ServerName},
    },
    persistence::{edits::EditStore, resolve_data_root, servers::ServerStore},
    platform::{
        credentials::{Secret, WindowsCredentials},
        ssh::{installed, launch::SshClient, terminal},
    },
    services::{
        Broker,
        remote::{
            ConnectHow, LoginNote, RemoteHub, ServerList,
            edits::RemoteEdits,
            jobs::RemoteJobs,
            listing::RemoteListings,
            logins::{LoginAnswer, Prompt},
            manage::RemoteFiles,
            search::RemoteSearch,
            transfer::RemoteTransfers,
            trees::RemoteTrees,
        },
    },
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

const REMOTE_EVENT: &str = "projectpane-remote";
const EDITS_EVENT: &str = "projectpane-edits";
/// As long as the app may wait for the end of its connections when it closes.
const CLOSING: Duration = Duration::from_secs(2);

pub struct DesktopRemote {
    /// `projectpane-read-worker.exe`, which ssh.exe starts to ask something.
    helper: PathBuf,
    servers: OnceLock<Result<Servers, Fault>>,
}

struct Servers {
    hub: RemoteHub,
    listings: RemoteListings,
    trees: RemoteTrees,
    search: RemoteSearch,
    jobs: RemoteJobs,
    transfers: RemoteTransfers,
    files: RemoteFiles,
    edits: Arc<RemoteEdits>,
}

impl DesktopRemote {
    pub fn new(helper: PathBuf) -> Self {
        Self {
            helper,
            servers: OnceLock::new(),
        }
    }

    /// Made at its first use.
    fn servers(&self, app: &AppHandle) -> Result<&Servers, Fault> {
        let servers = self.servers.get_or_init(|| {
            let root = data_root(app)?;
            let hub = open(&root, self.helper.clone())?;
            let (changes, window) = (hub.clone(), app.clone());
            tauri::async_runtime::spawn(async move {
                loop {
                    changes.changed().await;
                    let _ = window.emit_to("main", REMOTE_EVENT, ());
                }
            });
            // The window hears of these jobs together with those of this PC.
            let jobs = RemoteJobs::default();
            let changes = jobs.clone();
            let signal = app.state::<DesktopOperations>().copy_jobs_changed.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    changes.changed().await;
                    signal.notify_one();
                }
            });
            let edits = Arc::new(RemoteEdits::new(&root, hub.clone()));
            let (changes, window) = (edits.clone(), app.clone());
            tauri::async_runtime::spawn(async move {
                loop {
                    changes.changed().await;
                    let _ = window.emit_to("main", EDITS_EVENT, ());
                }
            });
            Ok(Servers {
                edits,
                listings: RemoteListings::new(hub.clone()),
                trees: RemoteTrees::new(hub.clone()),
                search: RemoteSearch::new(hub.clone()),
                transfers: RemoteTransfers::new(hub.clone(), jobs.clone()),
                files: RemoteFiles::new(hub.clone(), jobs.clone()),
                jobs,
                hub,
            })
        });
        servers.as_ref().map_err(Clone::clone)
    }

    /// `None` as long as no server is used.
    fn current(&self) -> Option<&Servers> {
        self.servers.get()?.as_ref().ok()
    }

    fn hub(&self, app: &AppHandle) -> Result<&RemoteHub, Fault> {
        Ok(&self.servers(app)?.hub)
    }

    /// Makes what a folder on a server needs. Nothing for one on this PC.
    pub fn prepare(&self, app: &AppHandle, folder: &str) -> Result<(), Fault> {
        match RemotePath::parse(folder) {
            Some(_) => self.servers(app).map(drop),
            None => Ok(()),
        }
    }

    /// `None` as long as no server is used.
    pub fn current_listings(&self) -> Option<&RemoteListings> {
        Some(&self.current()?.listings)
    }

    /// `None` as long as no server is used.
    pub fn current_trees(&self) -> Option<&RemoteTrees> {
        Some(&self.current()?.trees)
    }

    /// `None` as long as no server is used.
    pub fn current_search(&self) -> Option<&RemoteSearch> {
        Some(&self.current()?.search)
    }

    pub fn transfers(&self, app: &AppHandle) -> Result<&RemoteTransfers, Fault> {
        Ok(&self.servers(app)?.transfers)
    }

    pub fn files(&self, app: &AppHandle) -> Result<&RemoteFiles, Fault> {
        Ok(&self.servers(app)?.files)
    }

    /// `None` as long as no server is used.
    pub fn current_jobs(&self) -> Option<&RemoteJobs> {
        Some(&self.current()?.jobs)
    }

    pub fn edits(&self, app: &AppHandle) -> Result<&RemoteEdits, Fault> {
        Ok(&self.servers(app)?.edits)
    }

    /// `None` as long as no server is used.
    pub fn current_edits(&self) -> Option<&RemoteEdits> {
        Some(&self.current()?.edits)
    }

    /// `None` when there can be none, neither of this run nor of an earlier one.
    /// Nothing is made for somebody without servers, who has one look at the disk
    /// for it.
    pub async fn edits_if_used(&self, app: &AppHandle) -> Result<Option<&RemoteEdits>, Fault> {
        if let Some(edits) = self.current_edits() {
            return Ok(Some(edits));
        }
        let store = EditStore::open(&data_root(app)?);
        let look = tauri::async_runtime::spawn_blocking(move || store.is_used());
        match look.await {
            Ok(false) => Ok(None),
            _ => self.edits(app).map(Some),
        }
    }

    /// Nothing that was edited goes to a server after this.
    pub async fn end_edits(&self) {
        if let Some(edits) = self.current_edits() {
            edits.shutdown().await;
        }
    }

    /// The hub if servers were used in this run. If not, none is made any more:
    /// an update is about to replace the helper.
    pub fn last(&self) -> Option<&RemoteHub> {
        let closed = || Err(Fault::new(FaultCode::WorkerUnavailable));
        let servers = self.servers.get_or_init(closed);
        Some(&servers.as_ref().ok()?.hub)
    }

    /// The app is about to end. Windows would end ssh.exe with it, but would
    /// keep the password of a server that was only tried.
    pub fn close(&self) {
        if let Some(hub) = self.last() {
            tauri::async_runtime::block_on(async {
                self.end_edits().await;
                let _ = tokio::time::timeout(CLOSING, hub.shutdown()).await;
            });
        }
    }
}

fn data_root(app: &AppHandle) -> Result<PathBuf, Fault> {
    let unavailable = || Fault::new(FaultCode::IoError);
    let root = match std::env::var_os("PROJECTPANE_DATA_DIR") {
        Some(path) => resolve_data_root(Path::new(""), Some(&path)),
        None => {
            let folder = app.path().app_local_data_dir();
            resolve_data_root(&folder.map_err(|_| unavailable())?, None)
        }
    };
    root.map_err(|_| unavailable())
}

fn open(root: &Path, helper: PathBuf) -> Result<RemoteHub, Fault> {
    let home = std::env::home_dir();
    Ok(RemoteHub::new(
        move || SshClient::installed(helper.clone()),
        home.ok_or_else(|| Fault::new(FaultCode::IoError))?,
        ServerStore::open(root),
        Arc::new(WindowsCredentials),
    ))
}

#[tauri::command]
pub async fn list_servers(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
) -> Result<ServerList, Fault> {
    main_window(&window)?;
    Ok(remote.hub(window.app_handle())?.servers().await)
}

/// Adds a server or, with `replace`, changes the one of this name.
#[tauri::command]
pub async fn save_server(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    server: SavedServer,
    replace: bool,
) -> Result<(), Fault> {
    main_window(&window)?;
    let hub = remote.hub(window.app_handle())?;
    hub.save_server(server, replace).await
}

#[tauri::command]
pub async fn remove_server(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    name: ServerName,
) -> Result<(), Fault> {
    main_window(&window)?;
    remote.hub(window.app_handle())?.remove_server(&name).await
}

/// Ends when the login has worked or failed, so with `ask` only after the
/// person has answered every question.
#[tauri::command]
pub async fn connect_server(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    name: ServerName,
    how: ConnectHow,
) -> Result<LoginNote, Fault> {
    main_window(&window)?;
    remote.hub(window.app_handle())?.connect(&name, how).await
}

#[tauri::command]
pub async fn disconnect_server(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    name: ServerName,
) -> Result<(), Fault> {
    main_window(&window)?;
    remote.hub(window.app_handle())?.disconnect(&name);
    Ok(())
}

/// Where a server opens. It has to be connected, or open without the person.
#[tauri::command]
pub async fn server_start_folder(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    name: ServerName,
) -> Result<RemotePath, Fault> {
    main_window(&window)?;
    remote.hub(window.app_handle())?.start_folder(&name).await
}

/// Adds a favorite folder on a server or, with `replaces`, changes the one of
/// that path.
#[tauri::command]
pub async fn save_server_favorite(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    favorite: RemoteFavorite,
    replaces: Option<RemotePath>,
) -> Result<(), Fault> {
    main_window(&window)?;
    let hub = remote.hub(window.app_handle())?;
    hub.save_favorite(favorite, replaces).await
}

#[tauri::command]
pub async fn remove_server_favorite(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    path: RemotePath,
) -> Result<(), Fault> {
    main_window(&window)?;
    remote
        .hub(window.app_handle())?
        .remove_favorite(&path)
        .await
}

/// Opens a terminal of Windows in a folder on a server. ssh.exe logs in there by
/// itself, so the server does not have to be connected.
#[tauri::command]
pub async fn open_server_terminal(
    window: WebviewWindow,
    broker: State<'_, Broker>,
    remote: State<'_, DesktopRemote>,
    path: RemotePath,
) -> Result<(), Fault> {
    main_window(&window)?;
    let hub = remote.hub(window.app_handle())?;
    let target = hub.target(path.server()).await?;
    let folder = (!hub.has_windows(&path)).then_some(path);
    let owner = window.hwnd().ok().map(|handle| handle.0 as isize);
    broker
        .launch_unlisted(move || terminal::open(&target, folder.as_ref(), owner))
        .await
}

/// `active` are the servers in the tabs of the project on the screen, `parked`
/// those of the other projects that were open in this run.
#[tauri::command]
pub async fn set_server_tabs(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    active: Vec<ServerName>,
    parked: Vec<ServerName>,
) -> Result<(), Fault> {
    main_window(&window)?;
    remote.hub(window.app_handle())?.set_tabs(active, parked);
    Ok(())
}

/// Removes the stored password of a server.
#[tauri::command]
pub async fn forget_server_login(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    name: ServerName,
) -> Result<(), Fault> {
    main_window(&window)?;
    remote.hub(window.app_handle())?.forget_login(&name).await
}

/// Logs in to a server that is not in the list yet. `end_server_trial` ends it
/// unless the server has been added.
#[tauri::command]
pub async fn try_server(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    server: SavedServer,
) -> Result<LoginNote, Fault> {
    main_window(&window)?;
    remote.hub(window.app_handle())?.try_server(server).await
}

#[tauri::command]
pub async fn end_server_trial(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
) -> Result<(), Fault> {
    main_window(&window)?;
    remote.hub(window.app_handle())?.end_trial().await
}

/// What the person is asked now, the oldest question first.
#[tauri::command]
pub async fn login_prompts(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
) -> Result<Vec<Prompt>, Fault> {
    main_window(&window)?;
    Ok(remote.hub(window.app_handle())?.prompts())
}

/// `null` cancels the login. For a new host key any text means yes.
#[tauri::command]
pub async fn answer_login_prompt(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    id: String,
    answer: Option<String>,
    save: bool,
) -> Result<(), Fault> {
    let secret = answer.map(Secret::new);
    main_window(&window)?;
    let answer = secret.map(|secret| LoginAnswer { secret, save });
    remote.hub(window.app_handle())?.answer(&id, answer)
}

/// The version of OpenSSH on this PC that is too old, for `ssh_outdated`.
#[tauri::command]
pub async fn outdated_ssh_version(window: WebviewWindow) -> Result<Option<String>, Fault> {
    main_window(&window)?;
    Ok(installed::outdated_version())
}

/// Where Windows adds the OpenSSH client.
#[tauri::command]
pub async fn open_optional_features(window: WebviewWindow) -> Result<(), Fault> {
    main_window(&window)?;
    if super::shell_open("ms-settings:optionalfeatures") {
        Ok(())
    } else {
        Err(Fault::new(FaultCode::LaunchFailed))
    }
}
