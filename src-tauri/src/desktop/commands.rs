use super::{
    remote::DesktopRemote,
    runtime::DesktopState,
    startup::{StartupResponse, StartupState},
};
use projectpane_core::{
    domain::{
        ActivationReply, CancelNameSearch, Fault, FoundEntry, Identity, LaunchVerb, ListingView,
        LocateReply, ReadNameSearch, ReadTreeFolder, Reply, SearchReply, StartNameSearch,
        SyncReply, TreeFolderReply, TreeIdentity,
    },
    persistence::{EventKind, LogEvent},
    services::{Broker, FolderTrees, Listings, NameSearch, Searches, Trees},
};
use tauri::Manager;

/// The listings of the panes. Without the use of a server this is the broker
/// alone.
fn listings<'a>(broker: &'a Broker, remote: &'a DesktopRemote) -> Listings<'a> {
    Listings {
        broker,
        remote: remote.current_listings(),
    }
}

fn trees<'a>(local: &'a FolderTrees, remote: &'a DesktopRemote) -> Trees<'a> {
    Trees {
        local,
        remote: remote.current_trees(),
    }
}

fn searches<'a>(local: &'a NameSearch, remote: &'a DesktopRemote) -> Searches<'a> {
    Searches {
        local,
        remote: remote.current_search(),
    }
}

#[tauri::command]
pub async fn startup_config(
    state: tauri::State<'_, StartupState>,
) -> Result<StartupResponse, Fault> {
    state.response().await
}

/// The app version and its release date, shown in the status bar and Settings.
#[tauri::command]
pub fn release_info() -> projectpane_core::domain::release::ReleaseInfo {
    projectpane_core::domain::release::release_info()
}

/// Names the open project in the native title bar; `None` shows the app name alone.
#[tauri::command]
pub async fn set_window_project(
    window: tauri::WebviewWindow,
    name: Option<String>,
) -> Result<(), Fault> {
    if window.label() != "main" {
        return Err(Fault::new(
            projectpane_core::domain::FaultCode::InvalidRequest,
        ));
    }
    window
        .set_title(&projectpane_core::domain::release::window_title(
            name.as_deref(),
        ))
        .map_err(|_| Fault::new(projectpane_core::domain::FaultCode::IoError))
}

/// What the Settings theme choice asks of the native title bar.
#[derive(Clone, Copy, Debug, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WindowTheme {
    /// Follow the light or dark mode of Windows.
    System,
    Light,
    Dark,
}

/// Draws the native title bar light or dark, or as Windows does for `System`.
#[tauri::command]
pub async fn set_window_theme(
    window: tauri::WebviewWindow,
    theme: WindowTheme,
) -> Result<(), Fault> {
    if window.label() != "main" {
        return Err(Fault::new(
            projectpane_core::domain::FaultCode::InvalidRequest,
        ));
    }
    let theme = match theme {
        WindowTheme::System => None,
        WindowTheme::Light => Some(tauri::Theme::Light),
        WindowTheme::Dark => Some(tauri::Theme::Dark),
    };
    window
        .set_theme(theme)
        .map_err(|_| Fault::new(projectpane_core::domain::FaultCode::IoError))
}

/// Opens the window menu (Restore, Move, Size, Minimize, Maximize, Close) for the
/// custom title bar: at the pointer, or at a point of the page for Alt+Space.
#[tauri::command]
pub async fn show_window_menu(
    window: tauri::WebviewWindow,
    at: Option<super::window_menu::MenuPoint>,
) -> Result<(), Fault> {
    if window.label() != "main" || at.is_some_and(|point| !super::window_menu::valid_point(point)) {
        return Err(Fault::new(
            projectpane_core::domain::FaultCode::InvalidRequest,
        ));
    }
    super::window_menu::show(&window, at)
        .map_err(|_| Fault::new(projectpane_core::domain::FaultCode::IoError))
}

#[tauri::command]
pub async fn start_listing(
    app: tauri::AppHandle,
    identity: Identity,
    path: String,
    view: Option<ListingView>,
    track_changes: Option<bool>,
    again: Option<bool>,
) -> Result<Reply, Fault> {
    let (broker, remote) = (app.state::<Broker>(), app.state::<DesktopRemote>());
    let pane = identity.pane;
    remote.prepare(&app, &path)?;
    let result = listings(&broker, &remote)
        .start(
            identity,
            path,
            view.unwrap_or_default(),
            track_changes.unwrap_or(false),
            again.unwrap_or(false),
        )
        .await;
    log_result(
        &app.state::<DesktopState>(),
        pane,
        EventKind::ListingStarted,
        EventKind::ListingFailed,
        &result,
    );
    result
}

#[tauri::command]
pub async fn set_listing_view(
    broker: tauri::State<'_, Broker>,
    remote: tauri::State<'_, DesktopRemote>,
    identity: Identity,
    view: ListingView,
) -> Result<Reply, Fault> {
    listings(&broker, &remote).set_view(identity, view).await
}

/// Applies the recorded folder changes to the listing of `identity`.
#[tauri::command]
pub async fn sync_listing(
    broker: tauri::State<'_, Broker>,
    remote: tauri::State<'_, DesktopRemote>,
    identity: Identity,
) -> Result<SyncReply, Fault> {
    listings(&broker, &remote).sync(identity).await
}

