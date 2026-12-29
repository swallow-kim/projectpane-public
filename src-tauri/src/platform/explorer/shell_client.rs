//! App side of the shell menu host: starts `projectpane-read-worker
//! --shell-menu` on first use, sends it requests, and turns its exits and
//! hangs into faults. A host that ends while a menu is open takes only that
//! menu with it; the next `show` starts a new host.
use super::{
    context_menu::MenuPhase,
    extensions::ProgramClass,
    shell_protocol::{ExtensionTarget, ShellEvent, ShellRequest, validate},
};
use crate::{
    domain::{Fault, FaultCode, MAX_FRAME, ProgramItems},
    platform::worker_job::WorkerJob,
};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::{
        Mutex as AsyncMutex,
        mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    },
    task::JoinHandle,
    time::{Instant, sleep_until, timeout},
};

/// How long a menu may stay in `Preparing` before the host is ended.
pub const BUILD_TIMEOUT: Duration = Duration::from_secs(10);
/// How long one extension may take to give its items.
pub const READ_TIMEOUT: Duration = Duration::from_secs(3);
/// Abnormal host exits after which `warm` and `prepare` stop starting hosts.
pub const MAX_HOST_CRASHES: u8 = 3;
/// How long a new host has to say `Ready`.
const READY_TIMEOUT: Duration = Duration::from_secs(5);
/// DETACHED_PROCESS, as for the read helper: no console, pipes stay usable.
const DETACHED_PROCESS: u32 = 0x0000_0008;

type Input = Box<dyn AsyncWrite + Send + Unpin>;
type Output = Box<dyn AsyncRead + Send + Unpin>;
#[cfg(test)]
type Duplex = tokio::io::DuplexStream;
#[cfg(test)]
type Factory = Box<dyn Fn() -> Result<(Duplex, Duplex, u32), Fault> + Send + Sync>;
#[cfg(test)]
type Queued = Box<dyn Fn(&[u8]) + Send + Sync>;

/// How a host is started.
enum Launcher {
    Process(PathBuf),
    #[cfg(test)]
    Fake(Factory),
}

/// What the reader task and the requests share about one host.
struct HostState {
    /// Requests waiting for events, by id.
    pending: HashMap<u64, UnboundedSender<ShellEvent>>,
    /// Set once the host is gone or being ended; nothing registers after.
    dead: bool,
    /// The extension the host is loading, reading or running. What happens to
    /// the host meanwhile is that extension's doing, so it stays set at the end.
    reading: Option<(u64, String)>,
}

