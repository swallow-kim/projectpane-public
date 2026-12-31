//! Bounded copy-only desktop commands. Every filesystem call runs off the UI thread.
use super::operation_runtime::{DesktopOperations, main_window};
use projectpane_core::{
    domain::{Fault, FaultCode, operations::OperationSelection},
    platform::explorer,
    services::{Broker, copy_jobs::*},
};
use serde::Deserialize;
use std::sync::atomic::Ordering;
use tauri::WebviewWindow;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Id {
    pub id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Append {
    id: String,
    selection: Option<OperationSelection>,
    paths: Option<Vec<String>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    id: String,
    offset: u64,
    limit: usize,
    #[serde(default)]
    filter: OutcomeFilter,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportAction {
    Drag,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Publish {
    id: String,
    marker: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Export {
    id: String,
    action: ExportAction,
}
pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Fault> + Send + 'static,
) -> Result<T, Fault> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Fault::new(FaultCode::WorkerUnavailable))?
}
/// Nothing starts any more while the app closes.
pub(super) fn not_closing(state: &DesktopOperations) -> Result<(), Fault> {
    if state.closing.load(Ordering::Acquire) {
        return Err(Fault::new(FaultCode::Busy));
    }
    Ok(())
}
pub(super) async fn ready(state: &DesktopOperations) -> Result<std::sync::Arc<CopyJobs>, Fault> {
    not_closing(state)?;
    copies(state).await
}
pub(super) async fn copies(state: &DesktopOperations) -> Result<std::sync::Arc<CopyJobs>, Fault> {
    let _ = state.service().await;
    state
        .copies
        .get()
        .cloned()
        .unwrap_or_else(|| Err(Fault::new(FaultCode::InvalidState)))
}
#[tauri::command]
pub async fn begin_copy_capture(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
) -> Result<Capture, Fault> {
    main_window(&window)?;
    let jobs = ready(&state).await?;
    blocking(move || jobs.begin_capture()).await
}
#[tauri::command]
pub async fn append_copy_capture(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
    broker: tauri::State<'_, Broker>,
    request: Append,
) -> Result<Capture, Fault> {
    main_window(&window)?;
    let jobs = ready(&state).await?;
    let paths = match (request.selection, request.paths) {
        (Some(selection), None) => {
            selection.validate()?;
            if selection.entry_ids.len() > CHUNK_ITEMS {
                return Err(Fault::new(FaultCode::ResourceLimit));
            }
            broker
                .resolve_selection(&selection.identity, selection.entry_ids)
                .await?
                .into_iter()
                .map(|target| target.path)
                .collect()
        }
        (None, Some(paths)) => explorer::normalize_import_paths(paths)?,
        _ => return Err(Fault::new(FaultCode::InvalidRequest)),
    };
    blocking(move || jobs.append_bounded(&request.id, paths)).await
}
#[tauri::command]
pub async fn seal_copy_capture(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
    request: Id,
) -> Result<Capture, Fault> {
    main_window(&window)?;
    let jobs = ready(&state).await?;
    blocking(move || jobs.seal(&request.id)).await
}
#[tauri::command]
pub async fn discard_copy_capture(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
    request: Id,
) -> Result<(), Fault> {
    main_window(&window)?;
    let jobs = copies(&state).await?;
    blocking(move || jobs.discard_capture(&request.id)).await
}
#[tauri::command]
pub async fn capture_copy_clipboard(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
    accept_cut: Option<bool>,
    sequence: Option<u32>,
) -> Result<Capture, Fault> {
    main_window(&window)?;
    let accept_cut = accept_cut.unwrap_or(false);
    let jobs = ready(&state).await?;
    blocking(move || {
        let capture = jobs.begin_capture()?;
        let result = explorer::visit_clipboard_paths(accept_cut, sequence, |path| {
            jobs.append(&capture.id, vec![path]).map(|_| ())
        });
        match result {
            Ok(()) => jobs.seal(&capture.id),
            Err(error) => {
                let _ = jobs.discard_capture(&capture.id);
                Err(error)
            }
        }
    })
    .await
}
/// Starts a copy. With `new_names`, copies in its scope get a new name when
/// theirs is taken in the destination.
#[tauri::command]
pub async fn begin_copy_job(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
    request: BeginJob,
    new_names: Option<NewNames>,
) -> Result<StartedCopy, Fault> {
    main_window(&window)?;
    let jobs = ready(&state).await?;
    let result = blocking(move || {
        let (job, names) = match new_names {
            Some(new_names) => jobs.begin_new_names(request, new_names)?,
            None => (jobs.begin(request)?, Vec::new()),
        };
        Ok(StartedCopy::new(job, names))
    })
    .await;
    state.copy_jobs_changed.notify_one();
    result
}
/// Starts a recycle or permanent delete of a sealed capture's roots, owned by
/// the calling window.
#[tauri::command]
pub async fn begin_delete_job(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
    request: BeginDelete,
) -> Result<Snapshot, Fault> {
    main_window(&window)?;
    let owner = window
        .hwnd()
        .map(|handle| handle.0 as usize)
        .map_err(|_| Fault::new(FaultCode::InvalidState))?;
    let jobs = ready(&state).await?;
    let result = blocking(move || jobs.begin_delete(request, owner)).await;
    state.copy_jobs_changed.notify_one();
    result
}
/// Summarizes a sealed capture from its manifest; reads no item.
#[tauri::command]
pub async fn describe_copy_capture(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
    request: Id,
) -> Result<CaptureSummary, Fault> {
    main_window(&window)?;
    let jobs = copies(&state).await?;
    blocking(move || jobs.describe_capture(&request.id)).await
}
#[tauri::command]
pub async fn get_copy_job(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
    request: Id,
) -> Result<Snapshot, Fault> {
    main_window(&window)?;
    let jobs = copies(&state).await?;
    blocking(move || jobs.snapshot(&request.id)).await
}
#[tauri::command]
pub async fn list_copy_jobs(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
) -> Result<Vec<Snapshot>, Fault> {
    main_window(&window)?;
    let jobs = copies(&state).await?;
    blocking(move || jobs.list()).await
}
#[tauri::command]
pub async fn cancel_copy_job(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
    request: Id,
) -> Result<Snapshot, Fault> {
    main_window(&window)?;
    let jobs = copies(&state).await?;
    let result = blocking(move || jobs.cancel(&request.id)).await;
    state.copy_jobs_changed.notify_one();
    result
}
#[tauri::command]
pub async fn read_copy_job_outcomes(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
    request: Page,
) -> Result<OutcomePage, Fault> {
    main_window(&window)?;
    let jobs = copies(&state).await?;
    blocking(move || jobs.outcomes(&request.id, request.offset, request.limit, request.filter))
        .await
}
/// Puts a sealed capture's roots on the Windows clipboard as a copy tagged with
/// `marker`. The capture stays; the number returned can still advance afterwards.
#[tauri::command]
pub async fn publish_copy_capture(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
    request: Publish,
) -> Result<u32, Fault> {
    main_window(&window)?;
    let jobs = ready(&state).await?;
    let Publish { id, marker } = request;
    let paths = blocking(move || jobs.export_paths(&id, || Ok(()))).await?;
    blocking(move || explorer::clipboard::publish_copy(paths, &marker)).await
}
#[tauri::command]
pub async fn export_copy_capture(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
    request: Export,
) -> Result<bool, Fault> {
    main_window(&window)?;
    let jobs = ready(&state).await?;
    let paths = blocking(move || jobs.export_paths(&request.id, || Ok(()))).await?;
    let ExportAction::Drag = request.action;
    let (tx, rx) = tokio::sync::oneshot::channel();
    window
        .run_on_main_thread(move || {
            let _ = tx.send(explorer::drag_copy(paths));
        })
        .map_err(|_| Fault::new(FaultCode::IoError))?;
    rx.await.map_err(|_| Fault::new(FaultCode::IoError))?
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_filter_defaults_to_all() {
        let page = serde_json::from_str::<Page>(r#"{"id":"x","offset":0,"limit":16}"#).unwrap();
        assert_eq!(page.filter, OutcomeFilter::All);
        let page =
            serde_json::from_str::<Page>(r#"{"id":"x","offset":0,"limit":16,"filter":"problems"}"#)
                .unwrap();
        assert_eq!(page.filter, OutcomeFilter::Problems);
        assert!(
            serde_json::from_str::<Page>(r#"{"id":"x","offset":0,"limit":16,"filter":"bad"}"#)
                .is_err()
        );
    }
}
