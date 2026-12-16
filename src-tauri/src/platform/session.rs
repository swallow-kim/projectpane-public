#[cfg(windows)]
use super::worker_job;
use crate::domain::*;
use std::{
    path::Path,
    process::Stdio,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{Mutex as AsyncMutex, MutexGuard as AsyncMutexGuard, watch},
    time::timeout,
};
pub(crate) struct Pipes {
    child: Child,
    #[cfg(windows)]
    _job: worker_job::WorkerJob,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    /// Whether the last `Batch` under the current binding finished the listing.
    complete: bool,
}

/// The listing a worker serves. Only the holder of the pipe lock changes it.
struct Binding {
    /// `None` while the worker is parked between listings.
    identity: Option<Identity>,
    /// The folder the bound listing opened; `None` while parked.
    path: Option<String>,
    /// Counts parks, so a late retirement cannot end a later park.
    parked: u64,
}

pub(crate) struct Session {
    binding: Mutex<Binding>,
    pid: Option<u32>,
    pub(crate) pipes: AsyncMutex<Pipes>,
    /// Once set it stays set; a cancelled session is never claimed again.
    pub(crate) cancelled: watch::Sender<bool>,
}

/// A failed exchange. `transport` is true only when no intact reply arrived
/// (a pipe error, EOF, or a malformed reply line); a worker's own fault, a
/// timeout and a cancellation are not transport failures.
pub(crate) struct Failed {
    pub(crate) fault: Fault,
    pub(crate) transport: bool,
}

impl Failed {
    fn lost(fault: impl Into<Fault>) -> Self {
        Self {
            fault: fault.into(),
            transport: true,
        }
    }
}

impl From<Fault> for Failed {
    fn from(fault: Fault) -> Self {
        Self {
            fault,
            transport: false,
        }
    }
}

/// An idle worker rebound to a new identity. It holds the pipe lock.
pub(crate) struct Claim<'a> {
    session: &'a Session,
    pipes: AsyncMutexGuard<'a, Pipes>,
    identity: Identity,
    path: String,
}

impl Claim<'_> {
    /// Opens the folder the worker was claimed for.
    pub(crate) async fn open(
        mut self,
        view: ListingView,
        track_changes: bool,
        deadline: Duration,
    ) -> Result<Reply, Failed> {
        let request = Request::Open {
            path: self.path,
            view,
            track_changes,
        };
        match self
            .session
            .transact(&mut self.pipes, request, deadline)
            .await?
        {
            WorkerResponse::Batch(batch) => Ok(Reply {
                identity: self.identity,
                batch,
            }),
            WorkerResponse::Located(_)
            | WorkerResponse::Target(_)
            | WorkerResponse::Targets(_)
            | WorkerResponse::Found(_)
            | WorkerResponse::Synced(_)
            | WorkerResponse::Search(_)
            | WorkerResponse::Folders(_) => Err(Fault::new(FaultCode::ProtocolError).into()),
        }
    }
}

impl Session {
    fn binding(&self) -> MutexGuard<'_, Binding> {
        self.binding.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn bound_to(&self, expected: &Identity) -> bool {
        self.binding().identity.as_ref() == Some(expected)
    }

    pub(crate) fn identity(&self) -> Option<Identity> {
        self.binding().identity.clone()
    }

    /// The folder the listing of `expected` opened, while the worker serves it.
    pub(crate) fn listing_path(&self, expected: &Identity) -> Option<String> {
        let binding = self.binding();
        if binding.identity.as_ref() != Some(expected) {
            return None;
        }
        binding.path.clone()
    }

    pub(crate) fn pid(&self) -> Option<u32> {
        self.pid
    }

    pub(crate) async fn stop_confirmed(&self) -> Result<(), Fault> {
        self.cancelled.send_replace(true);
        let mut pipes = self.pipes.lock().await;
        if pipes.child.try_wait().map_err(Fault::from)?.is_none() {
            pipes.child.kill().await.map_err(Fault::from)?;
        }
        pipes.child.wait().await.map_err(Fault::from)?;
        Ok(())
    }

    pub(crate) async fn stop(&self) {
        self.cancelled.send_replace(true);
        let mut pipes = self.pipes.lock().await;
        let _ = pipes.child.kill().await;
        let _ = pipes.child.wait().await;
    }

