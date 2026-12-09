//! Opening and entering links must not change what file operations and
//! Windows-side actions do with them: a selected junction, and a file reached
//! through one, keep the results they had before links could be opened.
#![cfg(windows)]

use projectpane_core::{
    domain::{
        FaultCode, Identity, LaunchVerb,
        operations::{OperationAction, OperationSelection, PrepareOperation},
    },
    platform::file_operations::NativeFileOperationLane,
    services::{Broker, copy_jobs::CopyJobs},
};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use tempfile::tempdir;

fn identity(pane: usize, generation: u64) -> Identity {
    Identity {
        pane,
        tab_id: format!("tab-{pane}"),
        request_id: format!("request-{pane}-{generation}"),
        generation,
    }
}

fn broker() -> Broker {
    Broker::new(
        env!("CARGO_BIN_EXE_projectpane-read-worker").into(),
        Duration::from_secs(8),
    )
}

/// A junction `link` to `target`; making one needs no administrator rights.
fn junction(link: &Path, target: &Path) {
    let created = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(created.success());
}

/// Removes the junction itself. Its target and the target's files stay.
fn remove_junction(link: &Path) {
    fs::remove_dir(link).unwrap();
}

/// Lists `folder` for `id` and returns the entry id of `name`.
async fn entry_id(broker: &Broker, id: &Identity, folder: &Path, name: &str) -> String {
    let reply = broker
        .start(id.clone(), folder.to_string_lossy().into())
        .await
        .unwrap();
    assert!(reply.batch.complete);
    reply
        .batch
        .entries
        .into_iter()
        .find(|entry| entry.name == name)
        .unwrap()
        .id
}

/// What `prepare_operation` does with a recycle request: resolve each entry,
/// then prepare the plan.
async fn prepare_recycle(
    broker: &Broker,
    lane: &NativeFileOperationLane,
    selection: OperationSelection,
) -> Result<(), FaultCode> {
    let mut targets = Vec::new();
    for id in &selection.entry_ids {
        targets.push(
            broker
                .resolve_activation(&selection.identity, id.clone())
                .await
                .map_err(|fault| fault.code)?,
        );
    }
    let request = PrepareOperation {
        project_id: None,
        action: OperationAction::Recycle { selection },
    };
    lane.prepare(request, targets)
        .await
        .map(|_| ())
        .map_err(|fault| fault.code)
}

/// What `append_copy_capture` does with a selection: resolve it, then add the
/// paths to a capture.
async fn append_capture(
    broker: &Broker,
    jobs: &CopyJobs,
    selection: OperationSelection,
) -> Result<u64, FaultCode> {
    let capture = jobs.begin_capture().unwrap();
    let result = async {
        let paths = broker
            .resolve_selection(&selection.identity, selection.entry_ids)
            .await
            .map_err(|fault| fault.code)?
            .into_iter()
            .map(|target| target.path)
            .collect();
        jobs.append_bounded(&capture.id, paths)
            .map(|capture| capture.count)
            .map_err(|fault| fault.code)
    }
    .await;
    let _ = jobs.discard_capture(&capture.id);
    result
}

#[tokio::test]
async fn a_selected_junction_keeps_its_operation_faults() {
    let root = tempdir().unwrap();
    let data = tempdir().unwrap();
    let target = root.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep.txt"), b"unchanged").unwrap();
    let link = root.path().join("link");
    junction(&link, &target);
    let broker = broker();
    let id = identity(0, 1);
    let entry = entry_id(&broker, &id, root.path(), "link").await;
    let selection = OperationSelection {
        identity: id.clone(),
        entry_ids: vec![entry.clone()],
    };
    // Each code below was recorded before links could be opened.
    // Export to Explorer: Windows menu, drag out, clipboard, paths, properties, reveal.
    assert_eq!(
        broker
            .resolve_selection(&id, vec![entry.clone()])
            .await
            .unwrap_err()
            .code,
        FaultCode::InvalidPath
    );
    // Archive, static verbs, and the operation prepare and transfer capture.
    assert_eq!(
        broker
            .resolve_activation(&id, entry.clone())
            .await
            .unwrap_err()
            .code,
        FaultCode::InvalidPath
    );
    // "Open with" and "Run as administrator" never reach Windows for a link.
    for verb in [LaunchVerb::OpenWith, LaunchVerb::RunAs] {
        assert_eq!(
            broker
                .activate(id.clone(), entry.clone(), verb, None)
                .await
                .unwrap_err()
                .code,
            FaultCode::InvalidPath,
            "{verb:?}"
        );
    }
    let lane = NativeFileOperationLane::start().unwrap();
    assert_eq!(
        prepare_recycle(&broker, &lane, selection.clone()).await,
        Err(FaultCode::InvalidPath)
    );
    let jobs = CopyJobs::open(data.path(), None).unwrap();
    assert_eq!(
        append_capture(&broker, &jobs, selection).await,
        Err(FaultCode::InvalidPath)
    );
    lane.shutdown().await.unwrap();
    broker.cancel(&id).await.unwrap();
    remove_junction(&link);
    assert_eq!(fs::read(target.join("keep.txt")).unwrap(), b"unchanged");
}

#[tokio::test]
async fn operations_inside_a_junction_keep_their_policy() {
    let root = tempdir().unwrap();
    let data = tempdir().unwrap();
    let target = root.path().join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("file.txt"), b"unchanged").unwrap();
    let link = root.path().join("link");
    junction(&link, &target);
    let broker = broker();
    // The listing a pane shows after entering the junction.
    let id = identity(0, 1);
    let entry = entry_id(&broker, &id, &link, "file.txt").await;
    let selection = OperationSelection {
        identity: id.clone(),
        entry_ids: vec![entry.clone()],
    };
    assert_eq!(
        broker.resolve_activation(&id, entry).await.unwrap().path,
        link.join("file.txt").to_string_lossy()
    );
    // Recorded before links could be opened: the junction in the parent path
    // stops the operation before anything is captured.
    let lane = NativeFileOperationLane::start().unwrap();
    assert_eq!(
        prepare_recycle(&broker, &lane, selection.clone()).await,
        Err(FaultCode::UnsafeReparsePoint)
    );
    let jobs = CopyJobs::open(data.path(), None).unwrap();
    assert_eq!(
        append_capture(&broker, &jobs, selection).await,
        Err(FaultCode::UnsafeReparsePoint)
    );
    lane.shutdown().await.unwrap();
    broker.cancel(&id).await.unwrap();
    remove_junction(&link);
    assert_eq!(fs::read(target.join("file.txt")).unwrap(), b"unchanged");
}