/// Counts one abnormal host exit, without wrapping around.
fn count_crash(crashes: &AtomicU8) {
    let _ = crashes.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |count| {
        Some(count.saturating_add(1))
    });
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One running host. Dropping it ends the process (`kill_on_drop` and the
/// job) and stops its pipe tasks.
struct Host {
    pid: u32,
    lines: UnboundedSender<Vec<u8>>,
    state: Arc<Mutex<HostState>>,
    crashes: Arc<AtomicU8>,
    child: Mutex<Option<Child>>,
    _job: Option<WorkerJob>,
    tasks: [JoinHandle<()>; 2],
}

impl Host {
    fn is_dead(&self) -> bool {
        lock(&self.state).dead
    }

    /// The extension the host is at, or was at when it ended.
    fn reading(&self) -> Option<(u64, String)> {
        lock(&self.state).reading.clone()
    }

    /// A receiver for the events of `id`, or `None` when the host is gone.
    fn register(&self, id: u64) -> Option<UnboundedReceiver<ShellEvent>> {
        let mut state = lock(&self.state);
        if state.dead {
            return None;
        }
        let (sender, receiver) = unbounded_channel();
        state.pending.insert(id, sender);
        Some(receiver)
    }

    /// Ends the host now. With `crash`, counts it as an abnormal exit unless
    /// its end was already noticed. Requests still waiting see the host gone.
    fn end(&self, crash: bool) {
        {
            let mut state = lock(&self.state);
            if !state.dead && crash {
                count_crash(&self.crashes);
            }
            state.dead = true;
            state.pending.clear();
        }
        for task in &self.tasks {
            task.abort();
        }
        if let Some(child) = lock(&self.child).as_mut() {
            let _ = child.start_kill();
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.end(false);
    }
}

/// The `show` in flight.
struct ShowSlot {
    id: u64,
    /// The host's stdin, once the `Show` line is queued.
    lines: Option<UnboundedSender<Vec<u8>>>,
    /// `cancel` came: a menu that is not shown yet must not be.
    cancelled: bool,
}

/// Starts and talks to the shell menu host. Dropping it ends the host.
pub struct ShellHostClient {
    launcher: Launcher,
    allow_foreground: Box<dyn Fn(u32) + Send + Sync>,
    host: AsyncMutex<Option<Arc<Host>>>,
    showing: Mutex<Option<ShowSlot>>,
    crashes: Arc<AtomicU8>,
    /// Extensions that hung or ended a host, as `{CLSID}`; not read again.
    left_out: Mutex<HashSet<String>>,
    next_id: AtomicU64,
    /// Set by `shutdown`: no host starts after it.
    closed: AtomicBool,
    /// Sees each request line as it is queued for the host.
    #[cfg(test)]
    queued: Option<Queued>,
}

fn allow_set_foreground(pid: u32) {
    // SAFETY: takes a process id by value and touches no memory of ours; it
    // only lets that process take the foreground for the coming menu.
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid) };
}

impl ShellHostClient {
    /// `executable` is the helper started as `<executable> --shell-menu`.
    /// No host is started until the first request.
    pub fn new(executable: PathBuf) -> Self {
        Self::build(
            Launcher::Process(executable),
            Box::new(allow_set_foreground),
        )
    }

    /// Each `factory` call is one host start: (host stdin, host stdout, pid).
    #[cfg(test)]
    fn with_transport(
        factory: impl Fn() -> Result<(Duplex, Duplex, u32), Fault> + Send + Sync + 'static,
        allow_foreground: impl Fn(u32) + Send + Sync + 'static,
    ) -> Self {
        Self::build(
            Launcher::Fake(Box::new(factory)),
            Box::new(allow_foreground),
        )
    }

    fn build(launcher: Launcher, allow_foreground: Box<dyn Fn(u32) + Send + Sync>) -> Self {
        Self {
            launcher,
            allow_foreground,
            host: AsyncMutex::new(None),
            showing: Mutex::new(None),
            crashes: Arc::new(AtomicU8::new(0)),
            left_out: Mutex::default(),
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            #[cfg(test)]
            queued: None,
        }
    }

    /// The pid of the running host, if one runs and is not being started.
    #[doc(hidden)]
    pub fn host_pid(&self) -> Option<u32> {
        let slot = self.host.try_lock().ok()?;
        slot.as_ref()
            .filter(|host| !host.is_dead())
            .map(|host| host.pid)
    }

    /// Whether `warm` and `prepare` may still start a host.
    pub fn prebuild_allowed(&self) -> bool {
        self.crashes.load(Ordering::SeqCst) < MAX_HOST_CRASHES
    }

    pub async fn warm(&self, path: String) -> Result<(), Fault> {
        let id = self.id();
        self.prebuild(id, ShellRequest::Warm { id, path }).await
    }

    pub async fn prepare(&self, key: u64, paths: Vec<String>) -> Result<(), Fault> {
        let id = self.id();
        self.prebuild(id, ShellRequest::Prepare { id, key, paths })
            .await
    }

