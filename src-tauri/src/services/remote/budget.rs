//! How much goes on over a connection at once, for all plans and jobs together.
//! What is read for the screen takes no turn here: it only has these few in
//! front of it.
use super::{logins::Session, turns::Stop};
use crate::domain::Fault;
use std::{
    ops::RangeInclusive,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{
    select,
    sync::{OwnedSemaphorePermit, Semaphore},
    time::Instant,
};

/// How many files and folders jobs are about at once at most, and how many
/// pieces of files are on their way. A far server is as fast as with `sftp.exe`
/// when there are this many.
const AT_ONCE: usize = 64;
/// How many of those files are large ones, which are open for long.
const LARGE: usize = 8;

/// Lets so many through at once that each of them gets its answer soon. A server
/// that seems to say nothing is taken for gone.
pub(super) struct Gate {
    free: Arc<Semaphore>,
    at_once: Mutex<usize>,
    range: RangeInclusive<usize>,
    /// An answer that takes longer waits for too many others.
    soon: Duration,
}

impl Gate {
    pub(super) fn new(first: usize, range: RangeInclusive<usize>, soon: Duration) -> Self {
        Self {
            free: Arc::new(Semaphore::new(first)),
            at_once: Mutex::new(first),
            range,
            soon,
        }
    }

    pub(super) async fn enter(&self) -> Option<OwnedSemaphorePermit> {
        self.free.clone().acquire_owned().await.ok()
    }

    /// An answer has come after `time`. The next ones are one more or one fewer
    /// at once.
    pub(super) fn answered(&self, turn: Option<OwnedSemaphorePermit>, time: Duration) {
        let mut at_once = self.at_once.lock().unwrap_or_else(PoisonError::into_inner);
        if time < self.soon {
            if *at_once < *self.range.end() {
                *at_once += 1;
                self.free.add_permits(1);
            }
        } else if *at_once > *self.range.start()
            && let Some(turn) = turn
        {
            *at_once -= 1;
            turn.forget();
        }
    }

    async fn in_turn<T>(&self, answer: impl Future<Output = T>) -> T {
        let turn = self.enter().await;
        let began = Instant::now();
        let answer = answer.await;
        self.answered(turn, began.elapsed());
        answer
    }
}

pub(super) struct Budget {
    /// Folders on the screen are read over the same connection.
    is_shared: bool,
    /// Questions about single files and folders before a job.
    looks: Gate,
    /// Folders that are read before a job or for a search, and how many there can
    /// be.
    folders: Semaphore,
    folders_at_once: usize,
    /// Files and folders that jobs are about, and how many there can be.
    work: Arc<Semaphore>,
    at_once: usize,
    /// Large files, besides the others.
    large: Arc<Semaphore>,
    /// Pieces of files.
    pieces: Arc<Semaphore>,
}

impl Budget {
    /// The server has so many `handles` for open files and folders, also for
    /// those on the screen. A copy from it to itself needs two for each file.
    pub(super) fn new(is_shared: bool, handles: Option<u64>) -> Self {
        let within = |most: usize, parts: u64| {
            let part = handles.map_or(u64::MAX, |handles| handles / parts);
            usize::try_from(part).map_or(most, |part| part.clamp(1, most))
        };
        let (most, folders, looks, soon) = match is_shared {
            true => (AT_ONCE / 8, 4, 64, Duration::from_secs(1)),
            false => (AT_ONCE, 32, 256, Duration::from_secs(2)),
        };
        let (at_once, folders_at_once) = (within(most, 4), within(folders, 8));
        Self {
            is_shared,
            looks: Gate::new(8, 4..=looks, soon),
            folders: Semaphore::new(folders_at_once),
            folders_at_once,
            work: Arc::new(Semaphore::new(at_once)),
            at_once,
            large: Arc::new(Semaphore::new(within(LARGE, 8))),
            pieces: Arc::new(Semaphore::new(most)),
        }
    }

    pub(super) fn is_shared(&self) -> bool {
        self.is_shared
    }

    /// How many folders are read at once. Whoever asks for more keeps others
    /// waiting who only want to read one.
    pub(super) fn folders_at_once(&self) -> usize {
        self.folders_at_once
    }

    /// Asks something about one file or folder before a job.
    pub(super) async fn look<T>(&self, answer: impl Future<Output = T>) -> T {
        self.looks.in_turn(answer).await
    }

    /// Reads a folder before a job or for a search.
    pub(super) async fn read<T>(&self, names: impl Future<Output = T>) -> T {
        let _turn = self.folders.acquire().await;
        names.await
    }
}

/// Those of the servers of a job. Every job takes its turns in the same order,
/// so that no two of them wait for each other.
#[derive(Clone)]
pub(super) struct Budgets(Arc<[Arc<Budget>]>);

/// One of each server.
pub(super) type Turns = Vec<OwnedSemaphorePermit>;

impl Budgets {
    pub(super) fn of<'a>(sessions: impl Iterator<Item = &'a Arc<Session>>) -> Self {
        Self::new(sessions.map(|session| session.budget.clone()).collect())
    }

    fn new(mut all: Vec<Arc<Budget>>) -> Self {
        all.sort_by_key(Arc::as_ptr);
        Self(all.into())
    }

    pub(super) fn is_shared(&self) -> bool {
        self.0.iter().any(|budget| budget.is_shared)
    }

    /// How many files and folders a job can be about at once.
    pub(super) fn at_once(&self) -> usize {
        let at_once = self.0.iter().map(|budget| budget.at_once);
        at_once.min().unwrap_or(AT_ONCE)
    }

    /// How many pieces of files a job can have on their way at once.
    pub(super) fn pieces(&self) -> usize {
        match self.is_shared() {
            true => AT_ONCE / 8,
            false => AT_ONCE,
        }
    }

    /// For something with one file or folder.
    pub(super) async fn work(&self, stop: &Stop) -> Result<Turns, Fault> {
        self.turns(|budget| &budget.work, stop).await
    }

    /// For something with one large file.
    pub(super) async fn large(&self, stop: &Stop) -> Result<Turns, Fault> {
        self.turns(|budget| &budget.large, stop).await
    }

    /// For one piece of a file. Whoever has this does not wait for more.
    pub(super) async fn piece(&self, stop: &Stop) -> Result<Turns, Fault> {
        self.turns(|budget| &budget.pieces, stop).await
    }

    async fn turns(
        &self,
        which: fn(&Budget) -> &Arc<Semaphore>,
        stop: &Stop,
    ) -> Result<Turns, Fault> {
        let take = async {
            let mut turns = Vec::with_capacity(self.0.len());
            for budget in self.0.iter() {
                turns.extend(which(budget).clone().acquire_owned().await);
            }
            turns
        };
        select! {
            biased;
            fault = stop.comes() => Err(fault),
            turns = take => Ok(turns),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{sleep, timeout};

    #[tokio::test(start_paused = true)]
    async fn as_many_are_let_through_as_get_their_answers_soon() {
        let gate = Gate::new(4, 2..=6, Duration::from_secs(1));
        let at_once = || *gate.at_once.lock().unwrap();
        for (time, number, then) in [(100, 1, 5), (100, 9, 6), (1_500, 3, 3), (1_500, 9, 2)] {
            for _ in 0..number {
                gate.in_turn(sleep(Duration::from_millis(time))).await;
            }
            assert_eq!(at_once(), then, "{number} of {time} ms");
            assert_eq!(gate.free.available_permits(), then);
        }
    }

    /// Each of them would have a turn that the other one waits for.
    #[tokio::test(start_paused = true)]
    async fn jobs_in_both_directions_do_not_wait_for_each_other() {
        let [one, other] = [(); 2].map(|()| Arc::new(Budget::new(true, Some(4))));
        assert_eq!((one.at_once, other.at_once), (1, 1));
        let there = Budgets::new(vec![one.clone(), other.clone()]);
        let back = Budgets::new(vec![other, one]);
        let copy = async |budgets: Budgets| {
            for _ in 0..3 {
                let turns = budgets.work(&Stop::never()).await.unwrap();
                sleep(Duration::from_millis(1)).await;
                assert_eq!(turns.len(), 2);
            }
        };

        let both = async { tokio::join!(copy(there), copy(back)) };

        assert!(timeout(Duration::from_secs(1), both).await.is_ok());
    }

    #[test]
    fn a_server_with_few_handles_gets_less_to_do_at_once() {
        for (is_shared, handles, at_once, large, folders) in [
            (false, None, 64, 8, 32),
            (false, Some(1_019), 64, 8, 32),
            (false, Some(100), 25, 8, 12),
            (false, Some(24), 6, 3, 3),
            (false, Some(3), 1, 1, 1),
            (true, None, 8, 8, 4),
            (true, Some(24), 6, 3, 3),
        ] {
            let budget = Budget::new(is_shared, handles);
            assert_eq!(budget.at_once, at_once);
            assert_eq!(budget.work.available_permits(), at_once);
            assert_eq!(budget.large.available_permits(), large);
            assert_eq!(budget.folders.available_permits(), folders);
            assert_eq!(budget.folders_at_once(), folders);
            let all = 2 * (at_once + large) + folders;
            assert!(handles.is_none_or(|handles| handles < 8 || all < handles as usize));
        }
    }
}
