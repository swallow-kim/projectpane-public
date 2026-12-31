//! What is on the disk of the test server. It is as on Linux: upper and lower
//! case differ, a name can have any bytes but `/`, a link leads somewhere or
//! nowhere, and the owner and the mode decide who may do what.
//!
//! The faults are the ones that OpenSSH makes out of those of the system. Many
//! of them say nothing but `Failure`.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard},
    time::SystemTime,
};

use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};

/// Whoever logs in, with a group of the same number.
pub const USER: u32 = 1_000;
/// Somebody else.
pub const OTHER: u32 = 1_001;

const TYPE: u32 = 0o170_000;
const FILE: u32 = 0o100_000;
const FOLDER: u32 = 0o040_000;
const LINK: u32 = 0o120_000;

type Result<T> = std::result::Result<T, StatusCode>;

#[derive(Clone)]
pub struct Inode {
    /// With the bits for the type.
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub time: u32,
    /// What is in a file, or where a link leads.
    pub data: Vec<u8>,
}

impl Inode {
    fn new(mode: u32, data: &[u8]) -> Self {
        Self {
            mode,
            uid: USER,
            gid: USER,
            time: now(),
            data: data.to_vec(),
        }
    }

    fn is(&self, kind: u32) -> bool {
        self.mode & TYPE == kind
    }

    pub fn is_folder(&self) -> bool {
        self.is(FOLDER)
    }

    /// Where it leads, if it is a link.
    pub fn target(&self) -> Option<Vec<u8>> {
        self.is(LINK).then(|| self.data.clone())
    }

    pub fn attributes(&self) -> FileAttributes {
        FileAttributes {
            size: Some(self.data.len() as u64),
            uid: Some(self.uid),
            gid: Some(self.gid),
            permissions: Some(self.mode),
            atime: Some(self.time),
            mtime: Some(self.time),
            ..FileAttributes::empty()
        }
    }
}

/// Stays as long as something has it open, also when it has no name any more.
#[derive(Clone)]
pub struct Node(Arc<Mutex<Inode>>);

impl Node {
    fn new(inode: Inode) -> Self {
        Self(Arc::new(Mutex::new(inode)))
    }

    pub fn lock(&self) -> MutexGuard<'_, Inode> {
        self.0.lock().unwrap()
    }

    pub fn is_open(&self) -> bool {
        Arc::strong_count(&self.0) > 1
    }
}

pub struct Disk {
    /// By their paths. That of the top is empty.
    nodes: BTreeMap<Vec<u8>, Node>,
    /// Root may do everything.
    pub is_root: bool,
    /// The groups of the user besides their own.
    pub groups: Vec<u32>,
    /// How many bytes still fit.
    pub room: usize,
}

impl Disk {
    pub fn new() -> Self {
        let top = Node::new(Inode::new(FOLDER | 0o755, b""));
        Self {
            nodes: [(Vec::new(), top)].into(),
            is_root: false,
            groups: Vec::new(),
            room: usize::MAX,
        }
    }

    // ----------------------------------------------------- what the tests do

    /// Puts something there with the folders above it, whoever may do that.
    pub fn put(&mut self, path: &str, mode: u32, data: &[u8]) {
        let path = path.trim_end_matches('/').as_bytes();
        for (end, _) in path.iter().enumerate().filter(|(_, byte)| **byte == b'/') {
            let folder = || Node::new(Inode::new(FOLDER | 0o755, b""));
            self.nodes
                .entry(path[..end].to_vec())
                .or_insert_with(folder);
        }
        let node = Node::new(Inode::new(mode, data));
        self.nodes.insert(path.to_vec(), node);
    }

    /// What has this path itself, also when it is a link.
    pub fn get(&self, path: &str) -> Option<&Node> {
        self.nodes.get(path.trim_end_matches('/').as_bytes())
    }

    // ------------------------------------------------- what the requests do

