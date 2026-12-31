//! What the panes show: one listing for each, of a folder on this PC or on a
//! server. A pane goes from one to the other, and then the first one ends.
use super::{Broker, remote::listing::RemoteListings};
use crate::domain::{remote::RemotePath, *};

pub struct Listings<'a> {
    pub broker: &'a Broker,
    /// `None` as long as no server is used.
    pub remote: Option<&'a RemoteListings>,
}

impl Listings<'_> {
    pub async fn start(
        &self,
        identity: Identity,
        path: String,
        view: ListingView,
        track_changes: bool,
        again: bool,
    ) -> Result<Reply, Fault> {
        let Some(folder) = RemotePath::parse(&path) else {
            if let Some(remote) = self.remote {
                remote.leave(&identity)?;
            }
            let start = self
                .broker
                .start_visible_view(identity, path, view, track_changes);
            return start.await;
        };
        let folder = folder?;
        let remote = self
            .remote
            .ok_or_else(|| Fault::new(FaultCode::UnsupportedProvider))?;
        self.broker.leave(&identity).await?;
        remote.start(identity, folder, view, again).await
    }

    /// The listing of `identity` if it is one on a server.
    fn on_server(&self, identity: &Identity) -> Option<&RemoteListings> {
        self.remote.filter(|remote| remote.has(identity))
    }

    pub async fn read(&self, identity: Identity, offset: Option<usize>) -> Result<Reply, Fault> {
        match (self.on_server(&identity), offset) {
            (Some(remote), _) => remote.read(identity, offset).await,
            (None, Some(offset)) => self.broker.read_visible(identity, offset).await,
            (None, None) => self.broker.progress(identity).await,
        }
    }

    pub async fn set_view(&self, identity: Identity, view: ListingView) -> Result<Reply, Fault> {
        match self.on_server(&identity) {
            Some(remote) => remote.set_view(identity, view).await,
            None => self.broker.set_view(identity, view).await,
        }
    }

    /// Nobody tells the app about changes on a server, so it reads the folder
    /// again.
    pub async fn sync(&self, identity: Identity) -> Result<SyncReply, Fault> {
        let Some(remote) = self.on_server(&identity) else {
            return self.broker.sync(identity).await;
        };
        let batch = remote.read(identity.clone(), Some(0)).await?.batch;
        Ok(SyncReply {
            identity,
            revision: batch.revision,
            total: batch.total,
            applied: 0,
            full_reason: Some(FullReason::NotTracked),
        })
    }

    pub async fn locate(&self, identity: Identity, entry_id: String) -> Result<LocateReply, Fault> {
        match self.on_server(&identity) {
            Some(remote) => remote.locate(identity, entry_id).await,
            None => self.broker.locate(identity, entry_id).await,
        }
    }

    pub async fn find(
        &self,
        identity: Identity,
        prefix: String,
        after: Option<usize>,
    ) -> Result<FoundEntry, Fault> {
        match self.on_server(&identity) {
            Some(remote) => remote.find(identity, prefix, after).await,
            None => self.broker.find(identity, prefix, after).await,
        }
    }

    pub async fn activate(
        &self,
        identity: Identity,
        entry_id: String,
        verb: LaunchVerb,
        owner: Option<isize>,
    ) -> Result<ActivationReply, Fault> {
        match self.on_server(&identity) {
            Some(remote) => remote.activate(identity, entry_id).await,
            None => self.broker.activate(identity, entry_id, verb, owner).await,
        }
    }

    pub async fn cancel(&self, identity: &Identity) -> Result<(), Fault> {
        if let Some(remote) = self.remote {
            remote.cancel(identity);
        }
        self.broker.cancel(identity).await
    }
}