    /// Shows the menu for `paths` over `parent` and forwards each phase in
    /// order. `Ok(true)` means a command was handed to the Shell.
    pub async fn show(
        &self,
        parent: usize,
        key: Option<u64>,
        paths: Vec<String>,
        phase: impl Fn(MenuPhase) + Send + Sync + 'static,
    ) -> Result<bool, Fault> {
        let id = self.id();
        let request = ShellRequest::Show {
            id,
            key,
            parent: parent as u64,
            paths,
        };
        self.show_request(id, request, phase).await
    }

    /// As `show`, for the empty space of the open folder `path`.
    pub async fn show_background(
        &self,
        parent: usize,
        path: String,
        phase: impl Fn(MenuPhase) + Send + Sync + 'static,
    ) -> Result<bool, Fault> {
        let id = self.id();
        let request = ShellRequest::ShowBackground {
            id,
            parent: parent as u64,
            path,
        };
        self.show_request(id, request, phase).await
    }

    /// The items the extensions `classes` offer for `target`, in that order. One
    /// that hangs or ends the host is left out until the app starts again, and
    /// the rest are read by a new host.
    pub async fn list_extensions(
        &self,
        target: ExtensionTarget,
        classes: Vec<ProgramClass>,
    ) -> Result<Vec<ProgramItems>, Fault> {
        let mut waiting = classes;
        let mut found = Vec::new();
        loop {
            {
                let left_out = lock(&self.left_out);
                waiting.retain(|one| !left_out.contains(&one.class));
            }
            if waiting.is_empty() || self.read_waiting(&target, &mut waiting, &mut found).await? {
                return Ok(found);
            }
        }
    }

    /// Reads the extensions in `waiting` with one request and moves what they
    /// offer to `found`. `false` when an extension ended the host on the way.
    async fn read_waiting(
        &self,
        target: &ExtensionTarget,
        waiting: &mut Vec<ProgramClass>,
        found: &mut Vec<ProgramItems>,
    ) -> Result<bool, Fault> {
        let id = self.id();
        let request = ShellRequest::ListExtensions {
            id,
            target: target.clone(),
            classes: waiting.iter().map(|one| one.class.clone()).collect(),
        };
        validate(&request)?;
        let line = encode(&request)?;
        if lock(&self.showing).is_some() {
            return Err(Fault::new(FaultCode::Busy));
        }
        let host = self.host().await?;
        let Some(mut events) = host.register(id) else {
            return Err(self.exited());
        };
        let _registered = Registered { host: &host, id };
        if !self.queue(&host, line) {
            return Err(self.exited());
        }
        // Until the host gets to an extension it may still build a Windows menu.
        let mut deadline = Instant::now() + BUILD_TIMEOUT;
        loop {
            let event = tokio::select! {
                biased;
                event = events.recv() => event,
                () = sleep_until(deadline) => {
                    if self.leave_out(&host).is_some() {
                        return Ok(false);
                    }
                    // An open Windows menu holds the host for as long as it likes.
                    if lock(&self.showing).is_some() {
                        return Ok(true);
                    }
                    host.end(true);
                    return Err(self.failed(FaultCode::ShellHostUnresponsive));
                }
            };
            match event {
                Some(ShellEvent::Reading { .. }) => deadline = Instant::now() + READ_TIMEOUT,
                Some(ShellEvent::Items { class, items, .. }) => {
                    deadline = Instant::now() + BUILD_TIMEOUT;
                    let Some(index) = waiting.iter().position(|one| one.class == class) else {
                        continue;
                    };
                    let ProgramClass { program, class } = waiting.remove(index);
                    if !items.is_empty() {
                        found.push(ProgramItems {
                            program,
                            class,
                            items,
                        });
                    }
                }
                Some(ShellEvent::Done { result, .. }) => return result.map(|_| true),
                Some(ShellEvent::Ready { .. } | ShellEvent::Phase { .. }) => {}
                None if self.leave_out(&host).is_some() => return Ok(false),
                None => return Err(self.exited()),
            }
        }
    }

