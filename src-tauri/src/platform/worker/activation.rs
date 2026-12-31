use super::{Listing, entry::StoredEntry, native_id, remote_name};
use crate::domain::*;
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs,
    path::PathBuf,
};

/// The entry that an id stands for.
struct Wanted {
    name: OsString,
    /// Two names on a server can look the same when one of them is locked.
    locked: bool,
}

impl Wanted {
    fn is(&self, entry: &StoredEntry) -> bool {
        *entry.name == self.name && entry.remote.is_some_and(|told| told.locked) == self.locked
    }
}

impl Listing {
    fn wanted(&self, entry_id: &str) -> Result<Wanted, Fault> {
        let (name, locked) = if self.remote.is_some() {
            let (shown, locked) = remote_name::show(&remote_name::decode(entry_id)?);
            (shown.into(), locked)
        } else {
            (native_id::decode(entry_id)?, false)
        };
        Ok(Wanted { name, locked })
    }

    pub fn locate(&self, entry_id: &str) -> Result<LocatedEntry, Fault> {
        let wanted = self.wanted(entry_id)?;
        Ok(LocatedEntry {
            revision: self.revision.max(1),
            index: self
                .visible
                .iter()
                .position(|i| wanted.is(&self.entries[*i])),
        })
    }

    pub fn activation_target(&self, entry_id: &str) -> Result<ActivationTarget, Fault> {
        self.target_for_entry(self.stored(entry_id)?)
    }

    /// The target for opening or entering `entry_id`. Unlike
    /// `activation_target`, a link resolves to what it points to, a folder or
    /// a file, under the link's own path; Windows follows it from there. A
    /// link whose target is gone is `NotFound`.
    pub fn open_target(&self, entry_id: &str) -> Result<ActivationTarget, Fault> {
        let entry = self.stored(entry_id)?;
        if entry.kind != EntryKind::Link {
            return self.target_for_entry(entry);
        }
        let (path, text) = self.entry_path(entry)?;
        // Still the link the listing saw, not something put in its place.
        if !fs::symlink_metadata(&path)
            .map_err(unfollowable)?
            .file_type()
            .is_symlink()
        {
            return Err(Fault::new(FaultCode::InvalidPath));
        }
        let target = fs::metadata(&path).map_err(unfollowable)?;
        let kind = if target.is_dir() {
            ActivationKind::Folder
        } else if target.is_file() {
            ActivationKind::File
        } else {
            return Err(Fault::new(FaultCode::InvalidPath));
        };
        Ok(ActivationTarget { kind, path: text })
    }

    pub(super) fn stored(&self, entry_id: &str) -> Result<&StoredEntry, Fault> {
        let wanted = self.wanted(entry_id)?;
        self.entries
            .iter()
            .find(|entry| wanted.is(entry))
            .ok_or_else(|| Fault::new(FaultCode::NotFound))
    }

    pub fn activation_targets(&self, entry_ids: &[String]) -> Result<Vec<ActivationTarget>, Fault> {
        if entry_ids.is_empty() || entry_ids.len() > MAX_ACTIVATION_BATCH {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        // Only the bounded request is indexed, never the retained snapshot.
        // Keep decode errors until their original position so earlier missing or
        // inaccessible items have exactly the same priority as serial activation.
        let names: Vec<_> = entry_ids.iter().map(|id| native_id::decode(id)).collect();
        let mut requested: HashMap<&OsStr, Option<&StoredEntry>> = names
            .iter()
            .filter_map(|name| name.as_ref().ok().map(|name| (name.as_os_str(), None)))
            .collect();
        let mut remaining = requested.len();
        for entry in &self.entries {
            if remaining == 0 {
                break;
            }
            if let Some(found) = requested.get_mut(entry.name.as_ref())
                && found.is_none()
            {
                *found = Some(entry);
                remaining -= 1;
            }
        }
        let mut targets = Vec::with_capacity(entry_ids.len());
        let mut wire_bytes = 32;
        for name in &names {
            let name = name.as_ref().map_err(|fault| Fault::new(fault.code))?;
            let entry = requested
                .get(name.as_os_str())
                .and_then(|entry| *entry)
                .ok_or_else(|| Fault::new(FaultCode::NotFound))?;
            let target = self.target_for_entry(entry)?;
            wire_bytes += serde_json::to_vec(&target)
                .map_err(|_| Fault::new(FaultCode::ProtocolError))?
                .len()
                + 1;
            if wire_bytes >= MAX_FRAME - 2048 {
                return Err(Fault::new(FaultCode::PayloadLimit));
            }
            targets.push(target);
        }
        Ok(targets)
    }

    fn target_for_entry(&self, entry: &StoredEntry) -> Result<ActivationTarget, Fault> {
        let (path, text) = self.entry_path(entry)?;
        let metadata = fs::symlink_metadata(&path)?;
        let kind = match entry.kind {
            EntryKind::Folder if metadata.is_dir() => ActivationKind::Folder,
            EntryKind::File if metadata.is_file() => ActivationKind::File,
            EntryKind::Folder | EntryKind::File | EntryKind::Link | EntryKind::Unknown => {
                return Err(Fault::new(FaultCode::InvalidPath));
            }
        };
        Ok(ActivationTarget { kind, path: text })
    }

    /// The entry's full path, and the same path as the text a target carries.
    fn entry_path(&self, entry: &StoredEntry) -> Result<(PathBuf, String), Fault> {
        let root = self
            .root
            .as_ref()
            .ok_or_else(|| Fault::new(FaultCode::InvalidState))?;
        if entry.name.to_str().is_none() {
            return Err(Fault::new(FaultCode::InvalidPath));
        }
        let path = root.join(&*entry.name);
        let text = path
            .to_str()
            .ok_or_else(|| Fault::new(FaultCode::InvalidPath))?
            .to_owned();
        AbsolutePath::new(text.clone())?;
        Ok((path, text))
    }
}

/// The fault for a link that cannot be read or followed: a link loop, a link
/// Windows will not evaluate, or a volume that is not ready. Only codes that
/// keep the read worker are used, so a failed open never ends the listing.
fn unfollowable(error: std::io::Error) -> Fault {
    Fault::new(match error.kind() {
        std::io::ErrorKind::NotFound => FaultCode::NotFound,
        std::io::ErrorKind::PermissionDenied => FaultCode::AccessDenied,
        _ => FaultCode::InvalidPath,
    })
}

#[cfg(test)]
#[path = "activation_batch_tests.rs"]
mod batch_tests;

#[cfg(all(test, windows))]
#[path = "activation_link_tests.rs"]
mod link_tests;
