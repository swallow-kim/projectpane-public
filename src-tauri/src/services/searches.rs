//! The name search of the app, on this PC or on a server. A newer one ends the
//! one before it, wherever that is.
use super::{NameSearch, remote::search::RemoteSearch};
use crate::domain::{remote::RemotePath, *};

pub struct Searches<'a> {
    pub local: &'a NameSearch,
    /// `None` as long as no server is used.
    pub remote: Option<&'a RemoteSearch>,
}

impl Searches<'_> {
    pub async fn start(&self, request: StartNameSearch) -> Result<SearchReply, Fault> {
        if RemotePath::parse(&request.root).is_none() {
            if let Some(remote) = self.remote {
                remote.leave(&request.identity)?;
            }
            return self.local.start(request).await;
        }
        let remote = self
            .remote
            .ok_or_else(|| Fault::new(FaultCode::UnsupportedProvider))?;
        self.local.leave(&request.identity).await?;
        remote.start(request).await
    }

    pub async fn read(&self, request: ReadNameSearch) -> Result<SearchReply, Fault> {
        match self.remote {
            Some(remote) if remote.has(&request.identity) => remote.read(request),
            _ => self.local.read(request).await,
        }
    }

    pub async fn cancel(&self, request: CancelNameSearch) -> Result<(), Fault> {
        if let Some(remote) = self.remote {
            remote.cancel(&request.identity);
        }
        self.local.cancel(request).await
    }
}
