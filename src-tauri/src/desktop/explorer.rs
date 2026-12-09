use super::operation_runtime::{DesktopOperations, main_window};
use projectpane_core::{
    domain::{
        ActivationKind, Fault, FaultCode, Identity, StaticVerb,
        operations::{OperationSelection, OperationStatus, TransferPreview},
    },
    platform::explorer::{
        self,
        icons::{self, FileIcon},
        static_verbs::{self, VerbScope},
    },
    services::{Broker, operations::OperationCloseState},
};
use serde::Deserialize;
use std::sync::{Arc, atomic::Ordering};
use tauri::{Emitter, WebviewWindow};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportAction {
    Reveal,
    Properties,
    ContextMenu,
    Clipboard,
    AbsolutePath,
    RelativePath,
    Drag,
}

#[tauri::command]
pub fn clipboard_sequence(window: WebviewWindow) -> Result<u32, Fault> {
    main_window(&window)?;
    explorer::clipboard_sequence()
}

#[tauri::command]
pub async fn export_to_explorer(
    window: WebviewWindow,
    broker: tauri::State<'_, Broker>,
    state: tauri::State<'_, DesktopOperations>,
    selection: OperationSelection,
    action: ExportAction,
    base_path: Option<String>,
) -> Result<bool, Fault> {
    main_window(&window)?;
    let _permit = state
        .admission
        .clone()
        .try_acquire_owned()
        .map_err(|_| Fault::new(FaultCode::Busy))?;
    selection.validate()?;
    if state.closing.load(Ordering::Acquire) {
        return Err(Fault::new(FaultCode::Busy));
    }
    if matches!(action, ExportAction::Properties) && selection.entry_ids.len() != 1 {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    let mut paths: Vec<String> = broker
        .resolve_selection(&selection.identity, selection.entry_ids)
        .await?
        .into_iter()
        .map(|target| target.path)
        .collect();
    if matches!(
        action,
        ExportAction::AbsolutePath | ExportAction::RelativePath
    ) {
        let relative_to = if matches!(action, ExportAction::RelativePath) {
            Some(
                base_path
                    .as_deref()
                    .ok_or_else(|| Fault::new(FaultCode::InvalidPath))?,
            )
        } else {
            None
        };
        let text = explorer::path_text::format_paths(&paths, relative_to)?;
        let owner = window
            .hwnd()
            .map_err(|_| Fault::new(FaultCode::InvalidState))?
            .0 as usize;
        return tokio::task::spawn_blocking(move || {
            let _permit = _permit;
            explorer::path_text::copy_text(owner, &text)?;
            Ok(true)
        })
        .await
        .map_err(|_| Fault::new(FaultCode::IoError))?;
    }
    if matches!(action, ExportAction::ContextMenu) {
        let runtime = state.service().await?.state().await?;
        if !runtime.available
            || runtime.close_state != OperationCloseState::Open
            || runtime.operations.iter().any(|operation| {
                matches!(
                    operation.status,
                    OperationStatus::Queued
                        | OperationStatus::Running
                        | OperationStatus::AwaitingUserDecision
                        | OperationStatus::CancelRequested
                        | OperationStatus::InterruptedUnknown
                )
            })
        {
            return Err(Fault::new(FaultCode::Busy));
        }
        let lease = state.shell_menu.begin()?;
        if state.closing.load(Ordering::Acquire) {
            return Err(Fault::new(FaultCode::Busy));
        }
        let owner = window
            .hwnd()
            .map_err(|_| Fault::new(FaultCode::InvalidState))?
            .0 as usize;
        let host = Arc::clone(&state.shell_host);
        return tokio::task::spawn_blocking(move || {
            // Keep admission even when the requesting webview is gone.
            let _permit = _permit;
            let events = window.clone();
            let result = host.show(lease, owner, paths, move |phase| {
                let _ = events.emit("projectpane-shell-menu", phase);
            });
            let phase = match &result {
                Ok(true) => explorer::context_menu::MenuPhase::Invoked,
                Ok(false) => explorer::context_menu::MenuPhase::Cancelled,
                Err(_) => explorer::context_menu::MenuPhase::Failed,
            };
            let _ = window.emit("projectpane-shell-menu", phase);
            result
        })
        .await
        .map_err(|_| Fault::new(FaultCode::WorkerUnavailable))?;
    }
    if matches!(action, ExportAction::Drag) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        window
            .run_on_main_thread(move || {
                let _ = tx.send(explorer::drag_copy(paths));
            })
            .map_err(|_| Fault::new(FaultCode::IoError))?;
        return rx.await.map_err(|_| Fault::new(FaultCode::IoError))?;
    }
    tokio::task::spawn_blocking(move || {
        match action {
            ExportAction::Reveal => explorer::reveal(paths)?,
            ExportAction::Properties => explorer::properties(paths.remove(0))?,
            ExportAction::Clipboard => explorer::copy_to_clipboard(paths)?,
            ExportAction::Drag
            | ExportAction::ContextMenu
            | ExportAction::AbsolutePath
            | ExportAction::RelativePath => unreachable!(),
        }
        Ok(true)
    })
    .await
    .map_err(|_| Fault::new(FaultCode::IoError))?
}