    /// The path without `.`, `..` and links. The last part need not be there,
    /// and is only followed as a link with `follow`.
    pub fn resolve(&self, path: &[u8], follow: bool) -> Result<Vec<u8>> {
        let mut left: Vec<Vec<u8>> = parts(path);
        let mut path = Vec::new();
        let mut links = 0;
        while let Some(part) = left.pop() {
            if part == b".." {
                path.truncate(parent(&path).len());
                continue;
            }
            let folder = self.nodes.get(&path).ok_or(StatusCode::NoSuchFile)?.lock();
            if !folder.is(FOLDER) {
                return Err(StatusCode::NoSuchFile);
            }
            self.check(&folder, 1)?;
            let next = [&path[..], b"/", &part].concat();
            let node = self.nodes.get(&next).map(Node::lock);
            match node {
                Some(node) if node.is(LINK) && (follow || !left.is_empty()) => {
                    links += 1;
                    if links > 40 {
                        return Err(StatusCode::NoSuchFile);
                    }
                    if node.data.starts_with(b"/") {
                        path.clear();
                    }
                    left.extend(parts(&node.data));
                }
                _ => path = next,
            }
        }
        Ok(path)
    }

    pub fn find(&self, path: &[u8], follow: bool) -> Result<Node> {
        let path = self.resolve(path, follow)?;
        self.nodes.get(&path).cloned().ok_or(StatusCode::NoSuchFile)
    }

    pub fn open(&mut self, path: &[u8], flags: OpenFlags, mode: u32) -> Result<Node> {
        let is_new = flags.contains(OpenFlags::EXCLUDE);
        let path = self.resolve(path, !is_new)?;
        let Some(node) = self.nodes.get(&path) else {
            if !flags.contains(OpenFlags::CREATE) {
                return Err(StatusCode::NoSuchFile);
            }
            return self.make(path, Inode::new(FILE | mode & 0o777 & !0o022, b""));
        };
        let mut inode = node.lock();
        let writes = flags.contains(OpenFlags::WRITE);
        if is_new || writes && inode.is(FOLDER) {
            return Err(StatusCode::Failure);
        }
        self.check(&inode, if writes { 2 } else { 4 })?;
        if flags.contains(OpenFlags::TRUNCATE) {
            inode.data.clear();
            inode.time = now();
        }
        Ok(node.clone())
    }

    pub fn write(&mut self, node: &Node, data: &[u8], offset: u64) -> Result<()> {
        let mut inode = node.lock();
        let (start, end) = (offset as usize, offset as usize + data.len());
        let more = end.saturating_sub(inode.data.len());
        self.room = self.room.checked_sub(more).ok_or(StatusCode::Failure)?;
        if more > 0 {
            inode.data.resize(end, 0);
        }
        inode.data[start..end].copy_from_slice(data);
        // Linux takes away the right to run as the owner.
        inode.mode &= !0o6_000;
        inode.time = now();
        Ok(())
    }

    pub fn set(&self, node: &Node, attributes: &FileAttributes) -> Result<()> {
        let mut inode = node.lock();
        if let Some(size) = attributes.size {
            self.check(&inode, 2)?;
            inode.data.resize(size as usize, 0);
        }
        if inode.uid != USER && !self.is_root {
            return Err(StatusCode::PermissionDenied);
        }
        if let Some(mode) = attributes.permissions {
            inode.mode = inode.mode & TYPE | mode & 0o7_777;
        }
        if let Some(time) = attributes.mtime {
            inode.time = time;
        }
        if let (Some(uid), Some(gid)) = (attributes.uid, attributes.gid) {
            let is_mine = uid == inode.uid && (gid == inode.gid || self.is_in(gid));
            if !is_mine && !self.is_root {
                return Err(StatusCode::PermissionDenied);
            }
            (inode.uid, inode.gid) = (uid, gid);
        }
        Ok(())
    }

    pub fn names(&self, path: &[u8]) -> Result<Vec<(Vec<u8>, Node)>> {
        let path = self.resolve(path, true)?;
        let folder = self.nodes.get(&path).ok_or(StatusCode::NoSuchFile)?.lock();
        if !folder.is(FOLDER) {
            return Err(StatusCode::NoSuchFile);
        }
        self.check(&folder, 4)?;
        let inside = self.inside(&path).filter_map(|(inside, node)| {
            let name = &inside[path.len() + 1..];
            (!name.contains(&b'/')).then(|| (name.to_vec(), node.clone()))
        });
        Ok(inside.collect())
    }

    pub fn make_folder(&mut self, path: &[u8], mode: u32) -> Result<()> {
        let path = self.resolve(path, false)?;
        self.make(path, Inode::new(FOLDER | mode & 0o777 & !0o022, b""))?;
        Ok(())
    }

    pub fn make_link(&mut self, path: &[u8], target: &[u8]) -> Result<()> {
        let path = self.resolve(path, false)?;
        self.make(path, Inode::new(LINK | 0o777, target))?;
        Ok(())
    }

