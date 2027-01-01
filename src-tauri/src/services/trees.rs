//! Folder trees with folders of this PC and of servers. A tree goes from one to
//! the other, but it reads only one folder at a time.
use super::{FolderTrees, remote::trees::RemoteTrees};
use crate::domain::{remote::RemotePath, *};

pub struct Trees<'a> {
    pub local: &'a FolderTrees,
    /// `None` as long as no server is used.
    pub remote: Option<&'a RemoteTrees>,
}

impl Trees<'_> {
    pub async fn read(&self, request: ReadTreeFolder) -> Result<TreeFolderReply, Fault> {
        if RemotePath::parse(&request.path).is_none() {
            if let Some(remote) = self.remote {
                remote.close(&request.identity)?;
            }
            return self.local.read(request).await;
        }
        let remote = self
            .remote
            .ok_or_else(|| Fault::new(FaultCode::UnsupportedProvider))?;
        self.local.close(request.identity.clone()).await?;
        remote.read(request).await
    }

    pub async fn cancel(&self, identity: TreeIdentity) -> Result<(), Fault> {
        if let Some(remote) = self.remote {
            remote.cancel(&identity)?;
        }
        self.local.cancel(identity).await
    }

    pub async fn close(&self, identity: TreeIdentity) -> Result<(), Fault> {
        if let Some(remote) = self.remote {
            remote.close(&identity)?;
        }
        self.local.close(identity).await
    }
}
