//! When something on a server may be changed: as long as its job is wanted, and
//! while nobody else in this app is at it.
use super::{logins::Session, paths::ServerPath, replace::RemoteStamp, scan::folded};
use crate::domain::{Fault, FaultCode};
use std::{
    collections::HashSet,
    future::pending,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::{
    select,
    sync::{Notify, watch},
};

/// Tells whoever does a job that nobody wants it any more. It is asked right
/// before every request that changes something.
#[derive(Clone)]
pub struct Stop(Option<watch::Receiver<bool>>);

impl Stop {
    /// It comes when that becomes true, or when whoever could say it is gone.
    pub(super) fn when(stopped: watch::Receiver<bool>) -> Self {
        Self(Some(stopped))
    }

    /// For what is no job.
    pub(super) fn never() -> Self {
        Self(None)
    }

    pub(super) fn has_come(&self) -> bool {
        let stopped = self.0.as_ref();
        stopped.is_some_and(|stopped| *stopped.borrow() || stopped.has_changed().is_err())
    }

    pub fn check(&self) -> Result<(), Fault> {
        match self.has_come() {
            true => Err(Fault::new(FaultCode::Cancelled)),
            false => Ok(()),
        }
    }

    /// Resolves when it comes.
    pub(super) async fn comes(&self) -> Fault {
        match self.0.clone() {
            Some(mut stopped) => {
                let _ = stopped.wait_for(|stop| *stop).await;
            }
            None => pending().await,
        }
        Fault::new(FaultCode::Cancelled)
    }

    /// Only for what changes nothing, as it is dropped when this comes.
    pub(super) async fn unless_it_comes<T>(
        &self,
        answer: impl Future<Output = Result<T, Fault>>,
    ) -> Result<T, Fault> {
        select! {
            biased;
            fault = self.comes() => Err(fault),
            answer = answer => answer,
        }
    }
}

/// What only one thing at a time can be about.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Key {
    /// What is at a path. One server can be in the list under several names, so
    /// it does not count which server it is on.
    Path(Vec<u8>),
    /// All files of a machine that are written where they are. Nobody tells which
    /// names are those of one file, or that two paths lead to one.
    InPlace(String),
    /// A file of a machine that looks like this.
    File(String, RemoteStamp),
}

impl Key {
    pub(super) fn path(path: &ServerPath) -> Self {
        // Not every server says that it takes upper and lower case for the same.
        Self::Path(folded(path.trimmed(), true))
    }

    pub(super) fn in_place(server: &Session) -> Self {
        Self::InPlace(server.machine.clone())
    }

    /// Each can be any other one when the server does not tell all of this.
    pub(super) fn file(server: &Session, stamp: RemoteStamp) -> Self {
        let is_told = stamp.size.is_some() && stamp.mtime.is_some();
        let stamp = if is_told {
            stamp
        } else {
            RemoteStamp::default()
        };
        Self::File(server.machine.clone(), stamp)
    }
}

/// What is just being changed by somebody.
#[derive(Default)]
pub(super) struct Turns {
    taken: Mutex<HashSet<Key>>,
    given_back: Notify,
}

/// Nobody else in this app changes any of these as long as this lives.
pub(super) struct Turn {
    turns: Arc<Turns>,
    keys: HashSet<Key>,
}

impl Turns {
    fn taken(&self) -> MutexGuard<'_, HashSet<Key>> {
        self.taken.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until all of them are free, and gets none before that. Whoever has
    /// one for a path never waits for more, so nobody waits in a circle.
    pub(super) async fn take<const N: usize>(
        self: &Arc<Self>,
        keys: [Key; N],
        stop: &Stop,
    ) -> Result<Turn, Fault> {
        let keys = HashSet::from(keys);
        loop {
            // It hears of all that come from now on.
            let given_back = self.given_back.notified();
            let is_free = {
                let mut taken = self.taken();
                let is_free = taken.is_disjoint(&keys);
                if is_free {
                    taken.extend(keys.iter().cloned());
                }
                is_free
            };
            if is_free {
                let turns = self.clone();
                return Ok(Turn { turns, keys });
            }
            select! {
                () = given_back => {}
                fault = stop.comes() => return Err(fault),
            }
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.turns.taken().retain(|key| !self.keys.contains(key));
        self.turns.given_back.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh_sftp::protocol::{File, Name};
    use std::time::Duration;
    use tokio::{join, time::timeout};

    fn at(path: &str) -> Key {
        let files = vec![File::dummy(path)];
        Key::path(&ServerPath::told(Name { id: 0, files }).unwrap())
    }

    #[tokio::test(start_paused = true)]
    async fn only_one_at_a_time_is_at_a_path() {
        let (turns, never) = (Arc::<Turns>::default(), Stop::never());
        let first = turns.take([at("/srv/a")], &never).await.unwrap();
        let _other = turns.take([at("/srv/b")], &never).await.unwrap();

        let path = at("/srv/A");
        let second = turns.take([path.clone()], &never);
        tokio::pin!(second);
        let wait = Duration::from_secs(60);
        assert!(timeout(wait, &mut second).await.is_err());
        drop(first);
        let second = timeout(wait, second).await.unwrap().unwrap();

        // All that wait get it, one after the other.
        let next = || async { drop(turns.take([path.clone()], &never).await) };
        let all = async { join!(next(), next(), next(), async { drop(second) }) };
        assert!(timeout(wait, all).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn whoever_needs_two_paths_keeps_nobody_away_from_one_while_it_waits() {
        let (turns, never) = (Arc::<Turns>::default(), Stop::never());
        let (a, b) = (at("/a"), at("/b"));
        let first = turns.take([a.clone()], &never).await.unwrap();
        let both = turns.take([b.clone(), a.clone()], &never);
        tokio::pin!(both);
        let wait = Duration::from_secs(60);
        assert!(timeout(wait, &mut both).await.is_err());

        // It would wait for this one, which would wait for it.
        let other = timeout(wait, turns.take([b.clone()], &never))
            .await
            .unwrap();
        drop(first);
        assert!(timeout(wait, &mut both).await.is_err());
        drop(other);

        let both = timeout(wait, both).await.unwrap().unwrap();
        for path in [a.clone(), b] {
            assert!(timeout(wait, turns.take([path], &never)).await.is_err());
        }
        drop(both);
        // A name that only changes in its case is one path.
        assert!(turns.take([a, at("/A")], &never).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn nobody_waits_for_a_turn_after_a_cancel() {
        let turns = Arc::<Turns>::default();
        let _first = turns.take([at("/a")], &Stop::never()).await.unwrap();
        let (cancel, stopped) = watch::channel(false);
        let (stop, path) = (Stop::when(stopped), at("/a"));
        let cancel = async { cancel.send_replace(true) };

        let (second, _) = join!(turns.take([path], &stop), cancel);

        assert_eq!(second.err(), Some(Fault::new(FaultCode::Cancelled)));
        assert!(stop.has_come() && !Stop::never().has_come());
    }

    #[test]
    fn it_has_come_when_nobody_is_left_to_say_so() {
        let (cancel, stopped) = watch::channel(false);
        let stop = Stop::when(stopped);
        assert!(stop.check().is_ok());
        drop(cancel);
        assert!(stop.check().is_err());
    }
}
