mod broker;
mod folder_trees;
mod id;
mod name_search;
pub use broker::Broker;
pub use folder_trees::{FolderTrees, TREE_WORKER_IDLE};
pub use name_search::NameSearch;
#[cfg(windows)]
mod listings;
pub mod operations;
pub mod projects;
#[cfg(windows)]
pub use listings::Listings;
#[cfg(windows)]
pub mod remote;
#[cfg(windows)]
mod searches;
#[cfg(windows)]
pub use searches::Searches;
#[cfg(windows)]
mod trees;
#[cfg(windows)]
pub use trees::Trees;
#[cfg(windows)]
pub mod watch;

#[cfg(windows)]
pub mod copy_jobs;

/// Stops every helper process the app runs from the helper executable: the
/// listing workers, the name search worker, the folder tree workers, the watch worker, the Windows
/// menu host and those that ask for a server's password. Each refuses new work afterwards. The
/// update handoff calls this before it checks that no process holds the executable.
#[cfg(windows)]
pub async fn stop_helpers(
    broker: &Broker,
    search: &NameSearch,
    trees: &FolderTrees,
    watch: &watch::WatchHub,
    shell_host: &crate::platform::explorer::shell_client::ShellHostClient,
    remote: Option<&remote::RemoteHub>,
) -> Result<(), crate::domain::Fault> {
    broker.shutdown().await?;
    search.shutdown().await?;
    trees.shutdown().await?;
    watch.shutdown().await?;
    shell_host.shutdown().await?;
    if let Some(remote) = remote {
        remote.shutdown().await;
    }
    Ok(())
}
