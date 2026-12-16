#![cfg(windows)]
//! The update handoff stops every helper process before the installer
//! replaces the helper executable. Runs a copy of the real helper, so the
//! check is whether Windows still sees the file in use.

use projectpane_core::{
    domain::{Identity, ReadTreeFolder, TreeIdentity},
    platform::explorer::shell_client::ShellHostClient,
    services::{Broker, FolderTrees, NameSearch, stop_helpers, watch::WatchHub},
};
use std::{path::Path, time::Duration};

/// Whether the executable can be replaced: Windows refuses to open the image
/// of a running process for writing.
fn replaceable(executable: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .share_mode(0)
        .open(executable)
        .is_ok()
}

/// Windows can keep the image of a process that has ended in use for some
/// milliseconds (15 to 25 measured); a helper still running keeps it for good.
async fn soon_replaceable(executable: &Path) -> bool {
    for _ in 0..100 {
        if replaceable(executable) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

#[tokio::test]
async fn stopping_the_helpers_ends_a_windows_menu_host_left_from_an_earlier_menu() {
    let root = tempfile::tempdir().unwrap();
    let helper = root.path().join("projectpane-read-worker.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_projectpane-read-worker"), &helper).unwrap();
    let folder = root.path().join("synthetic");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("example.txt"), b"synthetic data").unwrap();
    let folder = folder.to_string_lossy().into_owned();

    let broker = Broker::new(helper.clone(), Duration::from_secs(8));
    broker
        .start(
            Identity {
                pane: 0,
                generation: 1,
                tab_id: "test".into(),
                request_id: "request".into(),
            },
            folder.clone(),
        )
        .await
        .unwrap();
    let search = NameSearch::new(helper.clone(), Duration::from_secs(8));
    let trees = FolderTrees::new(helper.clone(), Duration::from_secs(8));
    trees
        .read(ReadTreeFolder {
            identity: TreeIdentity {
                tree_id: "tree".into(),
                generation: 1,
            },
            path: folder.clone(),
        })
        .await
        .unwrap();
    assert!(trees.worker_pid("tree").is_some());
    let watch = WatchHub::new(helper.clone());
    watch.poll(vec![folder.clone()]).await.unwrap();
    // A menu opened earlier leaves its host running; warming starts one the same way.
    let shell_host = ShellHostClient::new(helper.clone());
    shell_host.warm(folder.clone()).await.unwrap();
    assert!(shell_host.host_pid().is_some());
    assert!(!replaceable(&helper), "the running helpers hold the file");

    stop_helpers(&broker, &search, &trees, &watch, &shell_host)
        .await
        .unwrap();

    assert!(
        soon_replaceable(&helper).await,
        "no helper may still run the executable once they are stopped"
    );
    assert_eq!(shell_host.host_pid(), None);
    // A late menu request must not start a new host after the handoff.
    assert!(shell_host.warm(folder.clone()).await.is_err());
    assert_eq!(shell_host.host_pid(), None);
    assert!(replaceable(&helper));
}
