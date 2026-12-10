mod broker;
mod id;
mod name_search;
pub use broker::Broker;
pub use name_search::NameSearch;
pub mod operations;
pub mod projects;
#[cfg(windows)]
pub mod watch;

#[cfg(windows)]
pub mod copy_jobs;

/// Stops every helper process the app runs from the helper executable: the
/// listing workers, the name search worker, the watch worker and the Windows
/// menu host. Each refuses new work afterwards. The update handoff calls this
/// before it checks that no process holds the executable.
#[cfg(windows)]
pub async fn stop_helpers(
    broker: &Broker,
    search: &NameSearch,
    watch: &watch::WatchHub,
    shell_host: &crate::platform::explorer::shell_client::ShellHostClient,
) -> Result<(), crate::domain::Fault> {
    broker.shutdown().await?;
    search.shutdown().await?;
    watch.shutdown().await?;
    shell_host.shutdown().await
}
