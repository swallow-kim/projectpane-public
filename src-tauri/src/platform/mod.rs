pub(crate) mod activation;
#[cfg(windows)]
pub mod archive_tools;
pub mod change_watch;
#[cfg(windows)]
pub mod credentials;
#[cfg(windows)]
pub mod editors;
#[cfg(windows)]
pub mod explorer;
#[cfg(windows)]
pub mod file_operations;
pub mod language;
#[cfg(windows)]
pub mod places;
#[cfg(windows)]
pub(crate) mod programs;
pub mod project_roots;
#[cfg(windows)]
pub mod recovery_observation;
pub(crate) mod session;
#[cfg(windows)]
pub mod ssh;
#[cfg(windows)]
pub(crate) mod version_info;
pub mod worker;
#[cfg(windows)]
pub(crate) mod worker_job;
