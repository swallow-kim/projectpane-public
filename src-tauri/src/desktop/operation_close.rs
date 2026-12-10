use super::{
    operation_runtime::{DesktopOperations, main_window},
    projects,
};
use projectpane_core::{
    domain::{Fault, FaultCode},
    services::operations::OperationCloseState,
};
use serde::{Deserialize, Serialize};
use std::{sync::atomic::Ordering, time::Duration};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseChoice {
    Wait,
    Cancel,
    Continue,
    ExitWithoutResults,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CloseNotice {
    close_state: OperationCloseState,
}

pub fn exit_allowed(app: &AppHandle) -> bool {
    app.try_state::<DesktopOperations>().is_some_and(|state| {
        state.exit_allowed.load(Ordering::Acquire)
            && !state
                .copies
                .get()
                .is_some_and(|r| r.as_ref().is_ok_and(|copies| copies.active()))
    })
}

fn finish(app: &AppHandle) {
    if app
        .state::<DesktopOperations>()
        .copies
        .get()
        .is_some_and(|r| r.as_ref().is_ok_and(|c| c.active()))
    {
        return;
    }
    let state = app.state::<DesktopOperations>();
    state.exit_allowed.store(true, Ordering::Release);
    let _ = app.emit_to(
        "main",
        "projectpane-operation-close",
        CloseNotice {
            close_state: OperationCloseState::Stopped,
        },
    );
    projects::request_close(app);
}

/// How long closing waits for a Windows menu request before ending the host.
const SHELL_HOST_END_AFTER: Duration = Duration::from_secs(5);

/// What the close wait for a Windows menu request does on one pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuWaitStep {
    /// Keep waiting.
    Wait,
    /// End the Windows menu host, once, so the request returns and closing goes on.
    EndHost,
    /// An update was waiting to install: give it up as busy and keep the app
    /// open. The host is not ended, since the close no longer goes on.
    GiveUpUpdate,
}

/// The update give-up is checked before ending the host: both are due at
/// `SHELL_HOST_END_AFTER`, and ending the host for a close that the give-up
/// then cancels would take the user's menu away for nothing.
fn menu_wait_step(waited: Duration, host_ended: bool, update_pending: bool) -> MenuWaitStep {
    if waited < SHELL_HOST_END_AFTER {
        MenuWaitStep::Wait
    } else if update_pending {
        MenuWaitStep::GiveUpUpdate
    } else if !host_ended {
        MenuWaitStep::EndHost
    } else {
        MenuWaitStep::Wait
    }
}

