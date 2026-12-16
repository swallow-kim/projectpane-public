//! Folder trees through the service and real read worker processes.
use projectpane_core::{
    domain::{Fault, FaultCode, MAX_TREE_FOLDERS, MAX_TREES, ReadTreeFolder, TreeIdentity},
    services::FolderTrees,
};
use std::{fs, path::Path, time::Duration};

const HELPER: &str = env!("CARGO_BIN_EXE_projectpane-read-worker");

fn service() -> FolderTrees {
    FolderTrees::new(HELPER.into(), Duration::from_secs(8))
}

fn identity(tree: &str, generation: u64) -> TreeIdentity {
    TreeIdentity {
        tree_id: tree.into(),
        generation,
    }
}

async fn read(
    trees: &FolderTrees,
    tree: &str,
    generation: u64,
    path: &Path,
) -> Result<(Vec<String>, bool), Fault> {
    let identity = identity(tree, generation);
    let reply = trees
        .read(ReadTreeFolder {
            identity: identity.clone(),
            path: path.to_string_lossy().into_owned(),
        })
        .await?;
    assert_eq!(reply.identity, identity);
    Ok((reply.folders, reply.capped))
}

fn code<T: std::fmt::Debug>(result: Result<T, Fault>) -> FaultCode {
    result.unwrap_err().code
}

#[tokio::test]
async fn a_tree_reads_folder_names_in_list_order_with_one_worker() {
    let root = tempfile::tempdir().unwrap();
    for name in ["part10", "Part2", "가", "src/inner"] {
        fs::create_dir_all(root.path().join(name)).unwrap();
    }
    fs::write(root.path().join("a.txt"), b"x").unwrap();
    let trees = service();
    assert_eq!(trees.worker_pid("a"), None, "nothing runs before a read");
    assert_eq!(
        read(&trees, "a", 1, root.path()).await.unwrap(),
        (
            vec!["Part2".into(), "part10".into(), "src".into(), "가".into()],
            false
        )
    );
    let pid = trees.worker_pid("a").unwrap();
    assert_eq!(
        read(&trees, "a", 2, &root.path().join("src"))
            .await
            .unwrap(),
        (vec!["inner".into()], false)
    );
    // A folder without folders, and one that is gone, keep the worker too.
    assert_eq!(
        read(&trees, "a", 3, &root.path().join("가")).await.unwrap(),
        (Vec::new(), false)
    );
    assert_eq!(
        code(read(&trees, "a", 4, &root.path().join("gone")).await),
        FaultCode::NotFound
    );
    assert_eq!(trees.worker_pid("a"), Some(pid));
    assert_eq!(
        code(read(&trees, "a", 4, root.path()).await),
        FaultCode::StaleRequest
    );
    trees.shutdown().await.unwrap();
}

#[tokio::test]
async fn trees_are_independent_of_each_other() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("one")).unwrap();
    let trees = service();
    let (window, pane) = tokio::join!(
        read(&trees, "tree-window", 1, root.path()),
        read(&trees, "tree-pane-1", 1, root.path())
    );
    assert_eq!(window.unwrap(), pane.unwrap());
    assert_ne!(
        trees.worker_pid("tree-window").unwrap(),
        trees.worker_pid("tree-pane-1").unwrap()
    );
    trees.close(identity("tree-window", 2)).await.unwrap();
    assert_eq!(trees.worker_pid("tree-window"), None);
    assert!(trees.worker_pid("tree-pane-1").is_some());
    trees.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_newer_read_replaces_a_running_one_and_a_close_refuses_late_reads() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("one")).unwrap();
    let trees = service();
    let (old, new) = tokio::join!(
        read(&trees, "a", 1, root.path()),
        read(&trees, "a", 2, root.path())
    );
    assert_eq!(code(old), FaultCode::StaleRequest);
    assert_eq!(new.unwrap().0, ["one"]);

    let (cancelled, ()) = tokio::join!(read(&trees, "a", 3, root.path()), async {
        trees.cancel(identity("a", 3)).await.unwrap();
    });
    assert_eq!(code(cancelled), FaultCode::Cancelled);
    assert_eq!(trees.worker_pid("a"), None);

    trees.close(identity("a", 5)).await.unwrap();
    assert_eq!(
        code(read(&trees, "a", 4, root.path()).await),
        FaultCode::StaleRequest
    );
    assert_eq!(trees.worker_pid("a"), None);
    assert!(read(&trees, "a", 6, root.path()).await.is_ok());
    trees.shutdown().await.unwrap();
    assert_eq!(trees.worker_pid("a"), None);
    assert_eq!(
        code(read(&trees, "a", 7, root.path()).await),
        FaultCode::Cancelled
    );
}

#[tokio::test]
async fn a_close_that_overtakes_the_first_read_still_refuses_it() {
    let root = tempfile::tempdir().unwrap();
    let trees = service();
    trees.close(identity("a", 2)).await.unwrap();
    assert_eq!(
        code(read(&trees, "a", 1, root.path()).await),
        FaultCode::StaleRequest
    );
    assert_eq!(trees.worker_pid("a"), None);
}

#[tokio::test]
async fn a_folder_that_does_not_answer_in_time_costs_only_its_worker() {
    let root = tempfile::tempdir().unwrap();
    let trees = FolderTrees::new(HELPER.into(), Duration::from_nanos(1));
    // A quick answer can still arrive before the timer is looked at, so ask until one is late.
    let mut late = None;
    for generation in 1..=200 {
        if let Err(fault) = read(&trees, "a", generation, root.path()).await {
            late = Some(fault.code);
            break;
        }
    }
    assert_eq!(late, Some(FaultCode::Timeout));
    assert_eq!(trees.worker_pid("a"), None);
}

#[tokio::test]
async fn an_idle_worker_ends_by_itself_and_the_next_read_starts_another() {
    let root = tempfile::tempdir().unwrap();
    let trees = FolderTrees::with_idle(
        HELPER.into(),
        Duration::from_secs(8),
        Duration::from_millis(100),
    );
    read(&trees, "a", 1, root.path()).await.unwrap();
    assert!(trees.worker_pid("a").is_some());
    for _ in 0..100 {
        if trees.worker_pid("a").is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(trees.worker_pid("a"), None);
    assert!(read(&trees, "a", 2, root.path()).await.is_ok());
    trees.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_read_stops_at_the_folder_limit() {
    let root = tempfile::tempdir().unwrap();
    for index in 0..=MAX_TREE_FOLDERS {
        fs::create_dir(root.path().join(format!("d{index:05}"))).unwrap();
    }
    let trees = service();
    let (folders, capped) = read(&trees, "a", 1, root.path()).await.unwrap();
    assert_eq!((folders.len(), capped), (MAX_TREE_FOLDERS, true));
    assert_eq!(
        trees.worker_pid("a"),
        None,
        "its worker still had the folder open"
    );
    trees.shutdown().await.unwrap();
}

#[tokio::test]
async fn closed_trees_make_room_and_open_ones_are_bounded() {
    let root = tempfile::tempdir().unwrap();
    let trees = service();
    for index in 0..MAX_TREES {
        read(&trees, &format!("t{index}"), 1, root.path())
            .await
            .unwrap();
    }
    assert_eq!(
        code(read(&trees, "one-more", 1, root.path()).await),
        FaultCode::ResourceLimit
    );
    trees.close(identity("t0", 2)).await.unwrap();
    assert!(read(&trees, "one-more", 1, root.path()).await.is_ok());
    trees.shutdown().await.unwrap();
}
