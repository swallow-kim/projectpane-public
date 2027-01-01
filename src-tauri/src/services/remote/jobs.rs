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
    mem,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::{
    select,
    sync::{Notify, watch},
};

/// As many go on at once.
const ACTIVE: usize = 8;
/// As many are kept after their end, as long as all of them together have no
/// more items or outcomes than this.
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
    /// It has left files on a server that are not whole, or that nobody knows
    /// about, and nobody has looked at these results yet.
    pub unseen: bool,
    /// It goes on once another job has written its files on the same server.
    pub waits: bool,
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
    /// How many have ended.
    ends: u64,
    /// One was forgotten before anybody has looked at it. See
    /// `RemoteJob::unseen`.
    has_lost_one: bool,
}

struct Job {
    shown: RemoteJob,
    /// Tells how much has been copied.
    flow: Option<Arc<Flow>>,
    stop: watch::Sender<bool>,
    outcomes: Vec<Outcome>,
    items: Arc<dyn Items>,
    end: Option<End>,
}

struct End {
    /// Its place among all that have ended.
    number: u64,
    /// See `is_unclear`.
    is_unclear: bool,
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
    /// How many there are. They are kept as long as the job.
    fn count(&self) -> usize;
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

    /// How much there is to keep. It has all of its items also when nothing has
    /// become of most of them.
    fn size(&self) -> usize {
        self.outcomes.len().max(self.items.count())
    }

    fn cancel(&mut self) {
        if self.is_active() {
            self.shown.job.status = CopyStatus::CancelRequested;
            self.stop.send_replace(true);
        }
    }
}

impl Outcome {
    /// What was left out because somebody wanted it so, or because it was right
    /// already, is no problem. A copy that is there, but not quite like its
    /// original, is one.
    fn is_kept(&self, filter: OutcomeFilter) -> bool {
        let is_fine = [FaultCode::DestinationExists, FaultCode::AlreadySo];
        let has_trouble = self.reason.is_some_and(|reason| !is_fine.contains(&reason));
        filter.keeps(self.status) || has_trouble
    }
}

