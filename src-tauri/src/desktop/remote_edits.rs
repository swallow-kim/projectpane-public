//! Files on servers that are edited here, for the main window.
//!
//! `projectpane-edits` is sent without a payload after every change, and the
//! window then reads them with `list_edits`.
use super::{operation_runtime::main_window, remote::DesktopRemote};
use projectpane_core::{
    domain::{Fault, remote::RemotePath},
    platform::editors::{self, EditorChoice},
    services::{
        Broker,
        copy_jobs::NameLanguage,
        remote::edits::{ConflictAnswer, EditView},
    },
};
use tauri::{Manager, State, WebviewWindow};

/// Windows shows its own questions about a program above the window.
fn owner(window: &WebviewWindow) -> Option<isize> {
    window.hwnd().ok().map(|handle| handle.0 as isize)
}

/// Opens a file in an editor. What is saved there from then on goes to the
/// server. One that waits for the person is only told.
#[tauri::command]
pub async fn begin_edit(
    window: WebviewWindow,
    broker: State<'_, Broker>,
    remote: State<'_, DesktopRemote>,
    path: RemotePath,
    editor: EditorChoice,
) -> Result<EditView, Fault> {
    main_window(&window)?;
    let (edits, owner) = (remote.edits(window.app_handle())?, owner(&window));
    let begin = edits.begin(path, editor, |copy, editor| {
        broker.launch_unlisted(move || editors::open(editor, &copy, owner))
    });
    begin.await
}

/// Those of this run, and those that an earlier one has left.
#[tauri::command]
pub async fn list_edits(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
) -> Result<Vec<EditView>, Fault> {
    main_window(&window)?;
    match remote.edits_if_used(window.app_handle()).await? {
        Some(edits) => Ok(edits.list().await),
        None => Ok(Vec::new()),
    }
}

/// Opens a copy once more as it is.
#[tauri::command]
pub async fn reopen_edit(
    window: WebviewWindow,
    broker: State<'_, Broker>,
    remote: State<'_, DesktopRemote>,
    id: String,
    editor: EditorChoice,
) -> Result<(), Fault> {
    main_window(&window)?;
    let (edits, owner) = (remote.edits(window.app_handle())?, owner(&window));
    let reopen = edits.reopen(&id, editor, |copy, editor| {
        broker.launch_unlisted(move || editors::open(editor, &copy, owner))
    });
    reopen.await
}

/// Uploads after a conflict. `language` is for the new name.
#[tauri::command]
pub async fn resolve_edit(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    id: String,
    answer: ConflictAnswer,
    language: NameLanguage,
) -> Result<(), Fault> {
    main_window(&window)?;
    let edits = remote.edits(window.app_handle())?;
    edits.resolve(&id, answer, language).await
}

/// Shows the file of the server beside the copy in Visual Studio Code.
#[tauri::command]
pub async fn compare_edit(
    window: WebviewWindow,
    broker: State<'_, Broker>,
    remote: State<'_, DesktopRemote>,
    id: String,
) -> Result<(), Fault> {
    main_window(&window)?;
    let (edits, owner) = (remote.edits(window.app_handle())?, owner(&window));
    let compare = edits.compare(&id, |theirs, mine| {
        broker.launch_unlisted(move || editors::compare(&theirs, &mine, owner))
    });
    compare.await
}

/// Uploads what was saved without waiting for the next look.
#[tauri::command]
pub async fn upload_edit(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    id: String,
) -> Result<(), Fault> {
    main_window(&window)?;
    let edits = remote.edits(window.app_handle())?;
    edits.upload_now(&id).await
}

/// Ends an edit once everything of it is on the server.
#[tauri::command]
pub async fn finish_edit(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    id: String,
) -> Result<(), Fault> {
    main_window(&window)?;
    remote.edits(window.app_handle())?.finish(&id).await
}

/// Ends an edit and throws away what is not on the server.
#[tauri::command]
pub async fn discard_edit(
    window: WebviewWindow,
    remote: State<'_, DesktopRemote>,
    id: String,
) -> Result<(), Fault> {
    main_window(&window)?;
    remote.edits(window.app_handle())?.discard(&id).await
}