    /// Ends `host` if an extension keeps it or ended it, without counting that
    /// against the Windows menu, and leaves the extension out from now on.
    /// Returns the id of the request the extension was loaded for.
    fn leave_out(&self, host: &Host) -> Option<u64> {
        let (id, class) = host.reading()?;
        host.end(false);
        if lock(&self.left_out).insert(class.clone()) {
            eprintln!("shell_extension_left_out class={class}");
        }
        Some(id)
    }

    /// Runs the item `command` of the extension `class` for `target` if it is
    /// still called `label`. Answered as `show`, whose place it takes.
    pub async fn run_extension(
        &self,
        parent: usize,
        target: ExtensionTarget,
        class: String,
        command: u32,
        label: String,
        phase: impl Fn(MenuPhase) + Send + Sync + 'static,
    ) -> Result<bool, Fault> {
        let id = self.id();
        let request = ShellRequest::RunExtension {
            id,
            parent: parent as u64,
            target,
            class,
            command,
            label,
        };
        self.show_request(id, request, phase).await
    }

    async fn show_request(
        &self,
        id: u64,
        request: ShellRequest,
        phase: impl Fn(MenuPhase) + Send + Sync + 'static,
    ) -> Result<bool, Fault> {
        validate(&request)?;
        let line = encode(&request)?;
        let _claim = self.claim_show(id)?;
        // An extension that another request reads can end the host first. Each
        // time one more is left out, so this ends.
        loop {
            if let Some(shown) = self.show_once(id, &line, &phase).await? {
                return Ok(shown);
            }
        }
    }

    /// Sends the `show` in flight to the host once. `None` when an extension
    /// read for another request ended the host before anything was shown.
    async fn show_once(
        &self,
        id: u64,
        line: &[u8],
        phase: &(impl Fn(MenuPhase) + Send + Sync),
    ) -> Result<Option<bool>, Fault> {
        let host = self.host().await?;
        let Some(mut events) = host.register(id) else {
            return Err(self.exited());
        };
        let _registered = Registered { host: &host, id };
        {
            let mut showing = lock(&self.showing);
            let Some(slot) = showing.as_mut().filter(|slot| slot.id == id) else {
                // Defensive: `_claim` holds the slot for this id until return.
                return Err(Fault::new(FaultCode::InvalidState));
            };
            if slot.cancelled {
                return Ok(Some(false));
            }
            // Right before the line goes out, so the host's menu may take the
            // foreground; under the slot lock, so a `Cancel` queues after it.
            (self.allow_foreground)(host.pid);
            if !self.queue(&host, line.to_vec()) {
                return Err(self.exited());
            }
            slot.lines = Some(host.lines.clone());
        }
        let mut last = None;
        // From the request: a host stuck in an earlier warm-up or prepare
        // never reaches `Preparing` for this menu.
        let mut deadline = Some(Instant::now() + BUILD_TIMEOUT);
        loop {
            let event = match deadline {
                Some(deadline) => tokio::select! {
                    biased;
                    event = events.recv() => event,
                    () = sleep_until(deadline) => {
                        match self.leave_out(&host) {
                            Some(at) if at != id => return Ok(None),
                            Some(_) => return Err(Fault::new(FaultCode::ShellHostUnresponsive)),
                            None => host.end(true),
                        }
                        return Err(self.failed(FaultCode::ShellHostUnresponsive));
                    }
                },
                None => events.recv().await,
            };
            match event {
                Some(ShellEvent::Phase { phase: seen, .. }) => {
                    match seen {
                        MenuPhase::Preparing => {
                            deadline = Some(Instant::now() + BUILD_TIMEOUT);
                        }
                        MenuPhase::Tracking | MenuPhase::Invoking | MenuPhase::Inactive => {
                            deadline = None;
                        }
                        MenuPhase::Invoked | MenuPhase::Cancelled | MenuPhase::Failed => {}
                    }
                    last = Some(seen);
                    phase(seen);
                }
                Some(ShellEvent::Done { result, .. }) => {
                    // Answered: nothing is left for a `Cancel` to close.
                    if let Some(slot) = lock(&self.showing).as_mut() {
                        slot.lines = None;
                    }
                    return result.map(Some);
                }
                Some(ShellEvent::Reading { .. }) => {
                    deadline = Some(Instant::now() + READ_TIMEOUT);
                }
                Some(ShellEvent::Ready { .. } | ShellEvent::Items { .. }) => {}
                // Kept even past the crash limit: the command may have run.
                None if last == Some(MenuPhase::Invoking) => {
                    return Err(Fault::new(FaultCode::ShellCommandInterrupted));
                }
                None => {
                    return match self.leave_out(&host) {
                        Some(at) if at != id => Ok(None),
                        Some(_) => Err(Fault::new(FaultCode::ShellHostExited)),
                        None => Err(self.exited()),
                    };
                }
            }
        }
    }