#[tauri::command]
pub async fn locate_entry(
    broker: tauri::State<'_, Broker>,
    remote: tauri::State<'_, DesktopRemote>,
    identity: Identity,
    entry_id: String,
) -> Result<LocateReply, Fault> {
    listings(&broker, &remote).locate(identity, entry_id).await
}

/// Finds the next entry of the shown view whose name starts with `prefix`.
#[tauri::command]
pub async fn find_entry(
    broker: tauri::State<'_, Broker>,
    remote: tauri::State<'_, DesktopRemote>,
    identity: Identity,
    prefix: String,
    after: Option<usize>,
) -> Result<FoundEntry, Fault> {
    listings(&broker, &remote)
        .find(identity, prefix, after)
        .await
}

#[tauri::command]
pub async fn activate_entry(
    window: tauri::WebviewWindow,
    broker: tauri::State<'_, Broker>,
    remote: tauri::State<'_, DesktopRemote>,
    identity: Identity,
    entry_id: String,
    verb: Option<LaunchVerb>,
) -> Result<ActivationReply, Fault> {
    // The window owns any prompt Windows shows while opening the file.
    let owner = window.hwnd().ok().map(|handle| handle.0 as isize);
    listings(&broker, &remote)
        .activate(identity, entry_id, verb.unwrap_or_default(), owner)
        .await
}

#[tauri::command]
pub async fn read_listing(
    broker: tauri::State<'_, Broker>,
    remote: tauri::State<'_, DesktopRemote>,
    desktop: tauri::State<'_, DesktopState>,
    identity: Identity,
    offset: Option<usize>,
) -> Result<Reply, Fault> {
    let pane = identity.pane;
    let result = listings(&broker, &remote).read(identity, offset).await;
    if result.is_err() {
        log_result(
            &desktop,
            pane,
            EventKind::ListingStarted,
            EventKind::ListingFailed,
            &result,
        );
    }
    result
}

#[tauri::command]
pub async fn cancel_listing(
    broker: tauri::State<'_, Broker>,
    remote: tauri::State<'_, DesktopRemote>,
    desktop: tauri::State<'_, DesktopState>,
    identity: Identity,
) -> Result<(), Fault> {
    let result = listings(&broker, &remote).cancel(&identity).await;
    if let Err(error) = &result
        && let Some(logger) = &desktop.logger
    {
        logger.record(LogEvent::new(
            EventKind::CancelFailed,
            u8::try_from(identity.pane).ok().filter(|pane| *pane < 4),
            Some(error.code),
        ));
    }
    result
}

/// Starts a file name search under a folder, ending the one before it.
#[tauri::command]
pub async fn start_name_search(
    app: tauri::AppHandle,
    request: StartNameSearch,
) -> Result<SearchReply, Fault> {
    let (search, remote) = (app.state::<NameSearch>(), app.state::<DesktopRemote>());
    remote.prepare(&app, &request.root)?;
    searches(&search, &remote).start(request).await
}

/// The matches from `request.offset` on and the walk's progress.
#[tauri::command]
pub async fn read_name_search(
    search: tauri::State<'_, NameSearch>,
    remote: tauri::State<'_, DesktopRemote>,
    request: ReadNameSearch,
) -> Result<SearchReply, Fault> {
    searches(&search, &remote).read(request).await
}

#[tauri::command]
pub async fn cancel_name_search(
    search: tauri::State<'_, NameSearch>,
    remote: tauri::State<'_, DesktopRemote>,
    request: CancelNameSearch,
) -> Result<(), Fault> {
    searches(&search, &remote).cancel(request).await
}

/// The folders directly inside one folder, for the tree `request.identity` names.
#[tauri::command]
pub async fn read_tree_folder(
    app: tauri::AppHandle,
    request: ReadTreeFolder,
) -> Result<TreeFolderReply, Fault> {
    let (local, remote) = (app.state::<FolderTrees>(), app.state::<DesktopRemote>());
    remote.prepare(&app, &request.path)?;
    trees(&local, &remote).read(request).await
}

/// Ends a tree's running read.
#[tauri::command]
pub async fn cancel_tree_read(
    local: tauri::State<'_, FolderTrees>,
    remote: tauri::State<'_, DesktopRemote>,
    identity: TreeIdentity,
) -> Result<(), Fault> {
    trees(&local, &remote).cancel(identity).await
}

/// Ends the worker of a tree that is no longer shown.
#[tauri::command]
pub async fn close_tree(
    local: tauri::State<'_, FolderTrees>,
    remote: tauri::State<'_, DesktopRemote>,
    identity: TreeIdentity,
) -> Result<(), Fault> {
    trees(&local, &remote).close(identity).await
}

fn log_result<T>(
    desktop: &DesktopState,
    pane: usize,
    success: EventKind,
    failure: EventKind,
    result: &Result<T, Fault>,
) {
    if let Some(logger) = &desktop.logger {
        let (event, code) = match result {
            Ok(_) => (success, None),
            Err(error) => (failure, Some(error.code)),
        };
        logger.record(LogEvent::new(
            event,
            u8::try_from(pane).ok().filter(|pane| *pane < 4),
            code,
        ));
    }
}
