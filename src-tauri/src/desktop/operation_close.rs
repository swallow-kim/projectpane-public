use super::{
    operation_runtime::{DesktopOperations, main_window},
    projects,
    remote::DesktopRemote,
};
use projectpane_core::{
    domain::{Fault, FaultCode},
    services::{
        copy_jobs::CopyJobs,
        operations::OperationCloseState,
        remote::{edits::RemoteEdits, jobs::RemoteJobs},
    },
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
    /// Uploads what was saved in files from servers. Closing goes on when
    /// everything is there.
    UploadEdits,
    /// It stays on this PC, and is shown at the next start.
    LeaveEdits,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CloseNotice {
    close_state: OperationCloseState,
}

/// What copies, moves or deletes files as jobs. They end before the app does.
trait Closing: Sync {
    fn active(&self) -> bool;
    /// No job starts any more. With `cancel` those that run are cancelled.
    fn close(&self, cancel: bool) -> Result<(), Fault>;
    fn keep_open(&self) -> Result<(), Fault>;
    /// Whether something is not whole or not clear after a job, and nobody has
    /// looked at it yet. Those that write down their results have nothing to
    /// tell here.
    fn has_unclear(&self) -> bool {
        false
    }
    /// Somebody has heard of it and does not want to look at it. Tells whether
    /// there was something.
    fn acknowledge(&self) -> bool {
        false
    }
}

impl Closing for CopyJobs {
    fn active(&self) -> bool {
        CopyJobs::active(self)
    }
    fn close(&self, cancel: bool) -> Result<(), Fault> {
        CopyJobs::close(self, cancel)
    }
    fn keep_open(&self) -> Result<(), Fault> {
        CopyJobs::keep_open(self)
    }
}

impl Closing for RemoteJobs {
    fn active(&self) -> bool {
        self.is_active()
    }
    fn close(&self, cancel: bool) -> Result<(), Fault> {
        RemoteJobs::close(self, cancel);
        Ok(())
    }
    fn keep_open(&self) -> Result<(), Fault> {
        RemoteJobs::keep_open(self);
        Ok(())
    }
    fn has_unclear(&self) -> bool {
        RemoteJobs::has_unclear(self)
    }
    fn acknowledge(&self) -> bool {
        RemoteJobs::acknowledge(self)
    }
}

/// Those of this PC, and those with servers once one was used.
struct Jobs<'a>(Vec<&'a dyn Closing>);

impl Jobs<'_> {
    fn active(&self) -> bool {
        self.0.iter().any(|jobs| jobs.active())
    }
    /// All of them hear it, also when one fails.
    fn close(&self, cancel: bool) -> Result<(), Fault> {
        let closed = self.0.iter().map(|jobs| jobs.close(cancel));
        closed.fold(Ok(()), Result::and)
    }
    fn keep_open(&self) -> Result<(), Fault> {
        let opened = self.0.iter().map(|jobs| jobs.keep_open());
        opened.fold(Ok(()), Result::and)
    }
    fn has_unclear(&self) -> bool {
        self.0.iter().any(|jobs| jobs.has_unclear())
    }
    /// All of them hear it, not only the first one with something unclear.
    fn acknowledge(&self) -> bool {
        let heard = self.0.iter().map(|jobs| jobs.acknowledge());
        heard.fold(false, |any, one| any | one)
    }
}

fn jobs(app: &AppHandle) -> Jobs<'_> {
    let mut all: Vec<&dyn Closing> = Vec::new();
    if let Some(state) = app.try_state::<DesktopOperations>()
        && let Some(Ok(copies)) = state.inner().copies.get()
    {
        all.push(copies.as_ref());
    }
    if let Some(remote) = app.try_state::<DesktopRemote>()
        && let Some(jobs) = remote.inner().current_jobs()
    {
        all.push(jobs);
    }
    Jobs(all)
}

fn edits(app: &AppHandle) -> Option<&RemoteEdits> {
    let remote = app.try_state::<DesktopRemote>()?;
    remote.inner().current_edits()
}