    /// Ends the running host, if any, without counting it as an abnormal
    /// exit. A request in flight returns as for a host that exited; the next
    /// request starts a new host. For closing the app while a menu request
    /// has not returned.
    pub async fn end_host(&self) {
        if let Some(host) = self.host.lock().await.take() {
            host.end(false);
        }
    }

    /// Ends the host for good and waits until its process has exited; no
    /// request starts a host afterwards. For handing the app over to the
    /// update installer, which cannot replace the helper executable while a
    /// host still runs it.
    pub async fn shutdown(&self) -> Result<(), Fault> {
        self.closed.store(true, Ordering::SeqCst);
        let Some(host) = self.host.lock().await.take() else {
            return Ok(());
        };
        host.end(false);
        let child = lock(&host.child).take();
        if let Some(mut child) = child {
            child
                .wait()
                .await
                .map_err(|_| Fault::new(FaultCode::WorkerUnavailable))?;
        }
        Ok(())
    }

    /// Sends `Cancel` for the `show` in flight, if any. A `show` that has not
    /// sent its request yet returns `Ok(false)` without showing.
    pub fn cancel(&self) {
        let mut showing = lock(&self.showing);
        let Some(slot) = showing.as_mut() else {
            return;
        };
        slot.cancelled = true;
        if let Some(lines) = &slot.lines
            && let Ok(line) = encode(&ShellRequest::Cancel { id: slot.id })
        {
            let _ = lines.send(line);
        }
    }

    /// Queues one request line for `host`; `false` once its stdin is gone.
    fn queue(&self, host: &Host, line: Vec<u8>) -> bool {
        #[cfg(test)]
        if let Some(queued) = &self.queued {
            queued(&line);
        }
        host.lines.send(line).is_ok()
    }

    fn id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// `warm` and `prepare`: `Ok(())` without a host once hosts keep exiting,
    /// and `Busy` while a `show` is in flight.
    async fn prebuild(&self, id: u64, request: ShellRequest) -> Result<(), Fault> {
        validate(&request)?;
        let line = encode(&request)?;
        if !self.prebuild_allowed() {
            return Ok(());
        }
        if lock(&self.showing).is_some() {
            return Err(Fault::new(FaultCode::Busy));
        }
        let host = self.host().await?;
        let Some(mut events) = host.register(id) else {
            return Err(self.exited());
        };
        let _registered = Registered { host: &host, id };
        if !self.queue(&host, line) {
            return Err(self.exited());
        }
        loop {
            match events.recv().await {
                Some(ShellEvent::Done { result, .. }) => return result.map(|_| ()),
                Some(_) => {}
                None => return Err(self.exited()),
            }
        }
    }

