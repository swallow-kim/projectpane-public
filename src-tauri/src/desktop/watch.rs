use projectpane_core::domain::Fault;
#[cfg(not(windows))]
use projectpane_core::domain::FaultCode;
#[cfg(windows)]
use projectpane_core::services::watch::{WatchHub, WatchUpdate};
#[cfg(not(windows))]
type WatchUpdate = ();

/// For the current target, returns what the service's poller saw since the
/// last call. New paths are subscribed at once, after the poller's turn, and
/// their newly watched paths are marked; such a call is never refused as busy.
#[tauri::command]
pub async fn poll_watch(
    #[cfg(windows)] hub: tauri::State<'_, WatchHub>,
    #[cfg(windows)] owner: tauri::State<'_, super::push::WatchOwner>,
    paths: Vec<String>,
) -> Result<WatchUpdate, Fault> {
    #[cfg(windows)]
    {
        owner.request(paths, &*hub).await
    }
    #[cfg(not(windows))]
    {
        let _ = paths;
        Err(Fault::new(FaultCode::WorkerUnavailable))
    }
}