pub fn request_close(app: &AppHandle) {
    if exit_allowed(app) {
        projects::request_close(app);
        return;
    }
    let state = app.state::<DesktopOperations>();
    if state.closing.swap(true, Ordering::AcqRel) {
        return;
    }
    state.shell_menu.cancel();
    // Closes a Windows menu showing in the host; the host process itself ends
    // with the app.
    state.shell_host.cancel();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<DesktopOperations>();
        if state.shell_menu.active() {
            let started = std::time::Instant::now();
            let _ = app.emit_to(
                "main",
                "projectpane-operation-close",
                CloseNotice {
                    close_state: OperationCloseState::Waiting,
                },
            );
            let mut host_ended = false;
            while state.shell_menu.active() && state.closing.load(Ordering::Acquire) {
                // Again for a menu whose request reached the host after the
                // first cancel; the host ignores a cancel with nothing showing.
                state.shell_host.cancel();
                match menu_wait_step(started.elapsed(), host_ended, super::updates::pending(&app)) {
                    MenuWaitStep::Wait => {}
                    MenuWaitStep::EndHost => {
                        // A host that does not answer would hold the menu lease
                        // and this close forever; the request returns once it ends.
                        host_ended = true;
                        state.shell_host.end_host().await;
                    }
                    MenuWaitStep::GiveUpUpdate => {
                        super::updates::fail_pending(&app, "shell_menu_busy");
                        state.closing.store(false, Ordering::Release);
                        let _ = app.emit_to(
                            "main",
                            "projectpane-operation-close",
                            CloseNotice {
                                close_state: OperationCloseState::Blocked,
                            },
                        );
                        return;
                    }
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            if !state.closing.load(Ordering::Acquire) {
                return;
            }
        }
        let _ = state.service().await;
        // Do not stop the legacy lane (which cannot reopen after Stopped) until
        // copy jobs have settled. The close dialog can cancel or continue meanwhile.
        if let Some(Ok(copies)) = state.copies.get() {
            let _ = copies.close(false);
            if copies.active() {
                let _ = app.emit_to(
                    "main",
                    "projectpane-operation-close",
                    CloseNotice {
                        close_state: OperationCloseState::Deciding,
                    },
                );
                while copies.active() && state.closing.load(Ordering::Acquire) {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                if !state.closing.load(Ordering::Acquire) {
                    return;
                }
            }
        }
        let service = match state.service().await {
            Ok(service) => service,
            Err(_) => {
                if super::updates::pending(&app) {
                    super::updates::fail_pending(&app, "operations_unconfirmed");
                    state.closing.store(false, Ordering::Release);
                    return;
                }
                finish(&app);
                return;
            }
        };
        if service.ask_close().await.is_err() {
            let _ = app.emit_to(
                "main",
                "projectpane-operation-close",
                CloseNotice {
                    close_state: OperationCloseState::Blocked,
                },
            );
            return;
        }
        let mut previous = None;
        while state.closing.load(Ordering::Acquire) {
            let close = service
                .state()
                .await
                .map_or(OperationCloseState::Blocked, |status| status.close_state);
            if close == OperationCloseState::Stopped {
                finish(&app);
                return;
            }
            if previous != Some(close) {
                let _ = app.emit_to(
                    "main",
                    "projectpane-operation-close",
                    CloseNotice { close_state: close },
                );
                previous = Some(close);
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    });
}

#[tauri::command]
pub async fn operation_close_choice(
    window: WebviewWindow,
    state: tauri::State<'_, DesktopOperations>,
    choice: CloseChoice,
) -> Result<(), Fault> {
    main_window(&window)?;
    if !state.closing.load(Ordering::Acquire) {
        return Err(Fault::new(FaultCode::InvalidState));
    }
    let service = match state.service().await {
        Ok(service) => service,
        Err(error) => {
            if let Some(Ok(copies)) = state.copies.get() {
                if copy_close_fallback(copies, choice)? {
                    super::updates::cancel(window.app_handle());
                    state.closing.store(false, Ordering::Release);
                }
                return Ok(());
            }
            return Err(error);
        }
    };
    match choice {
        CloseChoice::Wait => {
            if let Some(Ok(copies)) = state.copies.get() {
                copies.close(false)?;
            }
            if state
                .copies
                .get()
                .is_some_and(|r| r.as_ref().is_ok_and(|c| c.active()))
            {
                return Ok(());
            }
            service.request_close(false).await?;
        }
        CloseChoice::Cancel => {
            if let Some(Ok(copies)) = state.copies.get() {
                copies.close(true)?;
            }
            if state
                .copies
                .get()
                .is_some_and(|r| r.as_ref().is_ok_and(|c| c.active()))
            {
                return Ok(());
            }
            service.request_close(true).await?;
        }
        CloseChoice::Continue => {
            if let Some(Ok(copies)) = state.copies.get() {
                copies.keep_open()?;
            }
            super::updates::cancel(window.app_handle());
            if !matches!(
                service.state().await?.close_state,
                OperationCloseState::Blocked | OperationCloseState::ResultsUnsaved
            ) {
                service.keep_open().await?;
            }
            state.closing.store(false, Ordering::Release);
        }
        CloseChoice::ExitWithoutResults => {
            if state
                .copies
                .get()
                .is_some_and(|r| r.as_ref().is_ok_and(|c| c.active()))
            {
                return Err(Fault::new(FaultCode::Busy));
            }
            if super::updates::pending(window.app_handle()) {
                return Err(Fault::new(FaultCode::InvalidState));
            }
            service.acknowledge_unsaved_results().await?;
        }
    }
    Ok(())
}

// Copy jobs remain controllable even if the independent legacy journal is corrupt.
fn copy_close_fallback(
    copies: &projectpane_core::services::copy_jobs::CopyJobs,
    choice: CloseChoice,
) -> Result<bool, Fault> {
    match choice {
        CloseChoice::Wait => {
            copies.close(false)?;
            Ok(false)
        }
        CloseChoice::Cancel => {
            copies.close(true)?;
            Ok(false)
        }
        CloseChoice::Continue => {
            copies.keep_open()?;
            Ok(true)
        }
        CloseChoice::ExitWithoutResults if copies.active() => Err(Fault::new(FaultCode::Busy)),
        CloseChoice::ExitWithoutResults => Ok(false),
    }
}
#[cfg(test)]
mod copy_close_tests {
    use super::*;
    #[test]
    fn legacy_failure_fallback_can_cancel_wait_and_continue_copies() {
        let root = tempfile::tempdir().unwrap();
        let copies =
            projectpane_core::services::copy_jobs::CopyJobs::open(root.path(), None).unwrap();
        assert!(!copy_close_fallback(&copies, CloseChoice::Cancel).unwrap());
        assert!(copies.begin_capture().is_err());
        assert!(copy_close_fallback(&copies, CloseChoice::Continue).unwrap());
        assert!(copies.begin_capture().is_ok());
        assert!(!copy_close_fallback(&copies, CloseChoice::Wait).unwrap());
        assert!(copies.begin_capture().is_err());
    }
}

#[cfg(test)]
mod shell_host_end_tests {
    use super::*;

    #[test]
    fn the_host_is_ended_once_after_5s_of_waiting() {
        let step = |waited, ended| menu_wait_step(waited, ended, false);
        assert_eq!(
            step(Duration::from_millis(4_999), false),
            MenuWaitStep::Wait
        );
        assert_eq!(step(Duration::from_secs(5), false), MenuWaitStep::EndHost);
        assert_eq!(step(Duration::from_secs(9), false), MenuWaitStep::EndHost);
        assert_eq!(step(Duration::from_secs(9), true), MenuWaitStep::Wait);
    }

    #[test]
    fn a_pending_update_is_given_up_before_the_host_is_ended() {
        // Both are due at 5 s. The give-up keeps the app open, so the host
        // (and the menu the user is looking at) must not be ended first.
        assert_eq!(
            menu_wait_step(Duration::from_millis(4_999), false, true),
            MenuWaitStep::Wait
        );
        assert_eq!(
            menu_wait_step(Duration::from_secs(5), false, true),
            MenuWaitStep::GiveUpUpdate
        );
        assert_eq!(
            menu_wait_step(Duration::from_secs(5), true, true),
            MenuWaitStep::GiveUpUpdate
        );
    }
}
