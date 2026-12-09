use projectpane_core::domain::{FaultCode, FullReason, Identity, ListingView};
use projectpane_core::services::Broker;
use std::time::Duration;

fn broker() -> Broker {
    Broker::new(
        env!("CARGO_BIN_EXE_projectpane-read-worker").into(),
        Duration::from_secs(8),
    )
}

fn identity(generation: u64) -> Identity {
    Identity {
        pane: 0,
        tab_id: "sync".into(),
        request_id: format!("sync-{generation}"),
        generation,
    }
}

#[tokio::test]
async fn sync_relays_the_worker_outcome_for_the_current_listing() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("a.txt"), b"a").unwrap();
    let broker = broker();
    let id = identity(1);
    let path = directory.path().to_string_lossy().into_owned();
    let started = broker
        .start_view(id.clone(), path, ListingView::default(), false)
        .await
        .unwrap();
    let reply = broker.sync(id.clone()).await.unwrap();
    assert_eq!(reply.identity, id);
    assert_eq!(reply.revision, started.batch.revision);
    assert_eq!(reply.full_reason, Some(FullReason::NotTracked));
    broker.cancel(&id).await.unwrap();
}

#[tokio::test]
async fn sync_for_a_stale_identity_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let broker = broker();
    let path = directory.path().to_string_lossy().into_owned();
    let old = identity(1);
    broker
        .start_view(old.clone(), path.clone(), ListingView::default(), false)
        .await
        .unwrap();
    broker
        .start_view(identity(2), path, ListingView::default(), false)
        .await
        .unwrap();
    let error = broker.sync(old).await.unwrap_err();
    assert_eq!(error.code, FaultCode::StaleRequest);
    broker.cancel(&identity(2)).await.unwrap();
}

#[tokio::test]
async fn start_passes_track_changes_to_the_worker() {
    let directory = tempfile::tempdir().unwrap();
    let broker = broker();
    let id = identity(1);
    let path = directory.path().to_string_lossy().into_owned();
    broker
        .start_view(id.clone(), path, ListingView::default(), true)
        .await
        .unwrap();
    let reply = broker.sync(id.clone()).await.unwrap();
    assert_eq!(reply.full_reason, None);
    assert_eq!(reply.applied, 0);
    broker.cancel(&id).await.unwrap();
}
