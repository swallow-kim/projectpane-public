//! What is on the disk of the test server. It is as on Linux: upper and lower
//! case differ, a name can have any bytes but `/`, a link leads somewhere or
//! nowhere, and the owner and the mode decide who may do what.
//!
//! The faults are the ones that OpenSSH makes out of those of the system. Many
//! of them say nothing but `Failure`.
//!
//! With `has_windows` it does what the server of Windows does, as far as that
//! is different for whoever copies and removes files. That was looked up with
//! OpenSSH for Windows 9.5.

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

#[derive(Clone, Debug, PartialEq)]
pub struct Inode {
    /// With the bits for the type.
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub time: u32,
    /// What is in a file, or where a link leads.
    pub data: Vec<u8>,
    /// How much of it is told to be there, if that is not right.
    pub says: Option<u64>,
}

impl Inode {
    fn new(mode: u32, data: &[u8]) -> Self {
        Self {
            mode,
            uid: USER,
            gid: USER,
            time: now(),
            data: data.to_vec(),
            says: None,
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

    /// A folder of Windows that leads to another one. Nobody is told that.
    fn is_junction(&self) -> bool {
        self.is(FOLDER) && !self.data.is_empty()
    }

    fn attributes(&self) -> FileAttributes {
        let size = if self.is(FOLDER) { 0 } else { self.data.len() };
        FileAttributes {
            size: Some(self.says.unwrap_or(size as u64)),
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
    /// Names that only differ in case are the same.
    pub ignores_case: bool,
    /// It takes a path for real that has no `.` and `..`. So do servers that are
    /// written in Go or Python.
    pub real_is_text: bool,
    pub has_windows: bool,
}

impl Disk {
    pub fn new() -> Self {
        let top = Node::new(Inode::new(FOLDER | 0o755, b""));
        Self {
            nodes: [(Vec::new(), top)].into(),
            is_root: false,
            groups: Vec::new(),
            room: usize::MAX,
            ignores_case: false,
            real_is_text: false,
            has_windows: false,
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

    /// Only the top is left.
    pub fn clear(&mut self) {
        self.nodes.retain(|path, _| path.is_empty());
    }

    /// Everything that is there, by its path. The numbers are the same for the
    /// names of one file.
    pub fn all(&self) -> Vec<(String, usize, Inode)> {
        let path = |path: &Vec<u8>| String::from_utf8_lossy(path).into_owned();
        let number = |node: &Node| Arc::as_ptr(&node.0) as usize;
        let all = self.nodes.iter();
        all.map(|(at, node)| (path(at), number(node), node.lock().clone()))
            .collect()
    }

    // ------------------------------------------------- what the requests do

    /// What whoever asks is told, `by_path` or about an open file. Windows has
    /// other permissions. It makes up some of what everybody may do and whether
    /// something is read-only, and leaves out the group. Of an open file it only
    /// says the last.
    pub fn tell(&self, inode: &Inode, by_path: bool) -> FileAttributes {
        let told = inode.attributes();
        if !self.has_windows {
            return told;
        }
        let kind = inode.mode & TYPE;
        let mode = match (kind, inode.mode & 0o200 != 0) {
            (LINK, _) => 0o777,
            (FILE, true) if !by_path => 0o666,
            (FILE, false) if !by_path => 0o444,
            _ => inode.mode & 0o707,
        };
        FileAttributes {
            uid: Some(0),
            gid: Some(0),
            permissions: Some(kind | mode),
            ..told
        }
    }

    /// The path without `.`, `..` and links. The last part need not be there,
    /// and is only followed as a link with `follow`.
    pub fn resolve(&self, path: &[u8], follow: bool) -> Result<Vec<u8>> {
        let mut left: Vec<Vec<u8>> = self.parts(path);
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
            if part == b"." {
                continue;
            }
            let part = if self.has_windows {
                trimmed(&part)
            } else {
                &part
            };
            let next = self.spelled([&path[..], b"/", part].concat());
            let node = self.nodes.get(&next).map(Node::lock);
            let leads_on = |node: &Inode| node.is(LINK) || node.is_junction();
            match node {
                Some(node) if leads_on(&node) && (follow || !left.is_empty()) => {
                    links += 1;
                    if links > 40 {
                        return Err(StatusCode::NoSuchFile);
                    }
                    if node.data.starts_with(b"/") {
                        path.clear();
                    }
                    left.extend(self.parts(&node.data));
                }
                _ => path = next,
            }
        }
        Ok(path)
    }

    /// The path as it is on the disk, if something has it.
    fn spelled(&self, path: Vec<u8>) -> Vec<u8> {
        if !self.ignores_case || self.nodes.contains_key(&path) {
            return path;
        }
        let same = |other: &&Vec<u8>| folded(other) == folded(&path);
        self.nodes.keys().find(same).cloned().unwrap_or(path)
    }

    /// The answer about the real path. Windows only looks at the text, and has
    /// two kinds of slashes.
    pub fn real(&self, path: &[u8]) -> Result<Vec<u8>> {
        let mut real = match self.has_windows || self.real_is_text {
            true => {
                let mut real = Vec::new();
                for part in self.parts(path).into_iter().rev() {
                    match &part[..] {
                        b"." => {}
                        b".." => real.truncate(parent(&real).len()),
                        part => real.extend([b"/", part].concat()),
                    }
                }
                real
            }
            false => self.resolve(path, true)?,
        };
        if real.is_empty() || self.has_windows && real.ends_with(b":") {
            real.push(b'/');
        }
        Ok(real)
    }

    /// The names in a path, with the last one first.
    fn parts(&self, path: &[u8]) -> Vec<Vec<u8>> {
        let is_slash = |byte: &u8| *byte == b'/' || self.has_windows && *byte == b'\\';
        let parts = path.split(is_slash).rev();
        let parts = parts.filter(|part| !part.is_empty());
        parts.map(<[u8]>::to_vec).collect()
    }

    /// Where a link leads.
    pub fn target(&self, path: &[u8]) -> Result<Vec<u8>> {
        let node = self.find(path, false)?;
        let node = node.lock();
        node.target().ok_or(match node.is_junction() {
            false if self.has_windows => StatusCode::Failure,
            _ => StatusCode::BadMessage,
        })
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
            let mode = self.mode_of_new(mode, 0o607);
            return self.make(path, Inode::new(FILE | mode, b""));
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
        // Linux does nothing at all then.
        if data.is_empty() {
            return Ok(());
        }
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
        if inode.uid != USER && !self.is_root && !self.has_windows {
            return Err(StatusCode::PermissionDenied);
        }
        if let Some(mode) = attributes.permissions {
            // Linux takes the mark for the group away from whoever is not in it.
            let may_keep = self.is_root || self.has_windows || self.is_in(inode.gid);
            let kept = if may_keep { 0o7_777 } else { 0o5_777 };
            inode.mode = inode.mode & TYPE | mode & kept;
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
        let mode = self.mode_of_new(mode, 0o707);
        self.make(path, Inode::new(FOLDER | mode, b""))?;
        Ok(())
    }

    /// Windows does not care about what is asked for.
    fn mode_of_new(&self, asked: u32, on_windows: u32) -> u32 {
        match self.has_windows {
            true => on_windows,
            false => asked & 0o777 & !0o022,
        }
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

    /// Another name for a file, which nothing may have. Nobody can tell the
    /// two apart after that.
    pub fn give_another_name(&mut self, file: &[u8], name: &[u8]) -> Result<()> {
        let (file, name) = (self.resolve(file, false)?, self.resolve(name, false)?);
        let node = self.nodes.get(&file).ok_or(StatusCode::NoSuchFile)?.clone();
        if node.lock().is(FOLDER) {
            return Err(StatusCode::PermissionDenied);
        }
        if self.nodes.contains_key(&name) {
            return Err(StatusCode::Failure);
        }
        self.change_folder(&name)?;
        self.nodes.insert(name, node);
        Ok(())
    }

    pub fn remove(&mut self, path: &[u8], is_folder: bool) -> Result<()> {
        let path = self.resolve(path, false)?;
        let node = self.nodes.get(&path).ok_or(StatusCode::NoSuchFile)?;
        let inode = node.lock().clone();
        match (is_folder, inode.is(FOLDER)) {
            _ if self.has_windows => self.check_on_windows(&path, &inode, is_folder)?,
            (true, false) => return Err(StatusCode::NoSuchFile),
            (false, true) => return Err(StatusCode::Failure),
            _ if self.inside(&path).next().is_some() => return Err(StatusCode::Failure),
            _ => {}
        }
        self.change_folder(&path)?;
        self.nodes.remove(&path);
        Ok(())
    }

    /// Whether Windows removes it by this request.
    fn check_on_windows(&self, path: &[u8], inode: &Inode, is_folder: bool) -> Result<()> {
        let is_one = match inode.is(LINK) {
            true => self.find(path, true).is_ok_and(|it| it.lock().is(FOLDER)),
            false => inode.is(FOLDER),
        };
        match (is_folder, is_one) {
            (true, false) => Err(StatusCode::BadMessage),
            (false, true) => Err(StatusCode::PermissionDenied),
            _ if inode.mode & 0o200 == 0 || inode.uid != USER => Err(StatusCode::PermissionDenied),
            _ if self.inside(path).next().is_some() => Err(StatusCode::Failure),
            _ => Ok(()),
        }
    }

    /// `replaces` as rename() does. Without it nothing is replaced, except that
    /// OpenSSH takes a link that leads nowhere for nothing when it moves a
    /// folder or a link.
    pub fn rename(&mut self, from: &[u8], to: &[u8], replaces: bool) -> Result<()> {
        let to_target = self.find(to, true);
        let name = self.parts(to).into_iter().next().unwrap_or_default();
        let (from, mut to) = (self.resolve(from, false)?, self.resolve(to, false)?);
        let node = self.nodes.get(&from).ok_or(StatusCode::NoSuchFile)?.clone();
        let kind = node.lock().mode & TYPE;
        let (is_file, is_folder) = (kind == FILE, kind == FOLDER);
        if let Some(there) = self.nodes.get(&to) {
            if !replaces && (is_file || to_target.is_ok()) {
                return Err(StatusCode::Failure);
            }
            let there = there.lock();
            match (is_folder, there.is(FOLDER)) {
                _ if from == to => {
                    // The name can still be spelled in another way.
                    to.truncate(parent(&to).len());
                    to.extend([b"/", &name[..]].concat());
                    if from == to {
                        return Ok(());
                    }
                }
                _ if self.has_windows && there.mode & 0o200 == 0 => {
                    return Err(StatusCode::PermissionDenied);
                }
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
        let ends = [path, b"/"].concat()..[path, b"0"].concat();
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
        // To Windows a read-only folder is one that cannot be removed itself.
        let is_open = self.is_root || self.has_windows && inode.is(FOLDER);
        if is_open || inode.mode >> shift & bits == bits {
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
/// The name that Windows takes this one for. It can have another one all the
/// same, made by a program that goes around that.
fn trimmed(name: &[u8]) -> &[u8] {
    let end = name.iter().rposition(|byte| !b". ".contains(byte));
    end.map_or(name, |end| &name[..=end])
}

fn folded(name: &[u8]) -> String {
    String::from_utf8_lossy(name).to_lowercase()
}

fn parent(path: &[u8]) -> &[u8] {
    let end = path.iter().rposition(|byte| *byte == b'/');
    &path[..end.unwrap_or(0)]
}

fn now() -> u32 {
    let time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    time.unwrap().as_secs() as u32
}
