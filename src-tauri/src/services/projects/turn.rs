use super::ProjectError;
use std::{sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// How long a project call waits for the ones before it.
pub const TURN_WAIT: Duration = Duration::from_secs(5);

/// Lets one project call run at a time, in the order they came. A call that
/// comes while another runs waits for it, so choosing a second project while
/// the first is still being loaded does not fail.
pub struct ProjectTurn {
    calls: Arc<Semaphore>,
    wait: Duration,
}

impl Default for ProjectTurn {
    fn default() -> Self {
        Self::with_wait(TURN_WAIT)
    }
}

impl ProjectTurn {
    pub fn with_wait(wait: Duration) -> Self {
        Self {
            calls: Arc::new(Semaphore::new(1)),
            wait,
        }
    }

    /// The turn lasts until the permit is dropped. `busy` after too long a wait.
    pub async fn take(&self) -> Result<OwnedSemaphorePermit, ProjectError> {
        tokio::time::timeout(self.wait, self.calls.clone().acquire_owned())
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or(ProjectError { code: "busy" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_call_waits_for_the_one_before_it() {
        let turn = ProjectTurn::default();
        let first = turn.take().await.unwrap();
        let (second, ()) = tokio::join!(biased; turn.take(), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            drop(first);
        });
        assert!(second.is_ok());
    }

    #[tokio::test]
    async fn a_call_that_waited_too_long_is_busy() {
        let turn = ProjectTurn::with_wait(Duration::from_millis(20));
        let _first = turn.take().await.unwrap();
        assert_eq!(turn.take().await.unwrap_err().code, "busy");
    }
}