    fn make(&mut self, path: Vec<u8>, inode: Inode) -> Result<Node> {
        if self.nodes.contains_key(&path) {
            return Err(StatusCode::Failure);
        }
        self.change_folder(&path)?;
        let node = Node::new(inode);
        self.nodes.insert(path, node.clone());
        Ok(node)
    }

    pub fn remove(&mut self, path: &[u8], is_folder: bool) -> Result<()> {
        let path = self.resolve(path, false)?;
        let node = self.nodes.get(&path).ok_or(StatusCode::NoSuchFile)?;
        match (is_folder, node.lock().is(FOLDER)) {
            (true, false) => return Err(StatusCode::NoSuchFile),
            (false, true) => return Err(StatusCode::Failure),
            _ if self.inside(&path).next().is_some() => return Err(StatusCode::Failure),
            _ => {}
        }
        self.change_folder(&path)?;
        self.nodes.remove(&path);
        Ok(())
    }

    /// `replaces` as rename() does. Without it nothing is replaced, except that
    /// OpenSSH takes a link that leads nowhere for nothing when it moves a
    /// folder or a link.
    pub fn rename(&mut self, from: &[u8], to: &[u8], replaces: bool) -> Result<()> {
        let to_target = self.find(to, true);
        let (from, to) = (self.resolve(from, false)?, self.resolve(to, false)?);
        let node = self.nodes.get(&from).ok_or(StatusCode::NoSuchFile)?.clone();
        let kind = node.lock().mode & TYPE;
        let (is_file, is_folder) = (kind == FILE, kind == FOLDER);
        if let Some(there) = self.nodes.get(&to) {
            if !replaces && (is_file || to_target.is_ok()) {
                return Err(StatusCode::Failure);
            }
            if from == to {
                return Ok(());
            }
            match (is_folder, there.lock().is(FOLDER)) {
                (true, false) => return Err(StatusCode::NoSuchFile),
                (false, true) => return Err(StatusCode::Failure),
                _ if self.inside(&to).next().is_some() => return Err(StatusCode::Failure),
                _ => {}
            }
        }
        if to.starts_with(&[&from[..], b"/"].concat()) {
            return Err(StatusCode::BadMessage);
        }
        self.change_folder(&from)?;
        self.change_folder(&to)?;
        let inside = self.inside(&from).map(|(path, _)| path.clone());
        let moved: Vec<_> = inside.chain([from.clone()]).collect();
        for path in moved {
            let node = self.nodes.remove(&path).unwrap();
            self.nodes
                .insert([&to[..], &path[from.len()..]].concat(), node);
        }
        Ok(())
    }

    /// Everything below a folder.
    fn inside<'a>(&'a self, path: &[u8]) -> impl Iterator<Item = (&'a Vec<u8>, &'a Node)> {
        // `0` is what comes after `/`.
        let ends = [&path[..], b"/"].concat()..[&path[..], b"0"].concat();
        self.nodes.range(ends)
    }

    /// Something gets a place in the folder of `path`, or loses it.
    fn change_folder(&self, path: &[u8]) -> Result<()> {
        let folder = self.nodes.get(parent(path)).ok_or(StatusCode::NoSuchFile)?;
        let mut folder = folder.lock();
        self.check(&folder, 3)?;
        folder.time = now();
        Ok(())
    }

    /// `bits`: 4 to read, 2 to write, 1 to enter.
    fn check(&self, inode: &Inode, bits: u32) -> Result<()> {
        let shift = match inode {
            Inode { uid: USER, .. } => 6,
            _ if self.is_in(inode.gid) => 3,
            _ => 0,
        };
        if self.is_root || inode.mode >> shift & bits == bits {
            Ok(())
        } else {
            Err(StatusCode::PermissionDenied)
        }
    }

    fn is_in(&self, group: u32) -> bool {
        group == USER || self.groups.contains(&group)
    }
}

/// The last one first.
fn parts(path: &[u8]) -> Vec<Vec<u8>> {
    let parts = path.split(|byte| *byte == b'/').rev();
    let parts = parts.filter(|part| !part.is_empty() && *part != b".");
    parts.map(<[u8]>::to_vec).collect()
}

fn parent(path: &[u8]) -> &[u8] {
    let end = path.iter().rposition(|byte| *byte == b'/');
    &path[..end.unwrap_or(0)]
}

fn now() -> u32 {
    let time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    time.unwrap().as_secs() as u32
}