    fn claim_show(&self, id: u64) -> Result<ShowClaim<'_>, Fault> {
        let mut showing = lock(&self.showing);
        if showing.is_some() {
            return Err(Fault::new(FaultCode::Busy));
        }
        *showing = Some(ShowSlot {
            id,
            lines: None,
            cancelled: false,
        });
        Ok(ShowClaim { client: self, id })
    }

    /// `code`, or `ShellHostExitsRepeatedly` once hosts keep exiting.
    fn failed(&self, code: FaultCode) -> Fault {
        if self.prebuild_allowed() {
            Fault::new(code)
        } else {
            Fault::new(FaultCode::ShellHostExitsRepeatedly)
        }
    }

    fn exited(&self) -> Fault {
        self.failed(FaultCode::ShellHostExited)
    }

    /// The running host, started if there is none. A start that fails or
    /// says no `Ready` within `READY_TIMEOUT` counts as an abnormal exit.
    async fn host(&self) -> Result<Arc<Host>, Fault> {
        let mut slot = self.host.lock().await;
        if self.closed.load(Ordering::SeqCst) {
            return Err(Fault::new(FaultCode::WorkerUnavailable));
        }
        if let Some(host) = slot.as_ref().filter(|host| !host.is_dead()) {
            return Ok(Arc::clone(host));
        }
        *slot = None;
        match self.start().await {
            Some(host) => {
                let host = Arc::new(host);
                *slot = Some(Arc::clone(&host));
                Ok(host)
            }
            None => {
                count_crash(&self.crashes);
                Err(self.exited())
            }
        }
    }

    async fn start(&self) -> Option<Host> {
        let (input, output, pid, child, job): (Input, Output, _, _, _) = match &self.launcher {
            Launcher::Process(executable) => {
                let (mut child, job) = match spawn_process(executable).await {
                    Ok(started) => started,
                    Err(error) => {
                        eprintln!("shell_menu_host_start_failed kind={:?}", error.kind());
                        return None;
                    }
                };
                let pid = child.id()?;
                let input = child.stdin.take()?;
                let output = child.stdout.take()?;
                (
                    Box::new(input),
                    Box::new(output),
                    pid,
                    Some(child),
                    Some(job),
                )
            }
            #[cfg(test)]
            Launcher::Fake(factory) => {
                let (input, output, pid) = factory().ok()?;
                (Box::new(input), Box::new(output), pid, None, None)
            }
        };
        // Returning early drops `child`, which kills it.
        let mut output = BufReader::new(output);
        let ready = timeout(READY_TIMEOUT, async {
            let mut line = Vec::new();
            loop {
                match read_frame(&mut output, &mut line).await {
                    Ok(Some(true)) => {
                        return matches!(
                            serde_json::from_slice(&line),
                            Ok(ShellEvent::Ready { .. })
                        );
                    }
                    Ok(Some(false)) => {}
                    Ok(None) | Err(_) => return false,
                }
            }
        })
        .await;
        if ready != Ok(true) {
            return None;
        }
        let state = Arc::new(Mutex::new(HostState {
            pending: HashMap::new(),
            dead: false,
            reading: None,
        }));
        let (lines, queued) = unbounded_channel();
        let tasks = [
            tokio::spawn(write_lines(input, queued)),
            tokio::spawn(read_events(
                output,
                Arc::clone(&state),
                Arc::clone(&self.crashes),
            )),
        ];
        Some(Host {
            pid,
            lines,
            state,
            crashes: Arc::clone(&self.crashes),
            child: Mutex::new(child),
            _job: job,
            tasks,
        })
    }
}

async fn spawn_process(executable: &Path) -> io::Result<(Child, WorkerJob)> {
    let mut command = Command::new(executable);
    command
        .arg("--shell-menu")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // Never piped: the host writes diagnostics there, and a pipe nobody
        // reads could block it.
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .creation_flags(DETACHED_PROCESS);
    // The host dies with the app, but programs its menu commands start leave
    // the job and keep running, as they did when the menu ran in the app.
    let job = WorkerJob::new_with_silent_breakaway()?;
    let mut child = command.spawn()?;
    job.assign(&mut child).await?;
    Ok((child, job))
}

