//! A folder on a server, in the same list as a folder on this PC. Its rows come
//! from outside, and the app itself holds the list instead of the worker.
use super::{Listing, entry::StoredEntry, remote_name};
use crate::domain::{remote::RemotePath, *};
use std::{collections::HashMap, ffi::OsStr, hash::BuildHasher};

/// One entry of a folder, as its server tells it.
#[derive(Clone, Debug)]
pub struct RemoteRow {
    pub name: Vec<u8>,
    pub stat: RemoteStat,
}

/// What a server tells about a file, a folder or a link.
#[derive(Clone, Copy, Debug)]
pub struct RemoteStat {
    pub kind: EntryKind,
    pub mode: Option<u32>,
    pub size: Option<u64>,
    /// In seconds since 1970.
    pub modified: Option<u32>,
}

/// What became of the rows that came in one piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pushed {
    New,
    /// There was none that the list does not have already.
    Nothing,
    /// No more fit. The rest of the folder is not shown.
    Full,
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
    /// Where the first entry is in the list whose name has this hash, as long as
    /// more rows are on their way.
    pub(super) reading: Option<HashMap<u64, usize>>,
}

/// What tells an entry from all others in its folder.
fn identity(entry: &StoredEntry) -> (&OsStr, bool) {
    (&entry.name, entry.remote.is_some_and(|told| told.locked))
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
                reading: Some(HashMap::new()),
            }),
            ..Self::default()
        })
    }

    /// Adds rows as they come. They are for links themselves, and not for what
    /// these lead to.
    pub fn push_remote(&mut self, rows: Vec<RemoteRow>) -> Result<Pushed, Fault> {
        if self.cap_reason.is_some() {
            return Ok(Pushed::Full);
        }
        let mut pushed = Pushed::Nothing;
        for entry in rows.into_iter().map(StoredEntry::from_server) {
            if self.has_name_of(&entry) {
                continue;
            }
            if !self.retain(entry)? {
                return Ok(Pushed::Full);
            }
            pushed = Pushed::New;
        }
        Ok(pushed)
    }

    /// A name can come twice when a file is replaced while its folder is read,
    /// and all of them do when the server has failed to tell one. There is one
    /// row for each.
    fn has_name_of(&mut self, entry: &StoredEntry) -> bool {
        let folder = self.remote.as_mut();
        let Some(places) = folder.and_then(|folder| folder.reading.as_mut()) else {
            return false;
        };
        let hash = places.hasher().hash_one(identity(entry));
        let place = *places.entry(hash).or_insert(self.entries.len());
        let is_it = |other: &StoredEntry| identity(other) == identity(entry);
        self.entries.get(place).is_some_and(|first| {
            // Two names hardly ever have the same hash.
            is_it(first) || self.entries.iter().any(is_it)
        })
    }

    /// The names of the links, and their places in the list. These stay.
    pub fn remote_links(&self) -> Vec<(usize, Vec<u8>)> {
        let entries = self.entries.iter().enumerate();
        let links = entries.filter(|(_, entry)| entry.remote.is_some_and(|told| told.link));
        links
            .map(|(place, entry)| {
                let (shown, locked) = identity(entry);
                let name = remote_name::bytes(&shown.to_string_lossy(), locked).into_owned();
                (place, name)
            })
            .collect()
    }

    /// Sorts the list, as there are no more rows. `targets` says what links at
    /// some places lead to.
    pub fn end_remote(&mut self, targets: Vec<(usize, RemoteStat)>) {
        for (place, target) in targets {
            if let Some(link) = self.entries.get_mut(place) {
                link.describe(target);
            }
        }
        if let Some(folder) = &mut self.remote {
            folder.reading = None;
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
            _ => Err(Fault::new(FaultCode::InvalidPath)),
        }
    }
}
