use crate::domain::{Fault, FaultCode};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};

/// Launches that may wait behind the one running native dispatch.
pub(super) const MAX_QUEUED_LAUNCHES: usize = 4;

pub(super) struct NativeLauncher {
    permit: Arc<Semaphore>,
    waiting: AtomicUsize,
    queue_wait: Duration,
}

impl Default for NativeLauncher {
    fn default() -> Self {
        Self::new(Duration::from_secs(3))
    }
}

/// Holds one place in the launch queue until the waiter leaves, however it leaves.
struct QueuePlace<'a>(&'a AtomicUsize);

impl Drop for QueuePlace<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl NativeLauncher {
    pub(super) fn new(queue_wait: Duration) -> Self {
        Self {
            permit: Arc::new(Semaphore::new(1)),
            waiting: AtomicUsize::new(0),
            queue_wait,
        }
    }

    async fn admit(&self) -> Result<OwnedSemaphorePermit, Fault> {
        if let Ok(permit) = self.permit.clone().try_acquire_owned() {
            return Ok(permit);
        }
        self.waiting
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |waiting| {
                (waiting < MAX_QUEUED_LAUNCHES).then_some(waiting + 1)
            })
            .map_err(|_| Fault::new(FaultCode::Busy))?;
        let _place = QueuePlace(&self.waiting);
        match tokio::time::timeout(self.queue_wait, self.permit.clone().acquire_owned()).await {
            Ok(Ok(permit)) => Ok(permit),
            Ok(Err(_)) | Err(_) => Err(Fault::new(FaultCode::Busy)),
        }
    }

    /// Runs `job` once the launch leaves the queue. The job receives that moment:
    /// the activation deadline counts from it, never from the time spent queued.
    pub(super) async fn run<T, F>(&self, deadline: Duration, job: F) -> Result<T, Fault>
    where
        T: Send + 'static,
        F: FnOnce(Instant) -> Result<T, Fault> + Send + 'static,
    {
        let permit = self.admit().await?;
        let admitted = Instant::now();
        let (sender, receiver) = oneshot::channel();
        std::thread::Builder::new()
            .name("native-open".into())
            .spawn(move || {
                // An IPC timeout does not cancel native execution. The dedicated
                // thread retains this permit until completion, bounding stuck calls to one.
                let result = job(admitted);
                drop(permit);
                let _ = sender.send(result);
            })
            .map_err(|_| Fault::new(FaultCode::ResourceLimit))?;
        tokio::time::timeout(deadline, receiver)
            .await
            .map_err(|_| Fault::new(FaultCode::Timeout))?
            .map_err(|_| Fault::new(FaultCode::IoError))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn timeout_keeps_native_capacity_busy_until_dispatch_really_finishes() {
        let launcher = Arc::new(NativeLauncher::new(Duration::from_millis(20)));
        let pending_launcher = launcher.clone();
        let (entered, started) = oneshot::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let pending = tokio::spawn(async move {
            pending_launcher
                .run(Duration::from_millis(80), move |_| {
                    let _ = entered.send(());
                    blocked.recv().map_err(|_| Fault::new(FaultCode::IoError))?;
                    Ok(())
                })
                .await
        });
        started.await.unwrap();
        let result = pending.await.unwrap();
        let retry = launcher.run(Duration::from_millis(10), |_| Ok(())).await;
        release.send(()).unwrap();
        assert_eq!(result.unwrap_err().code, FaultCode::Timeout);
        assert_eq!(retry.unwrap_err().code, FaultCode::Busy);
        tokio::time::timeout(Duration::from_secs(1), async {
            while launcher.permit.available_permits() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(
            launcher
                .run(Duration::from_secs(1), |_| Ok(()))
                .await
                .is_ok()
        );
    }

    type Release = std::sync::mpsc::Sender<()>;

    /// Starts a job that holds the only permit until the returned sender fires.
    async fn hold(
        launcher: &Arc<NativeLauncher>,
    ) -> (Release, tokio::task::JoinHandle<Result<(), Fault>>) {
        let held = launcher.clone();
        let (entered, started) = oneshot::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let pending = tokio::spawn(async move {
            held.run(Duration::from_secs(30), move |_| {
                let _ = entered.send(());
                blocked.recv().map_err(|_| Fault::new(FaultCode::IoError))
            })
            .await
        });
        started.await.unwrap();
        (release, pending)
    }

    async fn waiters_reach(launcher: &NativeLauncher, count: usize) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while launcher.waiting.load(Ordering::Acquire) != count {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    fn queue(
        launcher: &Arc<NativeLauncher>,
        value: usize,
    ) -> tokio::task::JoinHandle<Result<usize, Fault>> {
        let queued = launcher.clone();
        tokio::spawn(async move {
            queued
                .run(Duration::from_secs(30), move |_| Ok(value))
                .await
        })
    }

    #[tokio::test]
    async fn queued_launch_runs_after_the_first_finishes() {
        let launcher = Arc::new(NativeLauncher::new(Duration::from_secs(30)));
        let (release, first) = hold(&launcher).await;
        let second = queue(&launcher, 2);
        waiters_reach(&launcher, 1).await;
        assert!(!second.is_finished());
        release.send(()).unwrap();
        assert!(first.await.unwrap().is_ok());
        assert_eq!(second.await.unwrap().unwrap(), 2);
        assert_eq!(launcher.waiting.load(Ordering::Acquire), 0);
    }

    #[tokio::test]
    async fn queue_rejects_beyond_four_waiters() {
        let launcher = Arc::new(NativeLauncher::new(Duration::from_secs(30)));
        let (release, first) = hold(&launcher).await;
        let queued: Vec<_> = (0..MAX_QUEUED_LAUNCHES)
            .map(|value| queue(&launcher, value))
            .collect();
        waiters_reach(&launcher, MAX_QUEUED_LAUNCHES).await;
        // The queue wait is 30 seconds, so only an immediate rejection fits in one.
        let sixth = tokio::time::timeout(
            Duration::from_secs(1),
            launcher.run(Duration::from_secs(30), |_| Ok(99)),
        )
        .await
        .expect("a full queue answers at once");
        assert_eq!(sixth.unwrap_err().code, FaultCode::Busy);
        assert_eq!(
            launcher.waiting.load(Ordering::Acquire),
            MAX_QUEUED_LAUNCHES
        );
        release.send(()).unwrap();
        assert!(first.await.unwrap().is_ok());
        for (value, waiter) in queued.into_iter().enumerate() {
            assert_eq!(waiter.await.unwrap().unwrap(), value);
        }
    }

    #[tokio::test]
    async fn queued_launch_gives_up_with_busy_after_queue_wait() {
        let launcher = Arc::new(NativeLauncher::new(Duration::from_millis(20)));
        let (release, first) = hold(&launcher).await;
        let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed = ran.clone();
        let queued = launcher
            .run(Duration::from_secs(30), move |_| {
                observed.store(true, Ordering::Release);
                Ok(())
            })
            .await;
        assert_eq!(queued.unwrap_err().code, FaultCode::Busy);
        assert_eq!(launcher.waiting.load(Ordering::Acquire), 0);
        release.send(()).unwrap();
        assert!(first.await.unwrap().is_ok());
        assert!(!ran.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn queued_launch_gets_its_full_deadline_once_it_leaves_the_queue() {
        let launcher = Arc::new(NativeLauncher::new(Duration::from_secs(30)));
        let (release, first) = hold(&launcher).await;
        let deadline = Duration::from_millis(50);
        let queued = launcher.clone();
        let second = tokio::spawn(async move {
            queued
                .run(deadline, move |admitted| {
                    if admitted.elapsed() >= deadline {
                        return Err(Fault::new(FaultCode::Timeout));
                    }
                    Ok(())
                })
                .await
        });
        waiters_reach(&launcher, 1).await;
        tokio::time::sleep(deadline * 2).await;
        release.send(()).unwrap();
        assert!(first.await.unwrap().is_ok());
        assert!(second.await.unwrap().is_ok());
    }
}
