use super::operation_runtime::{DesktopOperations, main_window};
use projectpane_core::{
    domain::{
        ActivationKind, ActivationTarget, Fault, FaultCode, Identity, InstalledPrograms,
        MAX_ACTIVATION_BATCH, ProgramItems, StaticVerb,
        operations::{OperationSelection, OperationStatus, TransferPreview},
    },
    platform::explorer::{
        self, FolderProgram, ItemProgram,
        clipboard::{self, ClipboardState},
        context_menu::MenuPhase,
        extensions::{self, ItemKind, ProgramClass},
        folder_picker::{self, PickRequest, Wanted},
        icons::{self, FileIcon},
        shell_client::ShellHostClient,
        shell_protocol::{ExtensionTarget, MAX_EXTENSIONS},
        static_verbs::{self, VerbScope},
    },
    services::{Broker, operations::OperationCloseState},
};
use serde::Deserialize;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, atomic::Ordering},
};
use tauri::{Emitter, WebviewWindow};
use tokio::sync::OwnedSemaphorePermit;

/// Where a Windows menu reports its phases.
type PhaseSink = Box<dyn Fn(MenuPhase) + Send + Sync>;

/// The key a prepared Windows menu is kept under: the listing and its
/// selected entries, in any order.
fn shell_menu_key(identity: &Identity, entry_ids: &[String]) -> u64 {
    let mut ids: Vec<&str> = entry_ids.iter().map(String::as_str).collect();
    ids.sort_unstable();
    let mut hasher = DefaultHasher::new();
    identity.pane.hash(&mut hasher);
    identity.tab_id.hash(&mut hasher);
    identity.request_id.hash(&mut hasher);
    identity.generation.hash(&mut hasher);
    ids.hash(&mut hasher);
    hasher.finish()
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportAction {
    Reveal,
    Properties,
    ContextMenu,
    AbsolutePath,
    RelativePath,
    Drag,
}

/// Puts only `marker` on the Windows clipboard, claiming it for a cut held in
/// the app. The number returned can still advance afterwards.
#[tauri::command]
pub async fn mark_cut_clipboard(window: WebviewWindow, marker: String) -> Result<u32, Fault> {
    main_window(&window)?;
    tokio::task::spawn_blocking(move || clipboard::publish_cut_marker(&marker))
        .await
        .map_err(|_| Fault::new(FaultCode::IoError))?
}

/// Only the clipboard's number; the clipboard itself is never opened.
#[tauri::command]
pub fn clipboard_sequence(window: WebviewWindow) -> Result<u32, Fault> {
    main_window(&window)?;
    clipboard::current_sequence()
}

/// The clipboard's number, this app's marker, whether files are offered and
/// the drop effect. Never the file list. For files that go to a server it is
/// about what was there with the number `sequence`.
#[tauri::command]
pub async fn clipboard_state(
    window: WebviewWindow,
    sequence: Option<u32>,
) -> Result<ClipboardState, Fault> {
    main_window(&window)?;
    let read = move || match sequence {
        Some(chosen) => clipboard::read_chosen_state(chosen),
        None => clipboard::read_state(),
    };
    tokio::task::spawn_blocking(read)
        .await
        .map_err(|_| Fault::new(FaultCode::IoError))?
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
    let menu_key = shell_menu_key(&selection.identity, &selection.entry_ids);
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
        return show_windows_menu(&window, &state, _permit, |host, owner, phase| async move {
            host.show(owner, Some(menu_key), paths, phase).await
        })
        .await;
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

/// Shows a Windows menu in the shell menu host through `show` and tells the
/// page when it is over. `Busy` while the app runs or closes file operations,
/// or another Windows menu is open.
async fn show_windows_menu<F, Fut>(
    window: &WebviewWindow,
    state: &DesktopOperations,
    permit: OwnedSemaphorePermit,
    show: F,
) -> Result<bool, Fault>
where
    F: FnOnce(Arc<ShellHostClient>, usize, PhaseSink) -> Fut,
    Fut: Future<Output = Result<bool, Fault>>,
{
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
    let events = window.clone();
    // The menu is shown by the host process. A menu `prepare_shell_menu`
    // built for this selection is shown as it is; any other kept menu is
    // dropped and this one is built. Admission and the lease are held
    // until the host answers, so a second request stays `Busy`.
    let result = show(
        host,
        owner,
        Box::new(move |phase| {
            let _ = events.emit("projectpane-shell-menu", phase);
        }),
    )
    .await;
    let phase = match &result {
        Ok(true) => MenuPhase::Invoked,
        Ok(false) => MenuPhase::Cancelled,
        Err(_) => MenuPhase::Failed,
    };
    // The final phase goes out while the lease is still held, so a new
    // request cannot start before the page has seen this one end.
    let _ = window.emit("projectpane-shell-menu", phase);
    drop(lease);
    drop(permit);
    result
}

/// Shows the Windows menu of the empty space of the folder the listing opened.
#[tauri::command]
pub async fn show_folder_menu(
    window: WebviewWindow,
    broker: tauri::State<'_, Broker>,
    state: tauri::State<'_, DesktopOperations>,
    identity: Identity,
) -> Result<bool, Fault> {
    main_window(&window)?;
    let permit = state
        .admission
        .clone()
        .try_acquire_owned()
        .map_err(|_| Fault::new(FaultCode::Busy))?;
    if state.closing.load(Ordering::Acquire) {
        return Err(Fault::new(FaultCode::Busy));
    }
    let path = broker.listing_path(&identity)?;
    show_windows_menu(&window, &state, permit, |host, owner, phase| async move {
        host.show_background(owner, path, phase).await
    })
    .await
}

/// The installed programs the right-click menu can offer.
#[tauri::command]
pub async fn installed_menu_programs(window: WebviewWindow) -> Result<InstalledPrograms, Fault> {
    main_window(&window)?;
    tokio::task::spawn_blocking(explorer::menu_programs::installed)
        .await
        .map_err(|_| Fault::new(FaultCode::IoError))
}

/// Shows the Windows dialog to select a folder or a file from the helper process,
/// one at a time.
pub struct FolderPicker {
    worker: std::path::PathBuf,
    open: std::sync::atomic::AtomicBool,
}

impl FolderPicker {
    pub fn new(worker: std::path::PathBuf) -> Self {
        Self {
            worker,
            open: std::sync::atomic::AtomicBool::new(false),
        }
    }

    async fn pick(
        &self,
        window: &WebviewWindow,
        wanted: Wanted,
        start: Option<String>,
        title: String,
    ) -> Result<Option<String>, Fault> {
        main_window(window)?;
        if self.open.swap(true, Ordering::AcqRel) {
            return Err(Fault::new(FaultCode::Busy));
        }
        let _claim = PickerClaim(&self.open);
        let owner = window
            .hwnd()
            .ok()
            .map_or(0, |handle| handle.0 as usize as u64);
        let request = PickRequest {
            owner,
            wanted,
            start,
            title,
        };
        folder_picker::pick(&self.worker, request).await
    }
}

/// Clears `FolderPicker::open` when the command returns or is dropped.
struct PickerClaim<'a>(&'a std::sync::atomic::AtomicBool);
impl Drop for PickerClaim<'_> {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Lets the user choose a folder in the Windows dialog. `start` is where the
/// dialog opens; `None` is returned when the dialog is cancelled.
#[tauri::command]
pub async fn pick_folder(
    window: WebviewWindow,
    picker: tauri::State<'_, FolderPicker>,
    start: Option<String>,
    title: String,
) -> Result<Option<String>, Fault> {
    let start = start.filter(|start| !start.trim().is_empty());
    picker.pick(&window, Wanted::Folder, start, title).await
}

/// The same for the key file of a server. `start` is the file that is named now.
#[tauri::command]
pub async fn pick_key_file(
    window: WebviewWindow,
    picker: tauri::State<'_, FolderPicker>,
    start: Option<String>,
    title: String,
) -> Result<Option<String>, Fault> {
    let home = std::env::home_dir();
    let start = folder_picker::key_folder(&start.unwrap_or_default(), home.as_deref());
    picker.pick(&window, Wanted::File, start, title).await
}

/// Opens the folder the listing opened in `program`.
#[tauri::command]
pub async fn open_folder_in(
    window: WebviewWindow,
    broker: tauri::State<'_, Broker>,
    identity: Identity,
    program: FolderProgram,
) -> Result<(), Fault> {
    main_window(&window)?;
    let path = broker.listing_path(&identity)?;
    // The window owns any prompt Windows shows while starting the program.
    let owner = window.hwnd().ok().map(|handle| handle.0 as isize);
    broker
        .launch(identity, move || {
            explorer::open_folder_in(&path, program, owner)
        })
        .await
}

/// Opens entries of the listing together in `program`.
#[tauri::command]
pub async fn open_items_in(
    window: WebviewWindow,
    broker: tauri::State<'_, Broker>,
    identity: Identity,
    entry_ids: Vec<String>,
    program: ItemProgram,
) -> Result<(), Fault> {
    main_window(&window)?;
    if entry_ids.len() > MAX_ACTIVATION_BATCH {
        return Err(Fault::new(FaultCode::ResourceLimit));
    }
    let items = broker.resolve_selection(&identity, entry_ids).await?;
    // The window owns any prompt Windows shows while starting the program.
    let owner = window.hwnd().ok().map(|handle| handle.0 as isize);
    broker
        .launch(identity, move || {
            explorer::open_items_in(&items, program, owner)
        })
        .await
}

/// Builds and discards a Windows menu in the shell menu host, so the next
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
    let warmed = match std::env::current_exe()
        .map_err(Fault::from)
        .and_then(|path| {
            path.into_os_string()
                .into_string()
                .map_err(|_| Fault::new(FaultCode::InvalidPath))
        }) {
        Ok(path) => state.shell_host.warm(path).await,
        Err(fault) => Err(fault),
    };
    if let Some(line) = warm_failure_line(&warmed) {
        eprintln!("{line}");
    }
    Ok(())
}