/// A file is not whole, a part of one is left, or nobody knows what has become
/// of something. Nothing tells of that after the app has ended.
fn is_unclear(status: ItemStatus, reason: Option<FaultCode>) -> bool {
    let reasons = [FaultCode::PartlyWritten, FaultCode::PartLeft];
    status == ItemStatus::Unknown || reason.is_some_and(|reason| reasons.contains(&reason))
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

    /// Whether the app should not close before somebody has heard of files that
    /// are not whole, or that nobody knows about. Only once nothing goes on any
    /// more.
    pub fn has_unclear(&self) -> bool {
        let state = self.lock();
        let has_unseen = state.has_lost_one || state.jobs.iter().any(|job| job.shown.unseen);
        has_unseen && !state.jobs.iter().any(Job::is_active)
    }

    /// Nobody wants to look at them. Tells whether there were some.
    pub fn acknowledge(&self) -> bool {
        let mut state = self.lock();
        let mut has_unseen = mem::take(&mut state.has_lost_one);
        for job in &mut state.jobs {
            has_unseen |= mem::take(&mut job.shown.unseen);
        }
        drop(state);
        if has_unseen {
            self.0.changed.notify_one();
        }
        has_unseen
    }

    /// The app does not close after all. Whoever wants that can look at the
    /// results now, except at those that are forgotten.
    pub fn keep_open(&self) {
        let mut state = self.lock();
        state.is_closing = false;
        state.has_lost_one = false;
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

    /// The same for somebody who looks at them.
    pub fn show(
        &self,
        id: &str,
        offset: u64,
        limit: usize,
        filter: OutcomeFilter,
    ) -> Result<RemoteOutcomes, Fault> {
        let page = self.outcomes(id, offset, limit, filter)?;
        let mut items = page.items.iter();
        if items.any(|item| is_unclear(item.status, item.reason)) {
            let was_unseen = self.with(id, |job| mem::take(&mut job.shown.unseen));
            if was_unseen.unwrap_or_default() {
                self.0.changed.notify_one();
            }
        }
        Ok(page)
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
                    // Nothing is to be written down, so nothing is missing there.
                    journal_saved: true,
                    failure: None,
                    bytes_copied: 0,
                    bytes_found: new.bytes,
                    scan_complete: true,
                    kind: new.kind,
                    entries_removed: 0,
                },
                server: new.server,
                unseen: false,
                waits: false,
            },
            flow: None,
            stop,
            outcomes: Vec::new(),
            items,
            end: None,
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

    /// Those that ended first go first. What tells of files that are not whole
    /// goes after all others, and last what nobody has looked at.
    fn forget_old(state: &mut State) {
        loop {
            let ended = state.jobs.iter().filter(|job| job.end.is_some()).count();
            let size: usize = state.jobs.iter().map(Job::size).sum();
            if ended <= ENDED && size <= OUTCOMES {
                return;
            }
            // The newest one is what the person wants to see.
            let places = state.jobs.iter().enumerate().filter_map(|(place, job)| {
                let end = job.end.as_ref()?;
                let order = (job.shown.unseen, end.is_unclear, end.number);
                (end.number != state.ends).then_some((order, place))
            });
            let Some((_, oldest)) = places.min() else {
                return;
            };
            let forgotten = state.jobs.remove(oldest);
            state.has_lost_one |= forgotten.shown.unseen;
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

    /// What has changed is not there any more, as it turns out afterwards.
    pub(super) fn lost(&self, number: usize, reason: FaultCode) {
        self.change(|job| {
            if let Some(outcome) = job.outcomes.get_mut(number)
                && outcome.status == ItemStatus::Changed
            {
                let counts = &mut job.shown.job.counts;
                counts.changed -= 1;
                counts.add(ItemStatus::Failed);
                (outcome.status, outcome.reason) = (ItemStatus::Failed, Some(reason));
            }
        });
    }

    /// Whether it has to wait for another job on the same server.
    pub(super) fn waits(&self, waits: bool) {
        self.change(|job| job.shown.waits = waits);
        self.jobs.0.changed.notify_one();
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
        state.ends += 1;
        let number = state.ends;
        if let Some(job) = state.job(&self.id) {
            let mut outcomes = job.outcomes.iter();
            let is_unclear = outcomes.any(|outcome| is_unclear(outcome.status, outcome.reason));
            job.end = Some(End { number, is_unclear });
            job.shown.unseen = is_unclear;
            job.shown.waits = false;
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
        RemoteJobs::forget_old(&mut state);
        drop(state);
        self.jobs.0.changed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::FaultCode::*;

    /// So many of them.
    struct Some(usize);

    impl Items for Some {
        fn count(&self) -> usize {
            self.0
        }
        fn source(&self, _: u32) -> String {
            String::new()
        }
        fn destination(&self, _: u32) -> Option<String> {
            None
        }
    }

    fn begin(jobs: &RemoteJobs, id: &str) -> Result<Work, Fault> {
        begin_with(jobs, id, 1)
    }

    fn begin_with(jobs: &RemoteJobs, id: &str, items: usize) -> Result<Work, Fault> {
        let new = NewJob {
            id: id.to_owned(),
            kind: JobKind::Upload,
            server: ServerName::parse("test-server").unwrap(),
            roots: 1,
            bytes: 0,
        };
        jobs.begin(new, Arc::new(Some(items)))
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
    fn a_job_that_went_on_for_long_is_not_forgotten_at_its_end() {
        let jobs = RemoteJobs::default();
        let work = begin(&jobs, "goes-on").unwrap();
        for n in 0..=ENDED {
            begin(&jobs, &format!("job-{n}")).unwrap().end(None);
        }
        assert!(!has(&jobs, "job-0"));
        assert!(has(&jobs, "job-1") && has(&jobs, "goes-on"));
        assert_eq!(jobs.list().len(), ENDED + 1);
        work.end(None);
        assert!(!has(&jobs, "job-1"));
        assert!(has(&jobs, "job-2") && has(&jobs, "goes-on"));
        assert_eq!(jobs.list().len(), ENDED);
    }

    #[test]
    fn what_tells_of_a_file_that_is_not_whole_is_forgotten_last() {
        let jobs = RemoteJobs::default();
        leave(&jobs, "damage", ItemStatus::Failed, PartlyWritten);
        for n in 0..=ENDED {
            begin(&jobs, &format!("job-{n}")).unwrap().end(None);
        }
        assert!(has(&jobs, "damage") && !has(&jobs, "job-1"));
        for n in 0..ENDED {
            leave(&jobs, &format!("more-{n}"), ItemStatus::Unknown, Timeout);
        }
        assert!(!has(&jobs, "damage") && has(&jobs, "more-0"));
        assert_eq!(jobs.list().len(), ENDED);
    }

    /// A job that ends with this outcome.
    fn leave(jobs: &RemoteJobs, id: &str, status: ItemStatus, reason: FaultCode) {
        let work = begin(jobs, id).unwrap();
        work.record(About::Item(0), status, Option::Some(reason));
        work.end(None);
    }

    const UNCLEAR: [(ItemStatus, FaultCode); 3] = [
        (ItemStatus::Failed, PartlyWritten),
        (ItemStatus::Failed, PartLeft),
        (ItemStatus::Unknown, RemoteDisconnected),
    ];

    fn unseen(jobs: &RemoteJobs) -> Vec<String> {
        let unseen = jobs.list().into_iter().filter(|job| job.unseen);
        unseen.map(|job| job.job.id).collect()
    }

    /// The results are gone with the app.
    #[test]
    fn the_app_does_not_close_before_somebody_has_seen_what_is_not_whole() {
        for (status, reason) in UNCLEAR {
            let jobs = RemoteJobs::default();
            let (first, second) = (begin(&jobs, "first"), begin(&jobs, "second"));
            let first = first.unwrap();
            first.record(About::Item(0), status, Option::Some(reason));
            jobs.close(true);
            // It may be about to clean up, and the other one goes on.
            assert!(!jobs.has_unclear());
            assert_eq!(unseen(&jobs), [""; 0]);
            drop(first);
            assert!(!jobs.has_unclear());
            assert_eq!(unseen(&jobs), ["first"], "{reason:?}");
            drop(second);
            assert!(jobs.has_unclear(), "{reason:?}");

            // Going back to the app does not show anything.
            jobs.keep_open();
            leave(&jobs, "third", ItemStatus::Failed, IoError);
            jobs.close(false);
            assert!(jobs.has_unclear());
            assert_eq!(unseen(&jobs), ["first"]);
            jobs.show("first", 0, 16, OutcomeFilter::All).unwrap();
            assert!(!jobs.has_unclear() && !jobs.acknowledge());
            assert_eq!(unseen(&jobs), [""; 0]);
        }
    }

    #[test]
    fn the_app_closes_when_nobody_wants_to_see_what_is_not_whole() {
        let jobs = RemoteJobs::default();
        leave(&jobs, "first", ItemStatus::Failed, PartlyWritten);
        leave(&jobs, "second", ItemStatus::Unknown, Timeout);
        assert!(jobs.acknowledge());
        assert!(!jobs.has_unclear() && !jobs.acknowledge());
        assert_eq!(unseen(&jobs), [""; 0]);
    }

    #[test]
    fn only_the_page_that_tells_of_it_shows_what_is_not_whole() {
        let jobs = RemoteJobs::default();
        let work = begin(&jobs, "first").unwrap();
        for _ in 0..3 {
            work.record(About::Item(0), ItemStatus::Changed, None);
        }
        work.record(
            About::Item(0),
            ItemStatus::Failed,
            Option::Some(PartlyWritten),
        );
        // More can come after this.
        let show = |offset, filter| jobs.show("first", offset, 2, filter).unwrap();
        assert_eq!(show(2, OutcomeFilter::All).items.len(), 2);
        work.end(None);
        assert_eq!(unseen(&jobs), ["first"]);

        // Somebody who only looks for it has not shown it to anybody.
        let found = jobs.outcomes("first", 0, 2, OutcomeFilter::Problems);
        assert_eq!(found.unwrap().items.len(), 1);
        show(0, OutcomeFilter::All);
        assert_eq!(unseen(&jobs), ["first"]);
        assert_eq!(show(0, OutcomeFilter::Problems).items.len(), 1);
        assert_eq!(unseen(&jobs), [""; 0]);
    }

    /// Nobody can look at it any more, but somebody has to hear of it once.
    #[test]
    fn a_job_that_was_forgotten_before_anybody_has_seen_it_still_counts() {
        let jobs = RemoteJobs::default();
        for n in 0..=ENDED {
            leave(&jobs, &format!("job-{n}"), ItemStatus::Unknown, Timeout);
        }
        assert!(!has(&jobs, "job-0"));
        for id in unseen(&jobs) {
            jobs.show(&id, 0, 16, OutcomeFilter::All).unwrap();
        }
        jobs.close(false);
        assert!(jobs.has_unclear());
        jobs.keep_open();
        jobs.close(false);
        assert!(!jobs.has_unclear());
    }

    /// What was seen has to make room first.
    #[test]
    fn what_nobody_has_seen_yet_is_forgotten_last() {
        let jobs = RemoteJobs::default();
        leave(&jobs, "first", ItemStatus::Unknown, Timeout);
        leave(&jobs, "second", ItemStatus::Unknown, Timeout);
        jobs.show("second", 0, 16, OutcomeFilter::All).unwrap();
        for n in 2..=ENDED {
            leave(&jobs, &format!("job-{n}"), ItemStatus::Unknown, Timeout);
        }
        assert!(has(&jobs, "first") && !has(&jobs, "second"));
    }

    #[test]
    fn what_was_right_already_is_no_problem() {
        let jobs = RemoteJobs::default();
        let work = begin(&jobs, "first").unwrap();
        for reason in [DestinationExists, AlreadySo, NotAllKept, LinkSkipped] {
            let status = ItemStatus::Skipped;
            work.record(About::Item(0), status, Option::Some(reason));
        }
        work.end(None);
        let page = jobs.outcomes("first", 0, 16, OutcomeFilter::Problems);
        let reasons = page.unwrap().items.into_iter().map(|item| item.reason);
        let told = [NotAllKept, LinkSkipped].map(Option::Some);
        assert_eq!(reasons.collect::<Vec<_>>(), told);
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

    /// A job knows the names of everything, however little it has done.
    #[test]
    fn what_was_planned_takes_memory_too() {
        let jobs = RemoteJobs::default();
        let give_up = |id, items| begin_with(&jobs, id, items).unwrap().end(None);
        give_up("first", OUTCOMES / 2);
        give_up("second", OUTCOMES / 2);
        assert!(has(&jobs, "first"));
        give_up("third", 1);
        assert!(!has(&jobs, "first") && has(&jobs, "second"));
    }
}
