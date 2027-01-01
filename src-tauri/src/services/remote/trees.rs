//! Folder trees on servers. As with those of this PC a tree reads one folder at
//! a time, and a newer read takes the place of the one before it.
use super::{
    ANSWER, Awaited, RemoteHub,
    listing::follow,
    logins::Session,
    sftp::{Names, Opened, Told},
};
use crate::{
    domain::{remote::RemotePath, *},
    platform::worker::{RemoteRow, compare_names, show_name},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    select,
    sync::oneshot,
    time::{Instant, timeout_at},
};

/// How many times at once a folder is asked for more names.
const AT_ONCE: usize = 4;
/// About so many links in it is asked at once. Panes use the same connection.
const LINKS_AT_ONCE: usize = 16;
/// As long as one folder is read before what was found is shown as capped.
const BUDGET: Duration = Duration::from_secs(30);

pub struct RemoteTrees {
    hub: RemoteHub,
    trees: Mutex<HashMap<String, Tree>>,
}

#[derive(Default)]
struct Tree {
    /// Of the newest read or close, also of a folder on this PC.
    generation: u64,
    /// Of a read that was cancelled before it has begun.
    given_up: u64,
    /// The read that goes on. What is sent there ends it.
    reading: Option<(u64, oneshot::Sender<Fault>)>,
}

impl Tree {
    fn advance_to(&mut self, identity: &TreeIdentity) -> Result<(), Fault> {
        if identity.generation <= self.generation {
            return Err(Fault::new(FaultCode::StaleRequest));
        }
        self.generation = identity.generation;
        self.end(FaultCode::StaleRequest);
        match self.given_up == identity.generation {
            true => Err(Fault::new(FaultCode::Cancelled)),
            false => Ok(()),
        }
    }

    fn end(&mut self, code: FaultCode) {
        if let Some((_, end)) = self.reading.take() {
            let _ = end.send(Fault::new(code));
        }
    }
}

/// The tree with this id, which is made at its first use. `None` while too many
/// others read something.
fn tree_of<'a>(trees: &'a mut HashMap<String, Tree>, id: &str) -> Option<&'a mut Tree> {
    if !trees.contains_key(id) && trees.len() >= MAX_TREES {
        // The others only keep their generation.
        trees.retain(|_, tree| tree.reading.is_some());
        if trees.len() >= MAX_TREES {
            return None;
        }
    }
    Some(trees.entry(id.to_owned()).or_default())
}

