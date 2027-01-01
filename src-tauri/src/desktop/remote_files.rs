//! Files on servers for the main window. What takes long goes on as a job under
//! the id that the window gives it. `projectpane-copy-jobs` tells of these jobs
//! as well, and the window then reads them with `list_transfers`.
use super::{
    copy_jobs::{blocking, not_closing, ready},
    operation_runtime::{DesktopOperations, main_window},
    remote::DesktopRemote,
};
use projectpane_core::{
    domain::{EntryKind, Fault, FaultCode, remote::RemotePath},
    services::{
        copy_jobs::{NameLanguage, OutcomeFilter},
        remote::{
            Stop,
            jobs::{RemoteJob, RemoteJobs, RemoteOutcomes},
            manage::{ModeChange, NewKind, Selected},
            transfer::{Choice, TransferPlan, TransferRequest},
        },
    },
};
use serde::Deserialize;
use std::path::PathBuf;
use tauri::{Manager, State, WebviewWindow};

/// Items in one folder on a server.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerItems {
    folder: RemotePath,
    names: Vec<String>,
    /// What their rows showed.
    kinds: Option<Vec<EntryKind>>,
}

impl ServerItems {
    fn paths(&self) -> Result<Vec<RemotePath>, Fault> {
        self.names
            .iter()
            .map(|name| self.folder.join(name))
            .collect()
    }

    fn selected(self) -> Result<Selected, Fault> {
        let paths = self.paths()?;
        let kinds = self.kinds;
        Ok(Selected { paths, kinds })
    }
}

/// The items of this PC in a sealed capture.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapturedItems {
    capture: String,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum TransferItems {
    Server(ServerItems),
    Captured(CapturedItems),
}

/// The folder that something is copied to.
#[derive(Debug, PartialEq, Eq)]
enum Place {
    Server(RemotePath),
    Pc(PathBuf),
}

impl Place {
    fn parse(text: String) -> Result<Self, Fault> {
        if let Some(path) = RemotePath::parse(&text) {
            return path.map(Self::Server);
        }
        let path = PathBuf::from(text);
        if !path.is_absolute() {
            return Err(Fault::new(FaultCode::InvalidPath));
        }
        Ok(Self::Pc(path))
    }
}

/// Looks at everything that would be copied to `target`, a folder of this PC or
/// on a server. Nothing is copied before `start_transfer`.
#[tauri::command]
pub async fn plan_transfer(
    window: WebviewWindow,
    operations: State<'_, DesktopOperations>,
    remote: State<'_, DesktopRemote>,
    id: String,
    items: TransferItems,
    target: String,
) -> Result<TransferPlan, Fault> {
    main_window(&window)?;
    let collect = async |stop: Stop| match (items, Place::parse(target)?) {
        (TransferItems::Captured(items), Place::Server(target)) => {
            let copies = ready(&operations).await?;
            let collect = move || copies.export_paths(&items.capture, || stop.check());
            let paths = blocking(collect).await?;
            let sources = paths.into_iter().map(PathBuf::from).collect();
            Ok(TransferRequest::Upload { sources, target })
        }
        (TransferItems::Server(items), Place::Pc(target)) => Ok(TransferRequest::Download {
            sources: items.paths()?,
            target,
        }),
        (TransferItems::Server(items), Place::Server(target)) => Ok(TransferRequest::ServerCopy {
            sources: items.paths()?,
            target,
        }),
        (TransferItems::Captured(_), Place::Pc(_)) => Err(Fault::new(FaultCode::InvalidRequest)),
    };
    let transfers = remote.transfers(window.app_handle())?;
    transfers.plan(id, collect).await
}

/// Copies what was planned, as a job with the id of the plan.
#[tauri::command]
pub async fn start_transfer(
    window: WebviewWindow,
    operations: State<'_, DesktopOperations>,
    remote: State<'_, DesktopRemote>,
    id: String,
    choice: Choice,
    language: NameLanguage,
) -> Result<(), Fault> {
    main_window(&window)?;
    not_closing(&operations)?;
    let transfers = remote.transfers(window.app_handle())?;
    transfers.start(&id, choice, language)
}

/// Ends a job, gives up a plan, or lets nothing begin that has this id. This can
/// come before the core has heard of it, or when it is over.
#[tauri::command]
pub async fn cancel_transfer(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    id: String,
) -> Result<(), Fault> {
    main_window(&window)?;
    remote.transfers(window.app_handle())?.cancel(&id);
    Ok(())
}

/// The jobs of this run, in the order they began.
#[tauri::command]
pub async fn list_transfers(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
) -> Result<Vec<RemoteJob>, Fault> {
    main_window(&window)?;
    let jobs = remote.current_jobs().map(RemoteJobs::list);
    Ok(jobs.unwrap_or_default())
}

/// With `shown` the window puts them in front of somebody. Files that are not
/// whole do not hold the app open any more after that.
#[tauri::command]
pub async fn read_transfer_outcomes(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    id: String,
    offset: u64,
    limit: usize,
    filter: OutcomeFilter,
    shown: Option<bool>,
) -> Result<RemoteOutcomes, Fault> {
    main_window(&window)?;
    let jobs = remote.current_jobs();
    let jobs = jobs.ok_or_else(|| Fault::new(FaultCode::NotFound))?;
    match shown.unwrap_or_default() {
        true => jobs.show(&id, offset, limit, filter),
        false => jobs.outcomes(&id, offset, limit, filter),
    }
}

