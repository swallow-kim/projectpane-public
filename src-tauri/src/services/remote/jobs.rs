//! What goes on at servers, and what has become of it. It is kept only in the
//! memory: nothing of it goes on after the app has ended.
use super::{files::Flow, turns::Stop};
use crate::{
    domain::{
        Fault, FaultCode,
        operations::{ItemStatus, valid_token},
        remote::ServerName,
    },
    services::copy_jobs::{CopyStatus, Counts, JobKind, OutcomeFilter, Snapshot},
};
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::{
    select,
    sync::{Notify, watch},
};

/// As many go on at once.
const ACTIVE: usize = 8;
/// As many are kept after their end, as long as all of them together have no
/// more outcomes than this.
const ENDED: usize = 64;
const OUTCOMES: usize = 1_000_000;
/// So many cancels are remembered that came before what they are about.
const EARLY: usize = 64;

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
    /// Why it has not changed, or what is amiss with it when it has.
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
    state: Mutex<State>,
    changed: Notify,
}

#[derive(Default)]
struct State {
    /// In the order they began.
    jobs: Vec<Job>,
    /// The ids of what is asked for and has not begun, and what ends it.
    asked: Vec<(String, watch::Sender<bool>)>,
    /// The ids of what was cancelled before anybody has heard of it.
    early: VecDeque<String>,
    /// Nothing begins any more.
    is_closing: bool,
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
    /// What was left out because somebody wanted it so is no problem. A copy that
    /// is there, but not quite like its original, is one.
    fn is_kept(&self, filter: OutcomeFilter) -> bool {
        let is_unwanted = self.reason == Some(FaultCode::DestinationExists);
        filter.keeps(self.status) || (self.reason.is_some() && !is_unwanted)
    }
}

impl State {
    fn job(&mut self, id: &str) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|job| job.shown.job.id == id)
    }

    fn asked(&self, id: &str) -> Option<&watch::Sender<bool>> {
        let (_, stop) = self.asked.iter().find(|(asked, _)| asked == id)?;
        Some(stop)
    }
}

impl RemoteJobs {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Resolves after the next change, or at once after one that nobody has
    /// waited for. How much has been copied is no change.
    pub async fn changed(&self) {
        self.0.changed.notified().await;
    }

    pub fn list(&self) -> Vec<RemoteJob> {
        self.lock().jobs.iter().map(Job::show).collect()
    }

    pub fn get(&self, id: &str) -> Result<RemoteJob, Fault> {
        self.with(id, |job| job.show())
    }

    pub fn is_active(&self) -> bool {
        self.lock().jobs.iter().any(Job::is_active)
    }

    /// Nobody wants any more what has this id. That can be a job, something that
    /// has not begun, or something that is still to come.
    pub fn cancel(&self, id: &str) {
        let mut state = self.lock();
        if let Some(job) = state.job(id) {
            job.cancel();
            drop(state);
            self.0.changed.notify_one();
        } else if let Some(stop) = state.asked(id) {
            stop.send_replace(true);
        } else if valid_token(id) {
            if state.early.len() == EARLY {
                state.early.pop_front();
            }
            state.early.push_back(id.to_owned());
        }
    }