pub fn exit_allowed(app: &AppHandle) -> bool {
    app.try_state::<DesktopOperations>()
        .is_some_and(|state| state.exit_allowed.load(Ordering::Acquire))
        && !jobs(app).active()
}

fn finish(app: &AppHandle) {
    if jobs(app).active() {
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

/// Waits for the end of all jobs, and then until somebody has heard of what is
/// not whole after them. `tell` gets what the window shows meanwhile. `false`
/// when the app stays open after all.
async fn settle<'a>(
    jobs: impl Fn() -> Jobs<'a>,
    is_closing: impl Fn() -> bool,
    tell: impl Fn(OperationCloseState),
) -> bool {
    type Holds<'a> = fn(&Jobs<'a>) -> bool;
    let reasons: [(Holds<'a>, _); 2] = [
        (Jobs::active, OperationCloseState::Deciding),
        (Jobs::has_unclear, OperationCloseState::ServersUnclear),
    ];
    for (holds, state) in reasons {
        if !holds(&jobs()) {
            continue;
        }
        tell(state);
        while holds(&jobs()) && is_closing() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if !is_closing() {
            return false;
        }
    }
    true
}

/// Files from servers that are edited here.
trait Edits: Sync {
    /// In how many something was saved that is not on the server.
    fn unsent(&self) -> impl Future<Output = usize> + Send;
    /// Whether something goes into a file there that would stay broken if the
    /// app ended now.
    fn is_writing(&self) -> bool;
}

impl Edits for RemoteEdits {
    fn unsent(&self) -> impl Future<Output = usize> + Send {
        RemoteEdits::unsent(self)
    }
    fn is_writing(&self) -> bool {
        RemoteEdits::is_writing(self)
    }
}

/// Waits until everything that was saved is on its server, or until somebody
/// leaves the rest on this PC. Even then nothing is cut off that would leave a
/// broken file there. `tell` gets what the window shows meanwhile. `false` when
/// the app stays open after all.
async fn settle_edits(
    edits: &impl Edits,
    is_left: impl Fn() -> bool,
    is_closing: impl Fn() -> bool,
    tell: impl Fn(OperationCloseState),
) -> bool {
    let mut told = None;
    while is_closing() {
        let state = match is_left() {
            true if edits.is_writing() => OperationCloseState::Stopping,
            false if edits.unsent().await > 0 => OperationCloseState::EditsUnsent,
            _ => return is_closing(),
        };
        if told != Some(state) {
            tell(state);
            told = Some(state);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    false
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
    state.edits_left.store(false, Ordering::Release);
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
        // jobs have settled. The close dialog can cancel or continue meanwhile.
        let _ = jobs(&app).close(false);
        let is_closing = || state.closing.load(Ordering::Acquire);
        let tell = |close_state| {
            let notice = CloseNotice { close_state };
            let _ = app.emit_to("main", "projectpane-operation-close", notice);
        };
        if !settle(|| jobs(&app), is_closing, tell).await {
            return;
        }
        if let Some(edits) = edits(&app) {
            let is_left = || state.edits_left.load(Ordering::Acquire);
            if !settle_edits(edits, is_left, is_closing, tell).await {
                return;
            }
        }
        let service = match state.service().await {
            Ok(service) => service,
            Err(_) => {
                if stays_open(&jobs(&app), super::updates::pending(&app)) {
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
    let app = window.app_handle();
    match choice {
        CloseChoice::UploadEdits => {
            if let Some(edits) = edits(app) {
                edits.upload_all();
            }
            return Ok(());
        }
        CloseChoice::LeaveEdits => {
            state.edits_left.store(true, Ordering::Release);
            return Ok(());
        }
        _ => {}
    }
    let service = match state.service().await {
        Ok(service) => service,
        Err(error) => {
            let jobs = jobs(app);
            if jobs.0.is_empty() {
                return Err(error);
            }
            if copy_close_fallback(&jobs, choice)? {
                super::updates::cancel(app);
                state.closing.store(false, Ordering::Release);
            }
            return Ok(());
        }
    };
    match choice {
        CloseChoice::Wait | CloseChoice::Cancel => {
            let cancel = matches!(choice, CloseChoice::Cancel);
            jobs(app).close(cancel)?;
            // The last one can have ended just before.
            if jobs(app).active() || jobs(app).has_unclear() {
                return Ok(());
            }
            service.request_close(cancel).await?;
        }
        CloseChoice::Continue => {
            jobs(app).keep_open()?;
            super::updates::cancel(app);
            if !matches!(
                service.state().await?.close_state,
                OperationCloseState::Blocked | OperationCloseState::ResultsUnsaved
            ) {
                service.keep_open().await?;
            }
            state.closing.store(false, Ordering::Release);
        }
        CloseChoice::ExitWithoutResults => {
            if jobs(app).active() {
                return Err(Fault::new(FaultCode::Busy));
            }
            if super::updates::pending(app) {
                return Err(Fault::new(FaultCode::InvalidState));
            }
            // Closing goes on by itself after that.
            if !jobs(app).acknowledge() {
                service.acknowledge_unsaved_results().await?;
            }
        }
        // Answered above.
        CloseChoice::UploadEdits | CloseChoice::LeaveEdits => {}
    }
    Ok(())
}

/// What happens when nobody knows how earlier operations have ended. An update
/// is not installed then, so new jobs may begin again.
fn stays_open(jobs: &Jobs, is_update: bool) -> bool {
    if is_update {
        // Those that do not answer cannot be helped.
        let _ = jobs.keep_open();
    }
    is_update
}

// Jobs remain controllable even if the independent legacy journal is corrupt.
fn copy_close_fallback(jobs: &Jobs, choice: CloseChoice) -> Result<bool, Fault> {
    match choice {
        CloseChoice::Wait => {
            jobs.close(false)?;
            Ok(false)
        }
        CloseChoice::Cancel => {
            jobs.close(true)?;
            Ok(false)
        }
        CloseChoice::Continue => {
            jobs.keep_open()?;
            Ok(true)
        }
        CloseChoice::ExitWithoutResults if jobs.active() => Err(Fault::new(FaultCode::Busy)),
        CloseChoice::ExitWithoutResults => {
            jobs.acknowledge();
            Ok(false)
        }
        // These are about no job.
        CloseChoice::UploadEdits | CloseChoice::LeaveEdits => Ok(false),
    }
}
#[cfg(test)]
mod copy_close_tests {
    use super::*;
    use std::sync::{Mutex, atomic::AtomicBool};

    #[test]
    fn legacy_failure_fallback_can_cancel_wait_and_continue_copies() {
        let root = tempfile::tempdir().unwrap();
        let copies = CopyJobs::open(root.path(), None).unwrap();
        let jobs = Jobs(vec![copies.as_ref()]);
        assert!(!copy_close_fallback(&jobs, CloseChoice::Cancel).unwrap());
        assert!(copies.begin_capture().is_err());
        assert!(copy_close_fallback(&jobs, CloseChoice::Continue).unwrap());
        assert!(copies.begin_capture().is_ok());
        assert!(!copy_close_fallback(&jobs, CloseChoice::Wait).unwrap());
        assert!(copies.begin_capture().is_err());
    }

    /// Remembers what it was asked for.
    #[derive(Default)]
    struct Others {
        are_active: AtomicBool,
        are_unclear: AtomicBool,
        fail: bool,
        asked: Mutex<Vec<&'static str>>,
    }

    impl Others {
        fn asked(&self, what: &'static str) -> Result<(), Fault> {
            self.asked.lock().unwrap().push(what);
            match self.fail {
                true => Err(Fault::new(FaultCode::IoError)),
                false => Ok(()),
            }
        }
    }

    impl Closing for Others {
        fn active(&self) -> bool {
            self.are_active.load(Ordering::Relaxed)
        }
        fn close(&self, cancel: bool) -> Result<(), Fault> {
            self.asked(if cancel { "cancel" } else { "wait" })
        }
        fn keep_open(&self) -> Result<(), Fault> {
            self.asked("keep open")
        }
        fn has_unclear(&self) -> bool {
            self.are_unclear.load(Ordering::Relaxed)
        }
        fn acknowledge(&self) -> bool {
            self.are_unclear.swap(false, Ordering::Relaxed)
        }
    }

    /// Lets the app close, and does `then` a second after the last job has left
    /// something that is not whole. Tells whether the app closes, and what the
    /// window has shown until then.
    async fn close(
        others: &Others,
        then: impl Fn(&Jobs, &AtomicBool),
    ) -> (bool, Vec<OperationCloseState>) {
        let second = Duration::from_secs(1);
        let (closing, told) = (AtomicBool::new(true), Mutex::new(Vec::new()));
        others.are_active.store(true, Ordering::Relaxed);
        let settled = settle(
            || Jobs(vec![others]),
            || closing.load(Ordering::Relaxed),
            |state| told.lock().unwrap().push(state),
        );
        let person = async {
            tokio::time::sleep(second).await;
            others.are_unclear.store(true, Ordering::Relaxed);
            others.are_active.store(false, Ordering::Relaxed);
            tokio::time::sleep(second).await;
            then(&Jobs(vec![others]), &closing);
        };
        let (settled, ()) = tokio::join!(settled, person);
        (settled, told.into_inner().unwrap())
    }

    #[tokio::test(start_paused = true)]
    async fn the_app_closes_when_somebody_has_heard_of_what_is_not_whole() {
        use OperationCloseState::{Deciding, ServersUnclear};
        let others = Others::default();
        let start = tokio::time::Instant::now();
        let (closes, told) = close(&others, |jobs, _| {
            assert!(!copy_close_fallback(jobs, CloseChoice::ExitWithoutResults).unwrap());
        })
        .await;
        assert_eq!(told, [Deciding, ServersUnclear]);
        assert!(closes && start.elapsed() >= Duration::from_secs(2));
    }

    #[tokio::test(start_paused = true)]
    async fn the_app_stays_open_when_somebody_wants_to_see_what_is_not_whole() {
        let others = Others::default();
        let (closes, _) = close(&others, |jobs, closing| {
            assert!(copy_close_fallback(jobs, CloseChoice::Continue).unwrap());
            closing.store(false, Ordering::Relaxed);
        })
        .await;
        assert!(!closes);
        assert_eq!(*others.asked.lock().unwrap(), ["keep open"]);
    }

    #[test]
    fn jobs_with_servers_hold_the_app_like_those_of_this_pc() {
        let root = tempfile::tempdir().unwrap();
        let copies = CopyJobs::open(root.path(), None).unwrap();
        let servers = Others::default();
        let jobs = Jobs(vec![copies.as_ref(), &servers]);
        servers.are_active.store(true, Ordering::Relaxed);
        assert!(jobs.active());
        copy_close_fallback(&jobs, CloseChoice::Wait).unwrap();
        copy_close_fallback(&jobs, CloseChoice::Cancel).unwrap();
        let refused = copy_close_fallback(&jobs, CloseChoice::ExitWithoutResults);
        assert_eq!(refused.unwrap_err().code, FaultCode::Busy);
        assert!(copy_close_fallback(&jobs, CloseChoice::Continue).unwrap());
        let asked = servers.asked.lock().unwrap().clone();
        assert_eq!(asked, ["wait", "cancel", "keep open"]);
        // Those of this PC heard the same.
        assert!(copies.begin_capture().is_ok());

        servers.are_active.store(false, Ordering::Relaxed);
        assert!(!jobs.active());
        assert!(!copy_close_fallback(&jobs, CloseChoice::ExitWithoutResults).unwrap());
    }

    #[test]
    fn jobs_can_begin_again_when_an_update_is_not_installed() {
        let others = Others::default();
        let jobs = Jobs(vec![&others]);
        assert!(!stays_open(&jobs, false));
        assert!(others.asked.lock().unwrap().is_empty());
        assert!(stays_open(&jobs, true));
        assert_eq!(*others.asked.lock().unwrap(), ["keep open"]);
    }

    #[test]
    fn all_jobs_are_told_also_when_some_do_not_answer() {
        let failing = Others {
            fail: true,
            ..Others::default()
        };
        let others = Others::default();
        let jobs = Jobs(vec![&failing, &others]);
        assert_eq!(jobs.close(true).unwrap_err().code, FaultCode::IoError);
        assert_eq!(jobs.keep_open().unwrap_err().code, FaultCode::IoError);
        assert_eq!(*others.asked.lock().unwrap(), ["cancel", "keep open"]);
    }
}

#[cfg(test)]
mod edits_close_tests {
    use super::*;
    use OperationCloseState::{EditsUnsent, Stopping};
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize},
    };

    #[derive(Default)]
    struct Saved {
        unsent: AtomicUsize,
        is_writing: AtomicBool,
    }

    impl Edits for Saved {
        async fn unsent(&self) -> usize {
            self.unsent.load(Ordering::Relaxed)
        }
        fn is_writing(&self) -> bool {
            self.is_writing.load(Ordering::Relaxed)
        }
    }

    #[derive(Default)]
    struct Person {
        has_left: AtomicBool,
        stays: AtomicBool,
    }

    /// Lets the app close with two files that are not uploaded, and does `then`
    /// a second later. Tells whether the app closes, when, and what the window
    /// has shown until then.
    async fn close(
        edits: &Saved,
        then: impl AsyncFn(&Person),
    ) -> (bool, Duration, Vec<OperationCloseState>) {
        edits.unsent.store(2, Ordering::Relaxed);
        let (person, told) = (Person::default(), Mutex::new(Vec::new()));
        let start = tokio::time::Instant::now();
        let settled = async {
            let settled = settle_edits(
                edits,
                || person.has_left.load(Ordering::Relaxed),
                || !person.stays.load(Ordering::Relaxed),
                |state| told.lock().unwrap().push(state),
            );
            (settled.await, start.elapsed())
        };
        let acts = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            then(&person).await;
        };
        let ((closes, after), ()) = tokio::join!(settled, acts);
        (closes, after, told.into_inner().unwrap())
    }

    #[tokio::test(start_paused = true)]
    async fn an_app_without_unsent_edits_closes_at_once_and_asks_nothing() {
        let start = tokio::time::Instant::now();
        let asked = |_| panic!("nobody is asked");
        assert!(settle_edits(&Saved::default(), || false, || true, asked).await);
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn the_app_closes_by_itself_when_everything_is_uploaded() {
        let edits = Saved::default();
        let (closes, after, told) = close(&edits, async |_| {
            edits.unsent.store(1, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_secs(1)).await;
            edits.unsent.store(0, Ordering::Relaxed);
        })
        .await;
        assert!(closes && after >= Duration::from_secs(2));
        // It is told only once, as the window follows the edits by itself.
        assert_eq!(told, [EditsUnsent]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_app_closes_when_somebody_leaves_what_is_not_uploaded() {
        let edits = Saved::default();
        let (closes, after, _) = close(&edits, async |person| {
            person.has_left.store(true, Ordering::Relaxed);
        })
        .await;
        assert!(closes && after < Duration::from_secs(2));
        assert_eq!(edits.unsent.load(Ordering::Relaxed), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn what_goes_into_a_file_that_is_there_is_waited_for_also_then() {
        let edits = Saved::default();
        edits.is_writing.store(true, Ordering::Relaxed);
        let (closes, after, told) = close(&edits, async |person| {
            person.has_left.store(true, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_secs(5)).await;
            edits.is_writing.store(false, Ordering::Relaxed);
        })
        .await;
        assert!(closes && after >= Duration::from_secs(6));
        assert_eq!(told, [EditsUnsent, Stopping]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_app_stays_open_when_somebody_wants_to_see_the_edits() {
        let (closes, _, told) = close(&Saved::default(), async |person| {
            person.stays.store(true, Ordering::Relaxed);
        })
        .await;
        assert!(!closes);
        assert_eq!(told, [EditsUnsent]);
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