/// The log line for a warm-up that did not prepare the Windows menu. `Busy`
/// is not a failure: a Windows menu was showing when the idle timer fired.
fn warm_failure_line(warmed: &Result<(), Fault>) -> Option<String> {
    shell_menu_failure_line("shell_menu_warm_failed", warmed)
}

/// The log line for a Windows menu that could not be built ahead. `Busy` is
/// not a failure: a Windows menu was requested or showing.
fn prepare_failure_line(prepared: &Result<(), Fault>) -> Option<String> {
    shell_menu_failure_line("shell_menu_prepare_failed", prepared)
}

fn shell_menu_failure_line(event: &str, result: &Result<(), Fault>) -> Option<String> {
    match result {
        Ok(()) => None,
        Err(fault) if fault.code == FaultCode::Busy => None,
        Err(fault) => Some(format!("{event} code={}", fault.code.as_str())),
    }
}

/// Builds the Windows menu for a selection in the shell menu host when the
/// app menu opens, so choosing "Windows menu" there shows it without the build.
/// Only a speed-up: the app neither waits for it nor shows its failure. It gives
/// way to a Windows menu requested or showing (`Busy`). A failed build is
/// logged; a selection that does not resolve (such as one with a link) is not.
#[tauri::command]
pub async fn prepare_shell_menu(
    window: WebviewWindow,
    broker: tauri::State<'_, Broker>,
    state: tauri::State<'_, DesktopOperations>,
    identity: Identity,
    entry_ids: Vec<String>,
) -> Result<(), Fault> {
    main_window(&window)?;
    let selection = OperationSelection {
        identity,
        entry_ids,
    };
    selection.validate()?;
    if selection.entry_ids.len() > MAX_ACTIVATION_BATCH {
        return Err(Fault::new(FaultCode::ResourceLimit));
    }
    if state.closing.load(Ordering::Acquire) || state.shell_menu.active() {
        return Err(Fault::new(FaultCode::Busy));
    }
    let key = shell_menu_key(&selection.identity, &selection.entry_ids);
    let paths: Vec<String> = broker
        .resolve_ahead(&selection.identity, selection.entry_ids)
        .await?
        .into_iter()
        .map(|target| target.path)
        .collect();
    let prepared = state.shell_host.prepare(key, paths).await;
    if let Some(line) = prepare_failure_line(&prepared) {
        eprintln!("{line}");
    }
    prepared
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

/// What the extensions are asked about: `items` of the listing, or without any
/// the empty space of the folder at `path`. The first item says whether the
/// extensions for files or for folders are asked, as in Windows.
fn extension_target(path: String, items: Vec<ActivationTarget>) -> (ExtensionTarget, ItemKind) {
    let Some(first) = items.first() else {
        return (ExtensionTarget::Space { path }, ItemKind::Space);
    };
    let kind = match first.kind {
        ActivationKind::File => ItemKind::File,
        ActivationKind::Folder => ItemKind::Folder,
    };
    let paths = items.into_iter().map(|item| item.path).collect();
    (ExtensionTarget::Items { paths }, kind)
}

/// The installed extensions of `programs` for `kind`; a program that has none
/// is refused.
async fn extension_classes(
    programs: Vec<String>,
    kind: ItemKind,
) -> Result<Vec<ProgramClass>, Fault> {
    tokio::task::spawn_blocking(move || {
        extensions::classes(&extensions::installed_extensions(), &programs, kind)
    })
    .await
    .map_err(|_| Fault::new(FaultCode::IoError))?
}

/// Lists what the extensions of `programs` offer for entries of the listing, or
/// for the current folder's empty space without any. They are read in the shell
/// menu host, so one that hangs or crashes is only left out.
#[tauri::command]
pub async fn list_extension_items(
    window: WebviewWindow,
    broker: tauri::State<'_, Broker>,
    state: tauri::State<'_, DesktopOperations>,
    identity: Identity,
    entry_ids: Vec<String>,
    programs: Vec<String>,
) -> Result<Vec<ProgramItems>, Fault> {
    main_window(&window)?;
    if entry_ids.len() > MAX_ACTIVATION_BATCH || programs.len() > MAX_EXTENSIONS {
        return Err(Fault::new(FaultCode::ResourceLimit));
    }
    if state.closing.load(Ordering::Acquire) || state.shell_menu.active() {
        return Err(Fault::new(FaultCode::Busy));
    }
    let path = broker.listing_path(&identity)?;
    let items = if entry_ids.is_empty() {
        Vec::new()
    } else {
        broker.resolve_ahead(&identity, entry_ids).await?
    };
    let (target, kind) = extension_target(path, items);
    let classes = extension_classes(programs, kind).await?;
    state.shell_host.list_extensions(target, classes).await
}

/// Runs an item `list_extension_items` returned for the same entries; false when
/// nothing ran.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn run_extension_item(
    window: WebviewWindow,
    broker: tauri::State<'_, Broker>,
    state: tauri::State<'_, DesktopOperations>,
    identity: Identity,
    entry_ids: Vec<String>,
    program: String,
    class: String,
    command: u32,
    label: String,
) -> Result<bool, Fault> {
    main_window(&window)?;
    let permit = state
        .admission
        .clone()
        .try_acquire_owned()
        .map_err(|_| Fault::new(FaultCode::Busy))?;
    if entry_ids.len() > MAX_ACTIVATION_BATCH {
        return Err(Fault::new(FaultCode::ResourceLimit));
    }
    if state.closing.load(Ordering::Acquire) {
        return Err(Fault::new(FaultCode::Busy));
    }
    let path = broker.listing_path(&identity)?;
    let items = if entry_ids.is_empty() {
        Vec::new()
    } else {
        broker.resolve_selection(&identity, entry_ids).await?
    };
    let (target, kind) = extension_target(path, items);
    // The page may only name an extension that is listed for this item.
    let listed = extension_classes(vec![program], kind).await?;
    if !listed.iter().any(|one| one.class == class) {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    show_windows_menu(&window, &state, permit, |host, owner, phase| async move {
        host.run_extension(owner, target, class, command, label, phase)
            .await
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_item_chooses_which_extensions_are_asked() {
        let item = |kind, path: &str| ActivationTarget {
            kind,
            path: path.into(),
        };
        let (target, kind) = extension_target("C:\\Work".into(), Vec::new());
        assert_eq!(kind, ItemKind::Space);
        assert_eq!(
            target,
            ExtensionTarget::Space {
                path: "C:\\Work".into()
            }
        );
        let both = [
            item(ActivationKind::Folder, "C:\\Work\\b"),
            item(ActivationKind::File, "C:\\Work\\a.txt"),
        ];
        let (target, kind) = extension_target("C:\\Work".into(), both.to_vec());
        assert_eq!(kind, ItemKind::Folder);
        assert_eq!(
            target,
            ExtensionTarget::Items {
                paths: vec!["C:\\Work\\b".into(), "C:\\Work\\a.txt".into()]
            }
        );
        let (_, kind) = extension_target("C:\\Work".into(), both[1..].to_vec());
        assert_eq!(kind, ItemKind::File);
    }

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

    #[test]
    fn prepare_logs_the_fault_code_and_not_a_menu_still_showing() {
        assert_eq!(prepare_failure_line(&Ok(())), None);
        assert_eq!(
            prepare_failure_line(&Err(Fault::new(FaultCode::Busy))),
            None
        );
        assert_eq!(
            prepare_failure_line(&Err(Fault::new(FaultCode::IoError))).as_deref(),
            Some("shell_menu_prepare_failed code=io_error")
        );
    }

    #[test]
    fn shell_failure_lines_name_the_new_codes() {
        assert_eq!(
            shell_menu_failure_line(
                "shell_menu_prepare_failed",
                &Err(Fault::new(FaultCode::ShellHostUnresponsive))
            ),
            Some("shell_menu_prepare_failed code=shell_host_unresponsive".into())
        );
        assert_eq!(
            shell_menu_failure_line(
                "shell_menu_prepare_failed",
                &Err(Fault::new(FaultCode::Busy))
            ),
            None
        );
    }

    #[test]
    fn shell_menu_key_is_unchanged_by_the_host_move() {
        let identity = Identity {
            pane: 0,
            tab_id: "tab-1".into(),
            request_id: "request-1".into(),
            generation: 1,
        };
        let ids = |names: &[&str]| {
            names
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>()
        };
        let key = shell_menu_key(&identity, &ids(&["b", "a"]));
        assert_eq!(key, shell_menu_key(&identity, &ids(&["a", "b"])));
        let mut next = identity.clone();
        next.generation = 2;
        assert_ne!(key, shell_menu_key(&next, &ids(&["a", "b"])));
    }

    #[test]
    fn shell_menu_key_ignores_order_but_not_the_listing_or_the_selection() {
        let identity = Identity {
            pane: 0,
            tab_id: "tab-1".into(),
            request_id: "request-1".into(),
            generation: 1,
        };
        let ids = |names: &[&str]| {
            names
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>()
        };
        let key = shell_menu_key(&identity, &ids(&["a", "b"]));
        assert_eq!(key, shell_menu_key(&identity, &ids(&["b", "a"])));
        assert_ne!(key, shell_menu_key(&identity, &ids(&["a"])));
        assert_ne!(key, shell_menu_key(&identity, &ids(&["a", "c"])));
        let mut reread = identity.clone();
        reread.request_id = "request-2".into();
        assert_ne!(key, shell_menu_key(&reread, &ids(&["a", "b"])));
        let mut other_pane = identity.clone();
        other_pane.pane = 1;
        assert_ne!(key, shell_menu_key(&other_pane, &ids(&["a", "b"])));
    }
}
