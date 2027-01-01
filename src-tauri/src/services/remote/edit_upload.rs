//! What the editing of a file asks its server: what is there now, to send it, and
//! to take another one for it.
use super::{
    RemoteHub,
    changes::{Left, WriteError},
    edit_copies::Files,
    fetch::fetch,
    files::Flow,
    links::{Host, Links, Route},
    logins::Session,
    names::{Nameless, Ours},
    paths::ServerPath,
    replace::{Put, RemoteStamp, put},
    scan::{Leads, RealFolder, There, folded, there_at},
    sftp::fault,
    source::Source,
    transfer::{CLEAN_UP, look_after},
    turns::{Key, Stop, Turn},
    watched::changed,
};
use crate::{
    domain::{Fault, FaultCode, remote::RemotePath},
    persistence::edits::Digest,
};
use sha2::{Digest as _, Sha256};
use std::{collections::HashMap, sync::Arc};
use tokio::time::timeout;

/// More than this is not opened by a double click.
pub(super) const MOST: u64 = 100 << 20;
/// How often a file is fetched again that changes all the time.
const TRIES: usize = 3;

/// The files on a server that are not whole and could not be removed yet.
pub(super) type Parts = HashMap<ServerPath, Nameless>;

/// The connection for one download or upload.
pub(super) struct Line {
    hub: RemoteHub,
    host: Host,
    links: Links,
    flow: Arc<Flow>,
}

/// A file on a server as it is now.
pub(super) struct Target {
    /// The one that it is in.
    folder: RealFolder,
    path: ServerPath,
    there: There,
    /// It is another one for every file, also when a folder or a link leads
    /// somewhere else by now.
    pub(super) place: Digest,
}

/// What has become of an upload.
pub(super) enum Outcome {
    /// It looks like this on the server.
    Arrived(RemoteStamp),
    /// What was there is as it was.
    Same(Fault),
    /// Some of it can be in the file that was there.
    Partly,
    /// Nobody can tell.
    Unclear,
}

impl Target {
    /// Of the file that is there.
    pub(super) fn stamp(&self) -> Option<RemoteStamp> {
        match self.there {
            There::File(stamp, _) => Some(stamp),
            _ => None,
        }
    }

    pub(super) fn is_free(&self) -> bool {
        self.there == There::Nothing
    }

    /// Whether there is something that is no file.
    pub(super) fn is_blocked(&self) -> bool {
        !matches!(self.there, There::Nothing | There::File(..))
    }

    /// Whether this is not what was there at the other look.
    pub(super) fn is_another(&self, before: &Self) -> bool {
        self.place != before.place || self.there != before.there
    }

    /// Only one thing at a time may be about this file at `address`, by whichever
    /// way it comes there.
    pub(super) fn key(&self, address: &str) -> Key {
        Key::Path([address.as_bytes(), &[0], &self.place.0].concat())
    }
}

impl Line {
    /// Nobody is asked anything for it.
    pub(super) async fn to(hub: &RemoteHub, host: Host, stop: Stop) -> Result<Self, Fault> {
        let route = Route::only(host);
        let links = stop.unless_it_comes(Links::to_work(hub, &route)).await?;
        let host = links.route().to;
        let mut flow = Flow::new(links.budgets(), stop);
        flow.most = MOST;
        Ok(Self {
            hub: hub.clone(),
            host: host.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?,
            flow: Arc::new(flow),
            links,
        })
    }

    /// Who logs in where.
    pub(super) fn address(&self) -> Result<String, Fault> {
        Ok(self.links.to()?.address.clone())
    }

    /// How much of a file one request writes.
    pub(super) fn piece(&self) -> Result<u64, Fault> {
        Ok(self.links.to()?.piece())
    }

    /// What is at `path` now. Fails when its folder is not there.
    pub(super) async fn look(&mut self, path: &RemotePath) -> Result<Target, Fault> {
        let session = self.links.to()?.clone();
        let look = self.links.answer(&self.hub, look(&session, path));
        self.flow.stop().unless_it_comes(look).await
    }

    /// Why what is there cannot be fetched.
    pub(super) async fn refusal(&mut self, target: &Target) -> Option<Fault> {
        let code = match &target.there {
            There::File(stamp, _) if stamp.size.is_some_and(|size| size > MOST) => {
                FaultCode::TooLargeToEdit
            }
            There::File(..) => return None,
            There::Nothing => FaultCode::NotFound,
            There::Folder(_) | There::Link(_) => FaultCode::InvalidRequest,
            There::Other => {
                let session = self.links.to().ok()?.clone();
                let about = async { session.sftp.stat(&target.path).await.map_err(fault) };
                let about = self.links.answer(&self.hub, about);
                match self.flow.stop().unless_it_comes(about).await {
                    Ok(_) => FaultCode::SpecialFile,
                    Err(fault) => fault.code,
                }
            }
        };
        Some(Fault::new(code))
    }