    /// Stops the worker only while it still serves `expected`.
    pub(crate) async fn stop_if(&self, expected: &Identity) -> bool {
        {
            let binding = self.binding();
            if binding.identity.as_ref() != Some(expected) {
                return false;
            }
            // Signalled under the binding lock: a claim either sees the signal
            // and fails, or rebinds first and this returns false.
            self.cancelled.send_replace(true);
        }
        // Wait with the binding lock released; a claim takes it while holding
        // the pipe lock. An in-flight request ends as `Cancelled` first.
        let mut pipes = self.pipes.lock().await;
        let _ = pipes.child.kill().await;
        let _ = pipes.child.wait().await;
        true
    }

    /// Rebinds an idle, live worker to `identity`, which opens `path`.
    pub(crate) fn try_claim(&self, identity: Identity, path: String) -> Option<Claim<'_>> {
        let mut pipes = self.pipes.try_lock().ok()?;
        if !matches!(pipes.child.try_wait(), Ok(None)) {
            return None;
        }
        {
            let mut binding = self.binding();
            if *self.cancelled.borrow() {
                return None;
            }
            // Under the same lock, so the new identity never reports the
            // folder of the listing this worker served before.
            binding.identity = Some(identity.clone());
            binding.path = Some(path.clone());
        }
        pipes.complete = false;
        Some(Claim {
            session: self,
            pipes,
            identity,
            path,
        })
    }

    /// Unbinds an idle, live worker whose listing for `expected` is complete.
    /// A worker still enumerating a folder is not kept.
    pub(crate) fn park(&self, expected: &Identity) -> Option<u64> {
        if !self.bound_to(expected) {
            return None;
        }
        let mut pipes = self.pipes.try_lock().ok()?;
        if !pipes.complete || !matches!(pipes.child.try_wait(), Ok(None)) {
            return None;
        }
        let mut binding = self.binding();
        if binding.identity.as_ref() != Some(expected) || *self.cancelled.borrow() {
            return None;
        }
        binding.identity = None;
        binding.path = None;
        binding.parked += 1;
        Some(binding.parked)
    }

    /// Stops the worker only if it is still in the park numbered `parked`.
    pub(crate) async fn retire(&self, parked: u64) -> bool {
        let still_parked =
            |binding: &Binding| binding.identity.is_none() && binding.parked == parked;
        // Checked before the lock too, so an expiring park never makes a
        // reused worker's request see `Busy`.
        if !still_parked(&self.binding()) {
            return false;
        }
        let Ok(mut pipes) = self.pipes.try_lock() else {
            return false;
        };
        {
            let binding = self.binding();
            if !still_parked(&binding) {
                return false;
            }
            self.cancelled.send_replace(true);
        }
        let _ = pipes.child.kill().await;
        let _ = pipes.child.wait().await;
        true
    }

    pub(crate) async fn exchange(
        &self,
        expected: &Identity,
        request: Request,
        deadline: Duration,
    ) -> Result<Reply, Fault> {
        match self.exchange_response(expected, request, deadline).await? {
            WorkerResponse::Batch(batch) => Ok(Reply {
                identity: expected.clone(),
                batch,
            }),
            WorkerResponse::Located(_)
            | WorkerResponse::Target(_)
            | WorkerResponse::Targets(_)
            | WorkerResponse::Found(_)
            | WorkerResponse::Synced(_)
            | WorkerResponse::Search(_)
            | WorkerResponse::Folders(_) => Err(Fault::new(FaultCode::ProtocolError)),
        }
    }

    pub(crate) async fn exchange_response(
        &self,
        expected: &Identity,
        request: Request,
        deadline: Duration,
    ) -> Result<WorkerResponse, Fault> {
        // A late request for a replaced identity must not take the lock from
        // the current one, nor read a batch of its listing.
        if !self.bound_to(expected) {
            return Err(Fault::new(FaultCode::StaleRequest));
        }
        // No waiting IPC queue: only one outstanding request per worker.
        let mut pipes = self
            .pipes
            .try_lock()
            .map_err(|_| Fault::new(FaultCode::Busy))?;
        if !self.bound_to(expected) {
            return Err(Fault::new(FaultCode::StaleRequest));
        }
        self.transact(&mut pipes, request, deadline)
            .await
            .map_err(|failed| failed.fault)
    }

    /// One request and reply under the caller's pipe lock.
    async fn transact(
        &self,
        pipes: &mut Pipes,
        request: Request,
        deadline: Duration,
    ) -> Result<WorkerResponse, Failed> {
        let mut cancel = self.cancelled.subscribe();
        if *cancel.borrow() {
            return Err(Fault::new(FaultCode::Cancelled).into());
        }
        let io = async {
            let mut data =
                serde_json::to_vec(&request).map_err(|_| Fault::new(FaultCode::ProtocolError))?;
            if data.len() >= MAX_FRAME {
                return Err(Fault::new(FaultCode::PayloadLimit).into());
            }
            data.push(b'\n');
            pipes.input.write_all(&data).await.map_err(Failed::lost)?;
            pipes.input.flush().await.map_err(Failed::lost)?;
            let mut line = Vec::new();
            (&mut pipes.output)
                .take(MAX_FRAME as u64 + 1)
                .read_until(b'\n', &mut line)
                .await
                .map_err(Failed::lost)?;
            if line.len() > MAX_FRAME || !line.ends_with(b"\n") {
                return Err(Failed::lost(Fault::new(FaultCode::ProtocolError)));
            }
            let response = serde_json::from_slice::<Result<WorkerResponse, Fault>>(&line)
                .map_err(|_| Failed::lost(Fault::new(FaultCode::ProtocolError)))??;
            response.validate(&request)?;
            Ok(response)
        };
        let result = tokio::select! {
            biased;
            _ = cancel.changed() => Err(Fault::new(FaultCode::Cancelled).into()),
            result = timeout(deadline, io) => result.unwrap_or_else(|_| Err(Fault::new(FaultCode::Timeout).into())),
        };
        self.settle(pipes, &result).await;
        result
    }

    /// After an exchange: notes a complete listing, keeps the worker after a
    /// fault that leaves its pipe framed, and kills it after any other failure.
    async fn settle(&self, pipes: &mut Pipes, result: &Result<WorkerResponse, Failed>) {
        match result {
            Ok(WorkerResponse::Batch(batch)) => pipes.complete = batch.complete,
            Ok(_) => {}
            // A payload limit leaves the pipe framed: the request was refused
            // before writing, or the worker answered with its own fault line.
            // A transport failure never does, whatever its code: a pipe I/O
            // error of kind NotFound or PermissionDenied carries one of these.
            Err(failed)
                if !failed.transport
                    && matches!(
                        failed.fault.code,
                        FaultCode::InvalidRequest
                            | FaultCode::InvalidPath
                            | FaultCode::NotFound
                            | FaultCode::AccessDenied
                            | FaultCode::PayloadLimit
                    ) => {}
            Err(_) => {
                self.cancelled.send_replace(true);
                let _ = pipes.child.kill().await;
                let _ = pipes.child.wait().await;
            }
        }
    }
}

