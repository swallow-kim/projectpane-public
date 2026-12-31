//! A folder on a server, in the same list as a folder on this PC. Its rows come
//! from outside, and the app itself holds the list instead of the worker.
use super::{Listing, entry::StoredEntry};
use crate::domain::{remote::RemotePath, *};

/// What a server tells about one entry of a folder.
#[derive(Clone, Debug)]
pub struct RemoteRow {
    pub name: Vec<u8>,
    /// For a link that of what it leads to, and `Link` if that is not there.
    pub kind: EntryKind,
    pub link: bool,
    pub mode: u32,
    pub size: Option<u64>,
    /// In seconds since 1970.
    pub modified: Option<u32>,
}

/// The place of an entry on its server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteTarget {
    pub path: RemotePath,
    pub kind: EntryKind,
    pub link: bool,
}

pub(super) struct RemoteFolder {
    pub(super) path: RemotePath,
    /// More rows are on their way.
    pub(super) reading: bool,
}

impl Listing {
    /// The list of a folder on a server, without its rows.
    pub fn on_server(folder: RemotePath, view: ListingView) -> Result<Self, Fault> {
        view.validate()?;
        Ok(Self {
            view,
            revision: 1,
            remote: Some(RemoteFolder {
                path: folder,
                reading: true,
            }),
            ..Self::default()
        })
    }

    /// Adds rows as they come. `false` when no more fit; the rest of the folder
    /// is not shown then.
    pub fn push_remote(&mut self, rows: Vec<RemoteRow>) -> Result<bool, Fault> {
        if self.cap_reason.is_some() {
            return Ok(false);
        }
        for entry in rows.into_iter().map(StoredEntry::from_server) {
            if !self.retain(entry)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Sorts the list, as there are no more rows.
    pub fn end_remote(&mut self) {
        if let Some(folder) = &mut self.remote {
            folder.reading = false;
        }
        self.rebuild_view();
    }

    pub fn remote_target(&self, entry_id: &str) -> Result<RemoteTarget, Fault> {
        let folder = self.remote.as_ref();
        let folder = folder.ok_or_else(|| Fault::new(FaultCode::InvalidState))?;
        let entry = self.stored(entry_id)?;
        let name = entry.name.to_str();
        match (entry.remote, name) {
            (Some(told), Some(name)) if !told.locked => Ok(RemoteTarget {
                path: folder.path.join(name)?,
                kind: entry.kind,
                link: told.link,
            }),
            _ => Err(Fault::new(FaultCode::UnsupportedProvider)),
        }
    }
}
