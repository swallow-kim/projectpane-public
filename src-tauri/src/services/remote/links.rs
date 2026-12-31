//! The connections that a job works over, and the many things it does at once.
use super::{
    Awaited, RemoteHub, TransferLink, is,
    logins::Session,
    sftp::{fault, is_about_all},
    turns::Stop,
};
use crate::domain::{Fault, FaultCode, remote::ServerName};
use std::{sync::Arc, time::Duration};
use tokio::{task::JoinSet, time::Instant, try_join};

/// How many files and folders a job is about at once at most.
const AT_ONCE: usize = 64;
/// As many before the first of them tells how fast the server is.
const AT_FIRST: usize = 4;
/// What begins together should be done after this time. A server that does one
/// thing after the other would need so long for some of it otherwise that it is
/// taken for gone.
const SOON: Duration = Duration::from_secs(10);

/// The servers of a job. `None` stands for this PC, or for no other server.
#[derive(Clone)]
pub(super) struct Route {
    pub(super) from: Option<Host>,
    pub(super) to: Option<Host>,
}

/// A server of the list. Somebody can give its name to another one before a job
/// begins, or while it goes on.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Host {
    pub(super) name: ServerName,
    /// Who logs in where, once there was a connection for this job.
    address: Option<String>,
}

impl Host {
    pub(super) fn new(name: &ServerName) -> Self {
        Self {
            name: name.clone(),
            address: None,
        }
    }
}

impl Route {
    pub(super) fn only(host: Host) -> Self {
        Self {
            from: None,
            to: Some(host),
        }
    }
}

/// The connections to these servers. Both can be the same.
pub(super) struct Links {
    /// Each server once.
    each: Vec<(ServerName, TransferLink)>,
    /// Their places in that.
    from: Option<usize>,
    to: Option<usize>,
}

impl Links {
    /// Those that there are, as long as they have not ended without anybody
    /// having noticed it.
    pub(super) async fn to_work(hub: &RemoteHub, route: &Route) -> Result<Self, Fault> {
        let mut links = Self::open(hub, route).await?;
        let sessions = links.each.iter().map(|(_, link)| link.session.clone());
        let sessions: Vec<_> = sessions.collect();
        let ask = async {
            let mut gone = Vec::new();
            for session in &sessions {
                let answer = session.sftp.realpath(".").await.map_err(fault);
                match answer.err().map(|fault| fault.code) {
                    Some(FaultCode::Timeout) => return Err(Fault::new(FaultCode::Timeout)),
                    code => gone.push(code == Some(FaultCode::RemoteDisconnected)),
                }
            }
            Ok(gone)
        };
        let gone = links.answer(hub, ask).await?;
        if !gone.contains(&true) {
            return Ok(links);
        }
        for ((server, link), is_gone) in links.each.iter().zip(gone) {
            if is_gone {
                hub.lose(server, &link.session);
            }
        }
        Self::open(hub, route).await
    }

    /// The same servers, with the addresses that these connections are to.
    /// Others are refused after this.
    pub(super) fn route(&self) -> Route {
        let host = |place: Option<usize>| {
            let (name, link) = place.and_then(|place| self.each.get(place))?;
            Some(Host {
                name: name.clone(),
                address: Some(link.session.address.clone()),
            })
        };
        Route {
            from: host(self.from),
            to: host(self.to),
        }
    }

    async fn open(hub: &RemoteHub, route: &Route) -> Result<Self, Fault> {
        let open = async |host: &Option<Host>| -> Result<_, Fault> {
            let Some(Host { name, address }) = host else {
                return Ok(None);
            };
            let link = hub.transfer(name).await?;
            let is_other = |address: &String| *address != link.session.address;
            if address.as_ref().is_some_and(is_other) {
                return Err(Fault::new(FaultCode::ServerChanged));
            }
            Ok(Some((name.clone(), link)))
        };
        if route.from == route.to {
            let link = open(&route.to).await?;
            let place = link.as_ref().map(|_| 0);
            return Ok(Self {
                each: link.into_iter().collect(),
                from: place,
                to: place,
            });
        }
        let (from, to) = try_join!(open(&route.from), open(&route.to))?;
        Ok(Self {
            from: from.as_ref().map(|_| 0),
            to: to.as_ref().map(|_| from.iter().len()),
            each: from.into_iter().chain(to).collect(),
        })
    }

    /// Waits for something that is asked before a job. It can be given up at any
    /// time.
    pub(super) async fn answer<T>(
        &mut self,
        hub: &RemoteHub,
        asked: impl Future<Output = Result<T, Fault>>,
    ) -> Result<T, Fault> {
        let links = self.each.iter();
        let awaited = links.map(|(server, link)| Awaited::new(hub, server, &link.session));
        let awaited: Vec<_> = awaited.collect();
        let answer = asked.await;
        awaited.into_iter().for_each(Awaited::has_come);
        if is(&answer, FaultCode::Timeout) {
            self.leave();
        }
        answer
    }