    /// Puts what is at `path` beside the copy of an edit. Tells what was there
    /// before and after that. When it `may_grow`, as logs do all the time, this
    /// can be how it began.
    pub(super) async fn fetch(
        &mut self,
        path: &RemotePath,
        files: &Files,
        may_grow: bool,
    ) -> Result<Target, Fault> {
        for more in (0..TRIES).rev() {
            let target = self.look(path).await?;
            if let Some(refusal) = self.refusal(&target).await {
                return Err(refusal);
            }
            let is_whole = self.read(&target, files).await?;
            // It belongs to what was seen only if that is there still.
            if (is_whole && !self.look(path).await?.is_another(&target))
                || (may_grow && more == 0 && !is_whole)
            {
                return Ok(target);
            }
        }
        Err(changed())
    }

    /// The same without another look, for whoever has one after this. `false`
    /// when more has come to its end meanwhile.
    pub(super) async fn read(&mut self, target: &Target, files: &Files) -> Result<bool, Fault> {
        let source = Source::Server {
            session: self.links.to()?.clone(),
            path: target.path.clone(),
            size: target.stamp().and_then(|stamp| stamp.size),
            mode: None,
            place: None,
        };
        let place = files.run(Files::place).await?;
        let fetched = fetch(&self.flow, &source, place, &files.theirs()).await;
        let note = fetched.inspect_err(|fault| self.leave_after(fault))?;
        Ok(note != Some(FaultCode::SourceGrew))
    }

    /// Waits until nobody else writes into a file that is there.
    pub(super) async fn alone(&self) -> Result<Turn, Fault> {
        let session = self.links.to()?;
        let keys = [Key::in_place(session)];
        session.turns.take(keys, self.flow.stop()).await
    }

    /// Puts what is in `source` into the place of `target`. Whoever writes it
    /// into the file that is there has to be `alone`.
    pub(super) async fn put(
        &mut self,
        target: &Target,
        source: &Source,
        in_place: bool,
    ) -> Result<Put, WriteError> {
        let (flow, session) = (&self.flow, self.links.to()?);
        let place = Arc::new(target.folder.watched());
        let (path, there) = (&target.path, &target.there);
        put(flow, source, session, path, &place, there, in_place).await
    }

    /// Finds out what has become of an upload that has broken, and removes what
    /// is left of it. It takes a new connection if that needs nobody.
    pub(super) async fn look_after(&mut self, WriteError { fault, left }: WriteError) -> Outcome {
        self.leave_after(&fault);
        let mut has_worked = None;
        let unheard = match &left {
            Left::Unclear(Some(unheard)) => Some(&**unheard),
            _ => None,
        };
        if !self.flow.parts().is_empty() {
            let files = unheard.map(|unheard| (unheard, &mut has_worked));
            let (hub, host) = (&self.hub, self.host.clone());
            let look = look_after(hub, host, &self.flow, files.into_iter());
            let _ = timeout(CLEAN_UP, look).await;
        }
        match (left, has_worked) {
            (Left::Same, _) | (_, Some(false)) => Outcome::Same(fault),
            (Left::Partly, _) => Outcome::Partly,
            (Left::Unclear(Some(unheard)), Some(true)) => match &unheard.itself.ours {
                Ours::Whole(seen) => Outcome::Arrived((&**seen).into()),
                _ => Outcome::Unclear,
            },
            (Left::Unclear(_), _) => Outcome::Unclear,
        }
    }

    /// Removes what earlier uploads have left.
    pub(super) async fn clean_up(&mut self, parts: &mut Parts) {
        if parts.is_empty() {
            return;
        }
        self.flow.parts().extend(parts.drain());
        let (hub, host) = (&self.hub, self.host.clone());
        let look = look_after(hub, host, &self.flow, std::iter::empty());
        let _ = timeout(CLEAN_UP, look).await;
    }

    /// What nobody was able to remove.
    pub(super) fn left(&self) -> Parts {
        self.flow.parts().clone()
    }

    /// Others that use this connection do not wait for it any more when it gives
    /// no answer.
    fn leave_after(&mut self, fault: &Fault) {
        if fault.code == FaultCode::Timeout {
            self.links.leave();
        }
    }
}

async fn look(session: &Arc<Session>, path: &RemotePath) -> Result<Target, Fault> {
    let parts = path.parent().zip(path.name());
    let (above, name) = parts.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
    let folder = RealFolder::at(session, &above).await?;
    let path = folder.path.inside(name)?;
    let there = there_at(session, &path, false).await?;
    let place = place(&path, &there, session.has_windows);
    Ok(Target {
        folder,
        path,
        there,
        place,
    })
}

/// What tells a file from all others. `path` has no links but at its end.
fn place(path: &ServerPath, there: &There, has_windows: bool) -> Digest {
    let (real, says) = match there {
        There::File(_, Some(leads)) => match &**leads {
            Leads::To(real) => (real, None),
            Leads::Says(says) => (path, Some(says)),
            Leads::Somewhere(_) => (path, None),
        },
        _ => (path, None),
    };
    let mut hash = Sha256::new();
    hash.update(folded(real, has_windows));
    if let Some(says) = says {
        hash.update([0]);
        hash.update(says);
    }
    Digest(hash.finalize().into())
}
