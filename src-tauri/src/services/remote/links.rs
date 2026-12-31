//! The connections that a job works over, and the many things it does at once.
use super::{
    QUICK_ANSWER, RemoteHub, TransferLink,
    logins::Session,
    sftp::{fault, is_about_all},
};
use crate::domain::{Fault, FaultCode, remote::ServerName};
use std::sync::Arc;
use tokio::{sync::watch, task::JoinSet, try_join};

/// How many requests of a job are on their way at once. Those that carry the
/// content of large files are counted by themselves.
const AT_ONCE: usize = 64;

/// The servers of a job. `None` stands for this PC, or for no other server.
#[derive(Clone)]
pub(super) struct Route {
    pub(super) from: Option<ServerName>,
    pub(super) to: Option<ServerName>,
}

impl Route {
    pub(super) fn only(server: &ServerName) -> Self {
        Self {
            from: None,
            to: Some(server.clone()),
        }
    }
}

type Link = (ServerName, Arc<TransferLink>);

/// The connections to these servers. Both can be the same.
pub(super) struct Links {
    from: Option<Link>,
    to: Option<Link>,
}

impl Links {
    /// Those that there are, as long as they have not ended without anybody
    /// having noticed it.
    pub(super) async fn to_work(hub: &RemoteHub, route: &Route) -> Result<Self, Fault> {
        let links = Self::open(hub, route).await?;
        let mut is_gone = false;
        for (server, link) in links.each() {
            let answer = link.session.sftp.realpath(".").await.map_err(fault);
            match answer.err().map(|fault| fault.code) {
                Some(FaultCode::RemoteDisconnected) => {
                    hub.lose(server, &link.session);
                    is_gone = true;
                }
                Some(FaultCode::Timeout) => {
                    links.lose(hub);
                    return Err(Fault::new(FaultCode::Timeout));
                }
                _ => {}
            }
        }
        match is_gone {
            true => Self::open(hub, route).await,
            false => Ok(links),
        }
    }

    async fn open(hub: &RemoteHub, route: &Route) -> Result<Self, Fault> {
        let open = async |server: &Option<ServerName>| -> Result<_, Fault> {
            let Some(server) = server else {
                return Ok(None);
            };
            let link = hub.transfer(server).await?;
            Ok(Some((server.clone(), Arc::new(link))))
        };
        if route.from == route.to {
            let link = open(&route.to).await?;
            return Ok(Self {
                from: link.clone(),
                to: link,
            });
        }
        let (from, to) = try_join!(open(&route.from), open(&route.to))?;
        Ok(Self { from, to })
    }

    pub(super) fn each(&self) -> impl Iterator<Item = (&ServerName, &Arc<TransferLink>)> {
        let is_other = |(server, _): &&Link| {
            let to = self.to.as_ref();
            to.is_none_or(|(other, _)| other != server)
        };
        let from = self.from.as_ref().filter(is_other);
        let links = from.into_iter().chain(&self.to);
        links.map(|(server, link)| (server, link))
    }

    fn session(link: &Option<Link>) -> Result<&Arc<Session>, Fault> {
        let link = link.as_ref().map(|(_, link)| &link.session);
        link.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))
    }

    pub(super) fn from(&self) -> Result<&Arc<Session>, Fault> {
        Self::session(&self.from)
    }

    pub(super) fn to(&self) -> Result<&Arc<Session>, Fault> {
        Self::session(&self.to)
    }

    pub(super) fn is_shared(&self) -> bool {
        self.each().any(|(_, link)| link.shared)
    }

    /// A server has open files for others too.
    fn at_once(&self) -> usize {
        let most = match self.is_shared() {
            true => AT_ONCE / 8,
            false => AT_ONCE,
        };
        let limits = self.each().map(|(_, link)| link.session.limits);
        let limits = limits.filter_map(|limits| limits.open_handles);
        let limits = limits.map(|most| usize::try_from(most / 4).unwrap_or(usize::MAX));
        limits.min().map_or(most, |limit| limit.clamp(1, most))
    }

    /// The servers do not answer any more. What waits for them fails.
    pub(super) fn lose(&self, hub: &RemoteHub) {
        for (server, link) in self.each() {
            hub.lose(server, &link.session);
        }
    }
}

/// Does many things at once for a job.
pub(super) struct Crew<T> {
    hub: RemoteHub,
    pub(super) links: Links,
    /// Becomes true when nobody wants the job any more.
    stopped: watch::Receiver<bool>,
    at_once: usize,
    tasks: JoinSet<T>,
    /// Why nothing goes on.
    failure: Option<Fault>,
}

impl<T: Send + 'static> Crew<T> {
    pub(super) fn new(hub: &RemoteHub, links: Links, stopped: watch::Receiver<bool>) -> Self {
        Self {
            hub: hub.clone(),
            at_once: links.at_once(),
            links,
            stopped,
            tasks: JoinSet::new(),
            failure: None,
        }
    }

    pub(super) fn goes_on(&self) -> bool {
        self.failure.is_none() && !*self.stopped.borrow()
    }

    /// Whether something new may begin beside `others`, which do not count.
    pub(super) fn has_room(&self, others: usize) -> bool {
        self.goes_on() && self.tasks.len() < self.at_once + others
    }

    pub(super) fn begin(&mut self, task: impl Future<Output = T> + Send + 'static) {
        self.tasks.spawn(task);
    }

    /// The next thing that is done, or `None` after all of them. What has begun
    /// is never dropped, but when nothing goes on any more it is not waited for
    /// a server that says nothing.
    pub(super) async fn next(&mut self) -> Option<T> {
        loop {
            let next = if self.goes_on() {
                tokio::select! {
                    next = self.tasks.join_next() => next,
                    _ = self.stopped.wait_for(|stop| *stop) => continue,
                }
            } else {
                let session = self.links.to().or(self.links.from()).ok()?;
                let next = self.tasks.join_next();
                match session.unless_silent(2 * QUICK_ANSWER, next).await {
                    Some(next) => next,
                    None => {
                        self.links.lose(&self.hub);
                        self.tasks.join_next().await
                    }
                }
            };
            match next? {
                Ok(done) => return Some(done),
                Err(_) => {
                    let failure = Fault::new(FaultCode::IoError);
                    self.failure.get_or_insert(failure);
                }
            }
        }
    }

    /// Something has not worked. Nothing goes on when it is about more than that.
    pub(super) fn failed(&mut self, fault: &Fault) {
        if fault.code == FaultCode::Timeout {
            // The others would wait as long.
            self.links.lose(&self.hub);
        }
        if is_about_all(fault) {
            self.failure.get_or_insert_with(|| fault.clone());
        }
    }

    pub(super) fn end(self) -> Result<(), Fault> {
        self.failure.map_or(Ok(()), Err)
    }
}