    fn session(&self, place: Option<usize>) -> Result<&Arc<Session>, Fault> {
        let link = place.and_then(|place| self.each.get(place));
        let session = link.map(|(_, link)| &link.session);
        session.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))
    }

    pub(super) fn from(&self) -> Result<&Arc<Session>, Fault> {
        self.session(self.from)
    }

    pub(super) fn to(&self) -> Result<&Arc<Session>, Fault> {
        self.session(self.to)
    }

    pub(super) fn is_shared(&self) -> bool {
        self.each.iter().any(|(_, link)| link.shared)
    }

    /// A server has open files for others too.
    fn at_once(&self) -> usize {
        let most = match self.is_shared() {
            true => AT_ONCE / 8,
            false => AT_ONCE,
        };
        let limits = self.each.iter().map(|(_, link)| link.session.limits);
        let limits = limits.filter_map(|limits| limits.open_handles);
        let limits = limits.map(|most| usize::try_from(most / 4).unwrap_or(usize::MAX));
        limits.min().map_or(most, |limit| limit.clamp(1, most))
    }

    /// Nobody waits any more for what goes on there.
    pub(super) fn leave(&mut self) {
        for (_, link) in &mut self.each {
            link.leave();
        }
    }
}

/// A server can be quick with one kind of work and need seconds for another.
#[derive(Clone, Copy)]
pub(super) enum Work {
    /// It only tells something.
    Look,
    Change,
    /// To remove a large file. Some disks have to go through all of it.
    Remove,
}

/// Does many things at once for a job.
pub(super) struct Crew<T> {
    pub(super) links: Links,
    stop: Stop,
    /// For each kind of work.
    at_once: [usize; 3],
    most: usize,
    /// How many have begun and are not done.
    under_way: usize,
    tasks: JoinSet<(Option<Took>, T)>,
    /// Why nothing goes on.
    failure: Option<Fault>,
}

/// How long some work has taken.
struct Took {
    work: Work,
    /// Its place among those that were under way when it began.
    place: usize,
    time: Duration,
}

impl<T: Send + 'static> Crew<T> {
    pub(super) fn new(links: Links, stop: Stop) -> Self {
        let most = links.at_once();
        Self {
            links,
            stop,
            at_once: [AT_FIRST.min(most); 3],
            most,
            under_way: 0,
            tasks: JoinSet::new(),
            failure: None,
        }
    }

    pub(super) fn goes_on(&self) -> bool {
        self.failure.is_none() && !self.stop.has_come()
    }

    /// Whether something has only failed because nobody wants the job any more.
    /// The connection can have ended for that too.
    pub(super) fn is_given_up(&self, fault: &Fault) -> bool {
        fault.code == FaultCode::Cancelled || (self.stop.has_come() && is_about_all(fault))
    }

    /// How much of this work may be under way now.
    pub(super) fn at_once(&self, work: Work) -> usize {
        self.at_once[work as usize]
    }

    pub(super) fn has_room(&self, work: Work) -> bool {
        self.goes_on() && self.under_way < self.at_once(work)
    }

    pub(super) fn begin(&mut self, work: Work, task: impl Future<Output = T> + Send + 'static) {
        self.under_way += 1;
        let (place, start) = (self.under_way, Instant::now());
        self.tasks.spawn(async move {
            let done = task.await;
            let time = start.elapsed();
            (Some(Took { work, place, time }), done)
        });
    }

    /// Begins something that says nothing about how fast the server is. It is
    /// not counted.
    pub(super) fn begin_beside(&mut self, task: impl Future<Output = T> + Send + 'static) {
        self.tasks.spawn(async move { (None, task.await) });
    }

    /// As many are under way as are done soon if the server does one after the
    /// other. The time of those that do several at once is shorter.
    fn keep_pace(&mut self, took: &Took) {
        let fit = took.place as f64 * SOON.as_secs_f64() / took.time.as_secs_f64();
        let fit = (fit as usize).clamp(1, self.most);
        let at_once = &mut self.at_once[took.work as usize];
        *at_once = match took.time < SOON {
            true => fit.max(*at_once),
            false => fit,
        };
    }

    /// The next thing that is done, or `None` after all of them. What has begun
    /// is never dropped, but it fails soon when nothing goes on any more and the
    /// server says nothing.
    pub(super) async fn next(&mut self) -> Option<T> {
        loop {
            let next = if self.goes_on() {
                tokio::select! {
                    next = self.tasks.join_next() => next,
                    _ = self.stop.comes() => continue,
                }
            } else {
                self.links.leave();
                self.tasks.join_next().await
            };
            match next? {
                Ok((took, done)) => {
                    if let Some(took) = took {
                        self.under_way -= 1;
                        self.keep_pace(&took);
                    }
                    return Some(done);
                }
                Err(_) => {
                    let failure = Fault::new(FaultCode::IoError);
                    self.failure.get_or_insert(failure);
                }
            }
        }
    }

    /// Something has not worked. Nothing goes on when it is about more than that.
    pub(super) fn failed(&mut self, fault: &Fault) {
        if is_about_all(fault) {
            self.failure.get_or_insert_with(|| fault.clone());
        }
    }

    /// Nothing is under way any more, and nobody needs the connections.
    pub(super) fn end(&mut self) -> Result<(), Fault> {
        self.links.each.clear();
        self.failure.clone().map_or(Ok(()), Err)
    }
}