#[cfg(test)]
mod contract_tests;
#[cfg(test)]
mod tests;

impl Session {
    /// Starts a worker bound to `identity`, whose listing opens `path`.
    pub(crate) async fn spawn(
        executable: &Path,
        identity: Identity,
        path: String,
    ) -> Result<Self, Fault> {
        let mut command = Command::new(executable);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        // DETACHED_PROCESS avoids creating a hidden console/conhost. Explicit
        // stdin/stdout pipe handles remain usable; do not combine CREATE_NO_WINDOW.
        command.creation_flags(0x00000008);
        #[cfg(windows)]
        let job =
            worker_job::WorkerJob::new().map_err(|_| Fault::new(FaultCode::WorkerUnavailable))?;
        let mut child = command
            .spawn()
            .map_err(|_| Fault::new(FaultCode::WorkerUnavailable))?;
        #[cfg(windows)]
        if job.assign(&mut child).await.is_err() {
            return Err(Fault::new(FaultCode::WorkerUnavailable));
        }
        let input = child
            .stdin
            .take()
            .ok_or_else(|| Fault::new(FaultCode::WorkerUnavailable))?;
        let output = child
            .stdout
            .take()
            .ok_or_else(|| Fault::new(FaultCode::WorkerUnavailable))?;
        Ok(Self {
            binding: Mutex::new(Binding {
                identity: Some(identity),
                path: Some(path),
                parked: 0,
            }),
            pid: child.id(),
            pipes: AsyncMutex::new(Pipes {
                child,
                #[cfg(windows)]
                _job: job,
                input,
                output: BufReader::new(output),
                complete: false,
            }),
            cancelled: watch::channel(false).0,
        })
    }
}