/// Builds and discards a Windows menu on the shell menu thread, so the next
/// Shift+right-click finds the Shell extensions loaded. A failure is only logged.
#[tauri::command]
pub async fn warm_shell_menu(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
) -> Result<(), Fault> {
    main_window(&window)?;
    if state.closing.load(Ordering::Acquire) {
        return Ok(());
    }
    let host = Arc::clone(&state.shell_host);
    let warmed = tokio::task::spawn_blocking(move || {
        let path = std::env::current_exe()?
            .into_os_string()
            .into_string()
            .map_err(|_| Fault::new(FaultCode::InvalidPath))?;
        host.warm(path)
    })
    .await
    .unwrap_or_else(|_| Err(Fault::new(FaultCode::WorkerUnavailable)));
    if let Some(line) = warm_failure_line(&warmed) {
        eprintln!("{line}");
    }
    Ok(())
}

/// The log line for a warm-up that did not prepare the Windows menu. `Busy`
/// is not a failure: a Windows menu was showing when the idle timer fired.
fn warm_failure_line(warmed: &Result<(), Fault>) -> Option<String> {
    match warmed {
        Ok(()) => None,
        Err(fault) if fault.code == FaultCode::Busy => None,
        Err(fault) => Some(format!(
            "shell_menu_warm_failed code={}",
            fault.code.as_str()
        )),
    }
}

/// Windows' small icon and type name for file extensions (`.txt`) and for
/// folders (`folder`). The Shell answers from the key alone; nothing is read
/// from disk.
#[tauri::command]
pub async fn file_icons(window: WebviewWindow, keys: Vec<String>) -> Result<Vec<FileIcon>, Fault> {
    main_window(&window)?;
    icons::validate_keys(&keys)?;
    tokio::task::spawn_blocking(move || icons::file_icons(&keys))
        .await
        .map_err(|_| Fault::new(FaultCode::IoError))?
}

#[tauri::command]
pub async fn import_from_explorer(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
    paths: Option<Vec<String>>,
) -> Result<TransferPreview, Fault> {
    main_window(&window)?;
    let _permit = state
        .admission
        .clone()
        .try_acquire_owned()
        .map_err(|_| Fault::new(FaultCode::Busy))?;
    let paths = match paths {
        Some(paths) => explorer::normalize_import_paths(paths)?,
        None => tokio::task::spawn_blocking(explorer::clipboard_paths)
            .await
            .map_err(|_| Fault::new(FaultCode::IoError))??,
    };
    // Uses the same native capture, identity revalidation, preview and collision rules as internal transfer.
    state.service().await?.capture_external(paths).await
}

/// The longest verb id the frontend can send back: a scope, `|` and a key name.
const MAX_VERB_ID: usize = 300;

/// The item a static verb applies to: an entry of the listing, or with no entry
/// the empty space of the folder the listing opened.
async fn verb_target(
    broker: &Broker,
    identity: &Identity,
    entry_id: Option<String>,
) -> Result<(String, Option<ActivationKind>), Fault> {
    match entry_id {
        Some(entry_id) => {
            let target = broker.resolve_activation(identity, entry_id).await?;
            Ok((target.path, Some(target.kind)))
        }
        None => Ok((broker.listing_path(identity)?, None)),
    }
}

fn verb_scope(path: &str, kind: Option<ActivationKind>) -> VerbScope<'_> {
    kind.map_or(VerbScope::Background, |kind| {
        VerbScope::of_entry(kind, path)
    })
}

/// Lists the static commands Windows registers for an entry, or for the
/// current folder's empty space when `entry_id` is `None`.
#[tauri::command]
pub async fn list_static_verbs(
    window: WebviewWindow,
    broker: tauri::State<'_, Broker>,
    identity: Identity,
    entry_id: Option<String>,
) -> Result<Vec<StaticVerb>, Fault> {
    main_window(&window)?;
    let (path, kind) = verb_target(&broker, &identity, entry_id).await?;
    tokio::task::spawn_blocking(move || static_verbs::registered(verb_scope(&path, kind)))
        .await
        .map_err(|_| Fault::new(FaultCode::IoError))
}

/// Runs a static command listed by `list_static_verbs` for the same item.
#[tauri::command]
pub async fn run_static_verb(
    window: WebviewWindow,
    broker: tauri::State<'_, Broker>,
    identity: Identity,
    entry_id: Option<String>,
    verb_id: String,
) -> Result<(), Fault> {
    main_window(&window)?;
    if verb_id.is_empty() || verb_id.len() > MAX_VERB_ID || verb_id.contains('\0') {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    let (path, kind) = verb_target(&broker, &identity, entry_id).await?;
    // The window owns any prompt Windows shows while running the command.
    let owner = window.hwnd().ok().map(|handle| handle.0 as isize);
    broker
        .launch(identity, move || {
            static_verbs::run(&path, verb_scope(&path, kind), &verb_id, owner)
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_up_logs_the_fault_code_and_not_a_menu_still_showing() {
        assert_eq!(warm_failure_line(&Ok(())), None);
        assert_eq!(warm_failure_line(&Err(Fault::new(FaultCode::Busy))), None);
        assert_eq!(
            warm_failure_line(&Err(Fault::new(FaultCode::WorkerUnavailable))).as_deref(),
            Some("shell_menu_warm_failed code=worker_unavailable")
        );
        assert_eq!(
            warm_failure_line(&Err(Fault::new(FaultCode::InvalidPath))).as_deref(),
            Some("shell_menu_warm_failed code=invalid_path")
        );
    }
}
