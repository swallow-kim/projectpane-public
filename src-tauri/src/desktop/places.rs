//! "This PC": the list of drives, network locations and WSL distributions,
//! and the volume name and space of one drive.
use projectpane_core::{
    domain::{Fault, FaultCode},
    platform::places::{Place, PlaceDetails, list_places as list, place_details as details},
};
use std::{collections::HashSet, sync::Mutex, time::Duration};
use tauri::WebviewWindow;

/// How long a drive may take to give its name and space. A drive that takes
/// longer is listed without them.
const DETAILS_LIMIT: Duration = Duration::from_secs(3);
/// How long the whole list may take.
const LIST_LIMIT: Duration = Duration::from_secs(5);

// Drives being asked now. A dead network drive can hold its thread for a long
// time; while it does, the same drive is not asked again, so threads cannot pile up.
static ASKING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn main_only(window: &WebviewWindow) -> Result<(), Fault> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err(Fault::new(FaultCode::InvalidRequest))
    }
}

#[tauri::command]
pub async fn list_places(window: WebviewWindow) -> Result<Vec<Place>, Fault> {
    main_only(&window)?;
    // The drives come from Windows at once. The network locations are read from
    // the user's profile, which can itself sit on a server that does not answer.
    tauri::async_runtime::spawn_blocking(|| {
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(list());
        });
        receive.recv_timeout(LIST_LIMIT)
    })
    .await
    .ok()
    .and_then(Result::ok)
    .ok_or_else(|| Fault::new(FaultCode::IoError))
}

/// `None` when the path is not a drive root, the drive does not answer in
/// time, or it is still busy with an earlier question.
#[tauri::command]
pub async fn place_details(
    window: WebviewWindow,
    path: String,
) -> Result<Option<PlaceDetails>, Fault> {
    main_only(&window)?;
    Ok(details_within(path, DETAILS_LIMIT, details).await)
}

async fn details_within(
    path: String,
    limit: Duration,
    read: impl FnOnce(&str) -> Option<PlaceDetails> + Send + 'static,
) -> Option<PlaceDetails> {
    if path.len() != 3 {
        return None;
    }
    let key = path.to_ascii_uppercase();
    if !ASKING
        .lock()
        .ok()?
        .get_or_insert_with(HashSet::new)
        .insert(key.clone())
    {
        return None;
    }
    let job = tokio::task::spawn_blocking(move || {
        let found = read(&path);
        if let Ok(mut asking) = ASKING.lock()
            && let Some(asking) = asking.as_mut()
        {
            asking.remove(&key);
        }
        found
    });
    tokio::time::timeout(limit, job).await.ok()?.ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_slow_drive_is_given_up_and_not_asked_again_until_it_answers() {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let slow = move |_: &str| {
            let _ = wait.recv();
            Some(PlaceDetails::default())
        };
        let limit = Duration::from_millis(50);
        assert_eq!(details_within("q:\\".into(), limit, slow).await, None);
        // Still busy: the second question does not start another read.
        let never = |_: &str| -> Option<PlaceDetails> { panic!("asked a busy drive again") };
        assert_eq!(details_within("Q:\\".into(), limit, never).await, None);
        release.send(()).unwrap();
        let answer = PlaceDetails {
            label: Some("Data".into()),
            free_bytes: Some(1),
            total_bytes: Some(2),
        };
        let expected = answer.clone();
        let mut found = None;
        for _ in 0..100 {
            let answer = answer.clone();
            found =
                details_within("Q:\\".into(), Duration::from_secs(5), move |_| Some(answer)).await;
            if found.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(found, Some(expected));
        assert_eq!(
            details_within("\\\\server\\share".into(), limit, |_| None).await,
            None
        );
    }
}