/// Frees the `show` slot when `show` returns or is dropped.
struct ShowClaim<'a> {
    client: &'a ShellHostClient,
    id: u64,
}

impl Drop for ShowClaim<'_> {
    /// A `show` dropped before its answer closes its menu, so the host does
    /// not keep a menu the client no longer tracks.
    fn drop(&mut self) {
        let mut showing = lock(&self.client.showing);
        if showing.as_ref().is_some_and(|slot| slot.id == self.id)
            && let Some(lines) = showing.take().and_then(|slot| slot.lines)
            && let Ok(line) = encode(&ShellRequest::Cancel { id: self.id })
        {
            let _ = lines.send(line);
        }
    }
}

/// Removes a request's event channel when it returns or is dropped.
struct Registered<'a> {
    host: &'a Host,
    id: u64,
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        lock(&self.host.state).pending.remove(&self.id);
    }
}

/// One request line; refused if the host would drop it as too long.
fn encode(request: &ShellRequest) -> Result<Vec<u8>, Fault> {
    let mut line = serde_json::to_vec(request).map_err(|_| Fault::new(FaultCode::ProtocolError))?;
    if line.len() >= MAX_FRAME {
        return Err(Fault::new(FaultCode::PayloadLimit));
    }
    line.push(b'\n');
    Ok(line)
}

/// Reads one `\n`-terminated line of at most `MAX_FRAME` bytes into `line`.
/// `Some(false)` is a longer line, read and dropped whole; `None` is the end
/// of the stream.
async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    line: &mut Vec<u8>,
) -> io::Result<Option<bool>> {
    line.clear();
    let mut too_long = false;
    loop {
        let room = (MAX_FRAME + 1 - line.len()) as u64;
        let read = (&mut *reader).take(room).read_until(b'\n', line).await?;
        if line.ends_with(b"\n") {
            return Ok(Some(!too_long));
        }
        if read == 0 {
            return Ok(None);
        }
        if line.len() > MAX_FRAME {
            too_long = true;
            line.clear();
        }
    }
}

async fn write_lines(mut input: Input, mut queued: UnboundedReceiver<Vec<u8>>) {
    while let Some(line) = queued.recv().await {
        if input.write_all(&line).await.is_err() || input.flush().await.is_err() {
            return;
        }
    }
}

/// Hands each event to the request with its id until the host's stdout
/// ends. That end counts as an abnormal exit unless the client ended it or an
/// extension was being read or run.
/// Malformed lines and events for no request in flight are skipped.
async fn read_events(
    mut output: BufReader<Output>,
    state: Arc<Mutex<HostState>>,
    crashes: Arc<AtomicU8>,
) {
    let mut line = Vec::new();
    while let Ok(Some(fits)) = read_frame(&mut output, &mut line).await {
        if !fits {
            continue;
        }
        let (id, event) = match serde_json::from_slice(&line) {
            Ok(
                event @ (ShellEvent::Phase { id, .. }
                | ShellEvent::Reading { id, .. }
                | ShellEvent::Items { id, .. }
                | ShellEvent::Done { id, .. }),
            ) => (id, event),
            Ok(ShellEvent::Ready { .. }) | Err(_) => continue,
        };
        let mut state = lock(&state);
        match &event {
            ShellEvent::Reading { class, .. } => state.reading = Some((id, class.clone())),
            ShellEvent::Items { .. } | ShellEvent::Done { .. }
                if state.reading.as_ref().is_some_and(|(at, _)| *at == id) =>
            {
                state.reading = None;
            }
            _ => {}
        }
        if let Some(sender) = state.pending.get(&id) {
            let _ = sender.send(event);
        }
    }
    let mut state = lock(&state);
    if !state.dead {
        state.dead = true;
        if state.reading.is_none() {
            count_crash(&crashes);
        }
    }
    state.pending.clear();
}

#[cfg(test)]
#[path = "shell_client_tests.rs"]
mod tests;
