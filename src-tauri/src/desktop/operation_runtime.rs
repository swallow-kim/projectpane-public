use projectpane_core::{
    domain::{Fault, FaultCode},
    persistence::EventKind,
    services::operations::OperationService,
};
use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};
use tauri::{AppHandle, Manager, WebviewWindow};
use tokio::sync::{Notify, Semaphore, watch};

pub struct DesktopOperations {
    pub copies: Arc<
        std::sync::OnceLock<Result<Arc<projectpane_core::services::copy_jobs::CopyJobs>, Fault>>,
    >,
    ready: watch::Receiver<Option<Result<Arc<OperationService>, Fault>>>,
    pub admission: Arc<Semaphore>,
    pub closing: AtomicBool,
    pub exit_allowed: AtomicBool,
    /// The driver of `service` is asked to end, which it cannot take back. Until
    /// then no answer of the person may end it.
    pub ends_service: AtomicBool,
    /// Everything but files from servers has ended, and the app is still there.
    /// Somebody can save one of these until the very end, so it is asked about
    /// them again.
    pub asks_again: AtomicBool,
    pub shell_menu: Arc<projectpane_core::platform::explorer::context_menu::MenuSession>,
    /// Shows the Windows menu in the helper started as `--shell-menu`.
    pub shell_host: Arc<projectpane_core::platform::explorer::shell_client::ShellHostClient>,
    /// Signalled when a copy or delete job starts or is asked to cancel, for
    /// the job-list emitter. A running job is compared on an interval.
    pub copy_jobs_changed: Arc<Notify>,
}

impl DesktopOperations {
    /// `worker` is the read helper, also started as the Windows menu host.
    pub fn initialize(app: &AppHandle, window: &WebviewWindow, worker: PathBuf) -> Self {
        let (sender, ready) = watch::channel(None);
        let root = app.path().app_local_data_dir();
        let override_path = std::env::var_os("PROJECTPANE_DATA_DIR");
        let copies = Arc::new(std::sync::OnceLock::new());
        let initializing_copies = copies.clone();
        let handle = app.clone();
        let owner = window.hwnd().map(|handle| handle.0 as usize);
        tauri::async_runtime::spawn(async move {
            let result = tauri::async_runtime::spawn_blocking(move || {
                let owner = owner.map_err(|_| Fault::new(FaultCode::InvalidState))?;
                let root = root.map_err(|_| Fault::new(FaultCode::InvalidPath))?;
                let _ =
                    initializing_copies.set(projectpane_core::services::copy_jobs::CopyJobs::open(
                        &root,
                        override_path.as_deref(),
                    ));
                OperationService::open(&root, override_path.as_deref())
                    .map(|service| (service, owner))
            })
            .await
            .map_err(|_| Fault::new(FaultCode::WorkerUnavailable))
            .and_then(|result| result);
            match result {
                Ok((service, owner)) => {
                    if service.unreadable_records() > 0 {
                        super::runtime::record(
                            handle.state::<super::DesktopState>().logger.as_ref(),
                            EventKind::OperationRecordsSkipped,
                            None,
                        );
                    }
                    sender.send_replace(Some(Ok(Arc::clone(&service))));
                    if service.run(owner).await.is_err() {
                        eprintln!("operation_driver_stopped_with_error");
                    }
                }
                Err(error) => {
                    sender.send_replace(Some(Err(error)));
                }
            }
        });
        Self {
            copies,
            ready,
            admission: Arc::new(Semaphore::new(1)),
            closing: AtomicBool::new(false),
            exit_allowed: AtomicBool::new(false),
            ends_service: AtomicBool::new(false),
            asks_again: AtomicBool::new(false),
            shell_menu: Arc::default(),
            shell_host: Arc::new(
                projectpane_core::platform::explorer::shell_client::ShellHostClient::new(worker),
            ),
            copy_jobs_changed: Arc::default(),
        }
    }

    pub async fn service(&self) -> Result<Arc<OperationService>, Fault> {
        let mut ready = self.ready.clone();
        loop {
            if let Some(result) = ready.borrow().clone() {
                return result;
            }
            ready
                .changed()
                .await
                .map_err(|_| Fault::new(FaultCode::WorkerUnavailable))?;
        }
    }
}

pub fn main_window(window: &WebviewWindow) -> Result<(), Fault> {
    if window.label() != "main" {
        return Err(Fault::new(FaultCode::AccessDenied));
    }
    Ok(())
}
