//! What goes on at servers, and what has become of it. It is kept only in the
//! memory: nothing of it goes on after the app has ended.
use super::files::Flow;
use crate::{
    domain::{
        Fault, FaultCode,
        operations::{ItemStatus, valid_token},
        remote::ServerName,
    },
    services::copy_jobs::{CopyStatus, Counts, JobKind, OutcomeFilter, Snapshot},
};
use serde::Serialize;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{Notify, watch};

/// As many go on at once.
const ACTIVE: usize = 8;
/// As many are kept after their end, as long as all of them together have no
/// more outcomes than this.
const ENDED: usize = 64;
const OUTCOMES: usize = 1_000_000;

/// A job as the window shows it, beside those of this PC.
#[derive(Clone, Debug, Serialize)]
pub struct RemoteJob {
    #[serde(flatten)]
    pub job: Snapshot,
    /// The one that is told in the list of jobs.
    pub server: ServerName,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOutcome {
    pub source: String,
    pub destination: Option<String>,
    pub status: ItemStatus,
    /// Why it has not changed.
    pub reason: Option<FaultCode>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOutcomes {
    pub items: Vec<RemoteOutcome>,
    pub next_offset: u64,
    pub done: bool,
}

#[derive(Clone, Default)]
pub struct RemoteJobs(Arc<Shared>);

#[derive(Default)]
struct Shared {
    /// In the order they began.
    jobs: Mutex<Vec<Job>>,
    changed: Notify,
}

struct Job {
    shown: RemoteJob,
    /// Tells how much has been copied.
    flow: Option<Arc<Flow>>,
    stop: watch::Sender<bool>,
    outcomes: Vec<Outcome>,
    items: Arc<dyn Items>,
}

struct Outcome {
    about: About,
    status: ItemStatus,
    reason: Option<FaultCode>,
}

/// What an outcome is about.
pub(super) enum About {
    /// The number of an item of the job.
    Item(u32),
    /// Something else on a server, with its address.
    Other(String),
}

/// Knows the items of a job by their numbers, so that a text is only made for
/// those that are looked at.
pub(super) trait Items: Send + Sync {
    fn source(&self, item: u32) -> String;
    fn destination(&self, item: u32) -> Option<String>;
}

/// What a new job is about.
pub(super) struct NewJob {
    pub(super) id: String,
    pub(super) kind: JobKind,
    pub(super) server: ServerName,
    pub(super) roots: usize,
    pub(super) bytes: u64,
}

impl Job {
    fn show(&self) -> RemoteJob {
        let mut shown = self.shown.clone();
        shown.job.outcome_count = self.outcomes.len() as u64;
        if let Some(flow) = &self.flow {
            shown.job.bytes_copied = flow.copied();
        }
        shown
    }

    fn is_active(&self) -> bool {
        self.shown.job.status.active()
    }

    fn cancel(&mut self) {
        if self.is_active() {
            self.shown.job.status = CopyStatus::CancelRequested;
            self.stop.send_replace(true);
        }
    }
}

impl Outcome {
    /// What was left out because somebody wanted it so is no problem.
    fn is_kept(&self, filter: OutcomeFilter) -> bool {
        let is_unwanted = self.reason == Some(FaultCode::DestinationExists);
        filter.keeps(self.status) || (self.status == ItemStatus::Skipped && !is_unwanted)
    }
}

impl RemoteJobs {
    fn lock(&self) -> MutexGuard<'_, Vec<Job>> {
        self.0.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Resolves after the next change, or at once after one that nobody has
    /// waited for. How much has been copied is no change.
    pub async fn changed(&self) {
        self.0.changed.notified().await;
    }

    pub fn list(&self) -> Vec<RemoteJob> {
        self.lock().iter().map(Job::show).collect()
    }

    pub fn get(&self, id: &str) -> Result<RemoteJob, Fault> {
        self.with(id, |job| job.show())
    }

    pub fn is_active(&self) -> bool {
        self.lock().iter().any(Job::is_active)
    }

    /// Whether there is a job with this id.
    pub fn has(&self, id: &str) -> bool {
        self.get(id).is_ok()
    }

    pub fn cancel(&self, id: &str) -> Result<RemoteJob, Fault> {
        let job = self.with(id, |job| {
            job.cancel();
            job.show()
        });
        self.0.changed.notify_one();
        job
    }

    pub fn cancel_all(&self) {
        self.lock().iter_mut().for_each(Job::cancel);
        self.0.changed.notify_one();
    }

    /// The outcomes from `offset` on that `filter` keeps, `limit` at most.
    pub fn outcomes(
        &self,
        id: &str,
        offset: u64,
        limit: usize,
        filter: OutcomeFilter,
    ) -> Result<RemoteOutcomes, Fault> {
        if !(1..=128).contains(&limit) {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        let mut next = offset;
        let mut kept = Vec::new();
        let (items, is_active) = self.with(id, |job| {
            let start = job.outcomes.len().min(offset as usize);
            for outcome in &job.outcomes[start..] {
                if kept.len() == limit {
                    break;
                }
                next += 1;
                if outcome.is_kept(filter) {
                    let about = match &outcome.about {
                        About::Item(item) => Ok(*item),
                        About::Other(address) => Err(address.clone()),
                    };
                    kept.push((about, outcome.status, outcome.reason));
                }
            }
            let is_end = next >= job.outcomes.len() as u64;
            (job.items.clone(), job.is_active() || !is_end)
        })?;
        let tell = kept.into_iter().map(|(about, status, reason)| {
            let (source, destination) = match about {
                Ok(item) => (items.source(item), items.destination(item)),
                Err(address) => (address, None),
            };
            RemoteOutcome {
                source,
                destination,
                status,
                reason,
            }
        });
        Ok(RemoteOutcomes {
            items: tell.collect(),
            next_offset: next,
            done: !is_active,
        })
    }

    fn with<T>(&self, id: &str, work: impl FnOnce(&mut Job) -> T) -> Result<T, Fault> {
        let mut jobs = self.lock();
        let job = jobs.iter_mut().find(|job| job.shown.job.id == id);
        job.map(work).ok_or_else(|| Fault::new(FaultCode::NotFound))
    }

    /// Adds a job that has begun. It has ended when the result is dropped.
    pub(super) fn begin(&self, new: NewJob, items: Arc<dyn Items>) -> Result<Work, Fault> {
        let mut jobs = self.lock();
        let is_known = jobs.iter().any(|job| job.shown.job.id == new.id);
        if !valid_token(&new.id) || is_known {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        if jobs.iter().filter(|job| job.is_active()).count() >= ACTIVE {
            return Err(Fault::new(FaultCode::Busy));
        }
        let (stop, stopped) = watch::channel(false);
        let id = new.id.clone();
        jobs.push(Job {
            shown: RemoteJob {
                job: Snapshot {
                    id: new.id,
                    project_id: None,
                    status: CopyStatus::Running,
                    counts: Counts::default(),
                    roots_total: new.roots as u64,
                    roots_completed: 0,
                    outcome_count: 0,
                    journal_saved: true,
                    failure: None,
                    bytes_copied: 0,
                    bytes_found: new.bytes,
                    scan_complete: true,
                    kind: new.kind,
                    entries_removed: 0,
                },
                server: new.server,
            },
            flow: None,
            stop,
            outcomes: Vec::new(),
            items,
        });
        drop(jobs);
        self.0.changed.notify_one();
        Ok(Work {
            jobs: self.clone(),
            id,
            stopped,
            failure: Some(Fault::new(FaultCode::IoError)),
        })
    }

    /// Those that ended first go first.
    fn forget_old(jobs: &mut Vec<Job>) {
        loop {
            let ended = jobs.iter().filter(|job| !job.is_active()).count();
            let outcomes: usize = jobs.iter().map(|job| job.outcomes.len()).sum();
            // The newest one is what the person wants to see.
            if ended <= 1 || (ended <= ENDED && outcomes <= OUTCOMES) {
                return;
            }
            let oldest = jobs.iter().position(|job| !job.is_active());
            jobs.remove(oldest.unwrap_or_default());
        }
    }
}

/// A job, for whoever does it.
pub(super) struct Work {
    jobs: RemoteJobs,
    id: String,
    stopped: watch::Receiver<bool>,
    /// Why it has ended before everything was done. It stays so when whoever
    /// does it is gone.
    failure: Option<Fault>,
}

impl Work {
    /// Becomes true when nobody wants it any more.
    pub(super) fn stopped(&self) -> watch::Receiver<bool> {
        self.stopped.clone()
    }

    fn change(&self, work: impl FnOnce(&mut Job)) {
        // It is not forgotten while it goes on.
        let _ = self.jobs.with(&self.id, work);
    }

    pub(super) fn shows(&self, flow: &Arc<Flow>) {
        self.change(|job| job.flow = Some(flow.clone()));
    }

    pub(super) fn record(&self, about: About, status: ItemStatus, reason: Option<FaultCode>) {
        self.change(|job| {
            job.shown.job.counts.add(status);
            job.outcomes.push(Outcome {
                about,
                status,
                reason,
            });
        });
    }

    /// There is nothing more to do for one of the chosen items.
    pub(super) fn root_done(&self) {
        self.change(|job| job.shown.job.roots_completed += 1);
    }

    /// One more file or folder is removed, or has its new permissions. There
    /// can be many in a chosen one.
    pub(super) fn entry_done(&self) {
        self.change(|job| job.shown.job.entries_removed += 1);
    }

    pub(super) fn end(mut self, failure: Option<Fault>) {
        self.failure = failure;
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let failure = self.failure.take();
        let mut jobs = self.jobs.lock();
        if let Some(job) = jobs.iter_mut().find(|job| job.shown.job.id == self.id) {
            if let Some(flow) = job.flow.take() {
                job.shown.job.bytes_copied = flow.copied();
            }
            let job = &mut job.shown.job;
            let is_wanted = job.status != CopyStatus::CancelRequested;
            if !is_wanted && job.roots_completed < job.roots_total {
                job.status = CopyStatus::Cancelled;
            } else if failure.is_some() || job.counts.failed > 0 {
                job.status = CopyStatus::Failed;
                job.failure = failure;
            } else {
                job.status = CopyStatus::Succeeded;
            }
        }
        RemoteJobs::forget_old(&mut jobs);
        drop(jobs);
        self.jobs.0.changed.notify_one();
    }
}