/// Makes an empty file or folder, and tells its path.
#[tauri::command]
pub async fn remote_create(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    folder: RemotePath,
    name: String,
    kind: NewKind,
) -> Result<RemotePath, Fault> {
    main_window(&window)?;
    let files = remote.files(window.app_handle())?;
    files.create(&folder, &name, kind).await
}

/// Gives something another name in its folder, and tells its new path.
#[tauri::command]
pub async fn remote_rename(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    folder: RemotePath,
    name: String,
    new_name: String,
) -> Result<RemotePath, Fault> {
    main_window(&window)?;
    let files = remote.files(window.app_handle())?;
    files.rename(&folder, &name, &new_name).await
}

/// Moves items into another folder of their server.
#[tauri::command]
pub async fn remote_move(
    window: WebviewWindow,
    operations: State<'_, DesktopOperations>,
    remote: State<'_, DesktopRemote>,
    id: String,
    items: ServerItems,
    target: RemotePath,
) -> Result<(), Fault> {
    main_window(&window)?;
    not_closing(&operations)?;
    let files = remote.files(window.app_handle())?;
    files.move_into(id, items.paths()?, target).await
}

/// Deletes items for good: a server has no Recycle Bin.
#[tauri::command]
pub async fn remote_delete(
    window: WebviewWindow,
    operations: State<'_, DesktopOperations>,
    remote: State<'_, DesktopRemote>,
    id: String,
    items: ServerItems,
) -> Result<(), Fault> {
    main_window(&window)?;
    not_closing(&operations)?;
    let files = remote.files(window.app_handle())?;
    files.delete(id, items.selected()?).await
}

/// Changes permissions, with `recursive` also of everything in the folders.
#[tauri::command]
pub async fn remote_set_mode(
    window: WebviewWindow,
    operations: State<'_, DesktopOperations>,
    remote: State<'_, DesktopRemote>,
    id: String,
    items: ServerItems,
    change: ModeChange,
    recursive: bool,
) -> Result<(), Fault> {
    main_window(&window)?;
    not_closing(&operations)?;
    let files = remote.files(window.app_handle())?;
    files
        .set_mode(id, items.selected()?, change, recursive)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(json: &str) -> Result<TransferItems, serde_json::Error> {
        serde_json::from_str(json)
    }

    #[test]
    fn items_are_of_a_server_or_of_a_capture() {
        let server = items(r#"{"folder":"sftp://web/srv","names":["a","b c"]}"#).unwrap();
        let TransferItems::Server(server) = server else {
            panic!("{server:?}");
        };
        let paths = server.paths().unwrap();
        let paths: Vec<_> = paths.iter().map(ToString::to_string).collect();
        assert_eq!(paths, ["sftp://web/srv/a", "sftp://web/srv/b c"]);
        // An older window says nothing about what they are.
        assert!(server.selected().unwrap().kinds.is_none());
        let server =
            items(r#"{"folder":"sftp://web/srv","names":["a","b"],"kinds":["link","unknown"]}"#);
        let TransferItems::Server(server) = server.unwrap() else {
            panic!();
        };
        let selected = server.selected().unwrap();
        assert_eq!(selected.paths.len(), 2);
        assert_eq!(
            selected.kinds,
            Some(vec![EntryKind::Link, EntryKind::Unknown])
        );

        let captured = items(r#"{"capture":"x"}"#).unwrap();
        assert!(matches!(captured, TransferItems::Captured(items) if items.capture == "x"));
        for bad in [
            r#"{"folder":"sftp://web/srv"}"#,
            r#"{"folder":"C:\\srv","names":["a"]}"#,
            r#"{"capture":"x","names":["a"]}"#,
            r#"{"folder":"sftp://web/srv","names":["a"],"kinds":["device"]}"#,
        ] {
            assert!(items(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_name_never_leads_out_of_its_folder() {
        for name in ["..", ".", "", "../x", "/etc", "a/b"] {
            let folder = RemotePath::parse("sftp://web/srv").unwrap().unwrap();
            let names = vec!["a".to_owned(), name.to_owned()];
            let kinds = None;
            let refused = ServerItems {
                folder,
                names,
                kinds,
            }
            .paths();
            assert_eq!(refused.unwrap_err().code, FaultCode::InvalidPath, "{name}");
        }
    }

    #[test]
    fn a_target_is_on_a_server_or_a_whole_path_of_this_pc() {
        let server = Place::parse("sftp://web/srv".to_owned()).unwrap();
        assert!(matches!(server, Place::Server(path) if path.path() == "/srv"));
        for path in [r"C:\work", r"\\server\share\work"] {
            let place = Place::parse(path.to_owned());
            assert_eq!(place, Ok(Place::Pc(PathBuf::from(path))), "{path}");
        }
        for bad in ["", "work", r"C:work", r"\work", "sftp://", "sftp:///srv"] {
            assert!(Place::parse(bad.to_owned()).is_err(), "{bad}");
        }
    }
}