impl RemoteTrees {
    pub fn new(hub: RemoteHub) -> Self {
        Self {
            hub,
            trees: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Tree>> {
        self.trees.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The folders in a folder, and the links to folders. It connects to the
    /// server if that needs nobody and has not failed before.
    pub async fn read(&self, request: ReadTreeFolder) -> Result<TreeFolderReply, Fault> {
        let ReadTreeFolder { identity, path } = request;
        identity.validate()?;
        let folder = RemotePath::parse(&path);
        let folder = folder.ok_or_else(|| Fault::new(FaultCode::InvalidPath))??;
        let ended = {
            let mut trees = self.lock();
            let tree = tree_of(&mut trees, &identity.tree_id);
            let tree = tree.ok_or_else(|| Fault::new(FaultCode::ResourceLimit))?;
            tree.advance_to(&identity)?;
            let (end, ended) = oneshot::channel();
            tree.reading = Some((identity.generation, end));
            ended
        };
        let folders = select! {
            biased;
            end = ended => Err(end.unwrap_or_else(|_| Fault::new(FaultCode::Cancelled))),
            folders = self.folders(&folder) => folders,
        };
        if let Some(tree) = self.lock().get_mut(&identity.tree_id) {
            let is_this = |reading: &mut (u64, _)| reading.0 == identity.generation;
            tree.reading.take_if(is_this);
        }
        let (folders, capped) = folders?;
        Ok(TreeFolderReply {
            identity,
            folders,
            capped,
        })
    }

    /// Ends the read of `identity` if it is the tree's running one. One that only
    /// comes after this does not begin.
    pub fn cancel(&self, identity: &TreeIdentity) -> Result<(), Fault> {
        identity.validate()?;
        if let Some(tree) = tree_of(&mut self.lock(), &identity.tree_id) {
            let is_this = |(generation, _): &(u64, _)| *generation == identity.generation;
            if tree.reading.as_ref().is_some_and(is_this) {
                tree.end(FaultCode::Cancelled);
            } else if identity.generation > tree.generation {
                tree.given_up = identity.generation;
            }
        }
        Ok(())
    }

    /// The tree is no longer shown, or reads a folder on this PC next. What was
    /// sent before this is refused, also when it arrives later.
    pub fn close(&self, identity: &TreeIdentity) -> Result<(), Fault> {
        identity.validate()?;
        match tree_of(&mut self.lock(), &identity.tree_id) {
            Some(tree) => tree.advance_to(identity),
            None => Ok(()),
        }
    }

    async fn folders(&self, folder: &RemotePath) -> Result<(Vec<String>, bool), Fault> {
        let (hub, server) = (&self.hub, folder.server());
        let read = |session: Arc<Session>| async move {
            let awaited = Awaited::new(hub, server, &session);
            let inside = Inside::of(folder, &session).await;
            if !matches!(inside, Ok(None)) {
                awaited.has_come();
            }
            Ok(inside?.map(|inside| (session, inside)))
        };
        let inside = hub.with_session(server, read).await?;
        let (session, inside) = inside.ok_or_else(|| Fault::new(FaultCode::Timeout))?;
        let Inside { mut folders, .. } = inside;
        let links = inside.links.into_iter();
        let links = links.map(|name| (name.clone(), name.into_bytes()));
        let (targets, are_all) =
            follow(hub, &session, folder, links.collect(), LINKS_AT_ONCE).await;
        let to_folders = targets.into_iter();
        let to_folders = to_folders.filter(|(_, target)| target.kind == EntryKind::Folder);
        folders.extend(to_folders.map(|(name, _)| name));
        folders.sort_by(|a, b| compare_names(a, b));
        // One can be told twice when it is replaced while the folder is read.
        folders.dedup();
        let is_capped = inside.is_cut || !are_all || folders.len() > MAX_TREE_FOLDERS;
        folders.truncate(MAX_TREE_FOLDERS);
        Ok((folders, is_capped))
    }
}

/// What was found in a folder. Names that no path can hold are left out.
#[derive(Default)]
struct Inside {
    folders: Vec<String>,
    /// These can lead to folders.
    links: Vec<String>,
    /// How many names there were in all.
    count: usize,
    /// There can be more.
    is_cut: bool,
}

impl Inside {
    /// `None` when the server gives no answer.
    async fn of(folder: &RemotePath, session: &Arc<Session>) -> Result<Option<Self>, Fault> {
        let end = Instant::now() + BUDGET;
        let opened = Opened::folder(session.clone(), folder.path());
        let opened = session.unless_silent(ANSWER, opened);
        let Ok(Some(opened)) = timeout_at(end, opened).await else {
            return Ok(None);
        };
        let mut names = Names::of(opened?, AT_ONCE);
        let mut inside = Self::default();
        while !inside.is_cut {
            let told = session.unless_silent(ANSWER, names.next());
            match timeout_at(end, told).await {
                Ok(Some(told)) => match told? {
                    Some(Told::Names(rows)) => inside.add(rows),
                    Some(Told::Again) => inside = Self::default(),
                    None => break,
                },
                Err(_) if inside.count > 0 => inside.is_cut = true,
                Ok(None) | Err(_) => return Ok(None),
            }
        }
        Ok(Some(inside))
    }

    fn add(&mut self, rows: Vec<RemoteRow>) {
        self.count += rows.len();
        for row in rows {
            let names = match row.stat.kind {
                EntryKind::Folder => &mut self.folders,
                EntryKind::Link => &mut self.links,
                EntryKind::File | EntryKind::Unknown => continue,
            };
            let (name, is_locked) = show_name(&row.name);
            if !is_locked {
                names.push(name);
            }
        }
        // The same number of entries a file list reads at most.
        self.is_cut = self.folders.len() > MAX_TREE_FOLDERS || self.count > MAX_ENTRIES;
    }
}