    /// Something is asked for that gets this new id. It can be cancelled before
    /// it begins.
    pub(super) fn ask(&self, id: &str) -> Result<Asked, Fault> {
        let mut state = self.lock();
        if !valid_token(id) || state.job(id).is_some() || state.asked(id).is_some() {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        if state.early.iter().any(|early| early == id) {
            return Err(Fault::new(FaultCode::Cancelled));
        }
        let (stop, stopped) = watch::channel(false);
        state.asked.push((id.to_owned(), stop));
        Ok(Asked {
            jobs: self.clone(),
            id: id.to_owned(),
            stop: Stop::when(stopped),
        })
    }

    /// The app wants to close, so nothing begins any more. What goes on comes to
    /// its end, or is cancelled as well.
    pub fn close(&self, cancel: bool) {
        let mut state = self.lock();
        state.is_closing = true;
        if cancel {
            state.jobs.iter_mut().for_each(Job::cancel);
        }
        drop(state);
        self.0.changed.notify_one();
    }

    /// The app does not close after all.
    pub fn keep_open(&self) {
        self.lock().is_closing = false;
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
        let mut state = self.lock();
        let job = state.job(id).map(work);
        job.ok_or_else(|| Fault::new(FaultCode::NotFound))
    }

    /// Adds a job that has begun. It has ended when the result is dropped.
    pub(super) fn begin(&self, new: NewJob, items: Arc<dyn Items>) -> Result<Work, Fault> {
        let mut state = self.lock();
        if !valid_token(&new.id) || state.job(&new.id).is_some() {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        if state.asked(&new.id).is_some_and(|stop| *stop.borrow()) {
            return Err(Fault::new(FaultCode::Cancelled));
        }
        let active = state.jobs.iter().filter(|job| job.is_active()).count();
        if state.is_closing || active >= ACTIVE {
            return Err(Fault::new(FaultCode::Busy));
        }
        let (stop, stopped) = watch::channel(false);
        let id = new.id.clone();
        state.jobs.push(Job {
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
        drop(state);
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

/// Something that is asked for. It is over when it has begun as a job, or when
/// nothing comes of it.
pub(super) struct Asked {
    jobs: RemoteJobs,
    id: String,
    pub(super) stop: Stop,
}

impl Asked {
    /// Does what comes before the beginning, for as long as somebody wants it.
    pub(super) async fn wait<T>(
        &self,
        work: impl Future<Output = Result<T, Fault>>,
    ) -> Result<T, Fault> {
        select! {
            biased;
            fault = self.stop.comes() => Err(fault),
            done = work => done,
        }
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        self.jobs.lock().asked.retain(|(id, _)| *id != self.id);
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
    pub(super) fn stop(&self) -> Stop {
        Stop::when(self.stopped.clone())
    }

    fn change(&self, work: impl FnOnce(&mut Job)) {
        // It is not forgotten while it goes on.
        let _ = self.jobs.with(&self.id, work);
    }

    pub(super) fn shows(&self, flow: &Arc<Flow>) {
        self.change(|job| job.flow = Some(flow.clone()));
    }

    /// Gives the outcome a number.
    pub(super) fn record(
        &self,
        about: About,
        status: ItemStatus,
        reason: Option<FaultCode>,
    ) -> usize {
        let mut number = 0;
        self.change(|job| {
            job.shown.job.counts.add(status);
            number = job.outcomes.len();
            job.outcomes.push(Outcome {
                about,
                status,
                reason,
            });
        });
        number
    }

    /// Something is amiss with what has changed, as it turns out afterwards.
    pub(super) fn note(&self, number: usize, reason: FaultCode) {
        self.change(|job| {
            if let Some(outcome) = job.outcomes.get_mut(number) {
                outcome.reason = Some(reason);
            }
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
        let mut state = self.jobs.lock();
        if let Some(job) = state.job(&self.id) {
            if let Some(flow) = job.flow.take() {
                job.shown.job.bytes_copied = flow.copied();
            }
            let job = &mut job.shown.job;
            let is_wanted = job.status != CopyStatus::CancelRequested;
            if !is_wanted && job.roots_completed < job.roots_total {
                job.status = CopyStatus::Cancelled;
            } else if failure.is_some() || job.counts.failed + job.counts.unknown > 0 {
                job.status = CopyStatus::Failed;
                job.failure = failure;
            } else {
                job.status = CopyStatus::Succeeded;
            }
        }
        RemoteJobs::forget_old(&mut state.jobs);
        drop(state);
        self.jobs.0.changed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nothing;

    impl Items for Nothing {
        fn source(&self, _: u32) -> String {
            String::new()
        }
        fn destination(&self, _: u32) -> Option<String> {
            None
        }
    }

    fn begin(jobs: &RemoteJobs, id: &str) -> Result<Work, Fault> {
        let new = NewJob {
            id: id.to_owned(),
            kind: JobKind::Upload,
            server: ServerName::parse("test-server").unwrap(),
            roots: 1,
            bytes: 0,
        };
        jobs.begin(new, Arc::new(Nothing))
    }

    fn status(jobs: &RemoteJobs, id: &str) -> CopyStatus {
        jobs.get(id).unwrap().job.status
    }

    fn has(jobs: &RemoteJobs, id: &str) -> bool {
        jobs.get(id).is_ok()
    }

    #[test]
    fn a_cancel_counts_until_the_very_beginning() {
        let jobs = RemoteJobs::default();
        let asked = jobs.ask("first").unwrap();
        jobs.cancel("first");
        assert!(asked.stop.has_come());
        let refused = begin(&jobs, "first").err().unwrap();
        assert_eq!(refused.code, FaultCode::Cancelled);
        drop(asked);

        let _asked = jobs.ask("second").unwrap();
        let work = begin(&jobs, "second").unwrap();
        jobs.cancel("second");
        assert!(work.stop().has_come());
        // Nothing gets the id of something else.
        assert_eq!(code(jobs.ask("second")), FaultCode::InvalidRequest);
    }

    #[test]
    fn only_the_last_early_cancels_are_remembered() {
        let jobs = RemoteJobs::default();
        for n in 0..=EARLY {
            jobs.cancel(&format!("job-{n}"));
        }
        assert!(jobs.ask("job-0").is_ok());
        assert_eq!(code(jobs.ask("job-1")), FaultCode::Cancelled);
        assert_eq!(jobs.lock().early.len(), EARLY);
    }

    fn code(asked: Result<Asked, Fault>) -> FaultCode {
        asked.err().unwrap().code
    }

    #[test]
    fn nothing_begins_any_more_while_the_app_closes() {
        let jobs = RemoteJobs::default();
        let work = begin(&jobs, "first").unwrap();
        jobs.close(false);
        // What goes on already comes to its end.
        assert_eq!(status(&jobs, "first"), CopyStatus::Running);
        let refused = begin(&jobs, "second").err().unwrap();
        assert_eq!(refused.code, FaultCode::Busy);
        work.end(None);
        assert!(!jobs.is_active());
        assert_eq!(status(&jobs, "first"), CopyStatus::Succeeded);
        assert!(begin(&jobs, "second").is_err());

        jobs.keep_open();
        assert!(begin(&jobs, "second").is_ok());
    }

    #[test]
    fn what_goes_on_can_be_cancelled_by_closing() {
        let jobs = RemoteJobs::default();
        let work = begin(&jobs, "first").unwrap();
        jobs.close(true);
        assert_eq!(status(&jobs, "first"), CopyStatus::CancelRequested);
        assert!(work.stop().has_come());
        // It is still there until it has cleaned up.
        assert!(jobs.is_active());
        drop(work);
        assert_eq!(status(&jobs, "first"), CopyStatus::Cancelled);
    }

    #[test]
    fn only_the_last_jobs_are_kept_after_their_end() {
        let jobs = RemoteJobs::default();
        let work = begin(&jobs, "goes-on").unwrap();
        for n in 0..=ENDED {
            begin(&jobs, &format!("job-{n}")).unwrap().end(None);
        }
        assert!(!has(&jobs, "job-0"));
        assert!(has(&jobs, "job-1") && has(&jobs, "goes-on"));
        assert_eq!(jobs.list().len(), ENDED + 1);
        work.end(None);
        assert!(!has(&jobs, "goes-on"));
    }

    #[test]
    fn results_do_not_take_more_and_more_memory() {
        let jobs = RemoteJobs::default();
        let fill = |id, count| {
            let work = begin(&jobs, id).unwrap();
            for _ in 0..count {
                work.record(About::Item(0), ItemStatus::Changed, None);
            }
            work.end(None);
        };
        fill("first", 10);
        fill("second", OUTCOMES - 10);
        assert!(has(&jobs, "first"));
        fill("third", 1);
        assert!(!has(&jobs, "first") && has(&jobs, "second"));
        // The last one is there however large it is.
        fill("fourth", OUTCOMES + 1);
        assert_eq!(jobs.list().len(), 1);
        assert!(has(&jobs, "fourth"));
    }
}
