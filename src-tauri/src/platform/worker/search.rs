//! File name search under one folder. Nothing is indexed: a thread of this
//! process reads the folders breadth-first when asked and stops at fixed
//! limits. The request loop only reads what the thread has gathered, so a
//! folder read that never returns leaves the worker answering until its
//! owner ends the process.
use super::{Listing, entry::StoredEntry, remote::RemoteRow};
use crate::domain::*;
use std::{
    collections::VecDeque,
    fs::{self, DirEntry, ReadDir},
    io, mem,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
};

/// Entries between two looks at the cancel flag inside one folder.
const CANCEL_CHECK_INTERVAL: usize = 256;
/// A match whose reply row would be larger than this is left out, so every
/// kept match fits a reply frame. No path Windows accepts comes near it.
const MAX_ITEM_WIRE_BYTES: usize = (MAX_FRAME - 4096) / 2;

#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub(super) visited: usize,
    pub(super) results: usize,
}

impl Limits {
    pub(super) const PRODUCT: Self = Self {
        visited: MAX_SEARCH_VISITED,
        results: MAX_SEARCH_RESULTS,
    };
}

/// Lower case, one character at a time, so a name and a query always fold
/// the same way wherever a letter stands in its word.
fn fold(text: &str, folded: &mut String) {
    folded.clear();
    for character in text.chars() {
        for lower in character.to_lowercase() {
            folded.push(if lower == 'ς' { 'σ' } else { lower });
        }
    }
}

/// What a search looks for, and where it does not.
pub(crate) struct Query {
    matcher: Matcher,
    /// Folded folder names that are neither reported nor entered.
    exclude: Vec<String>,
}

impl Query {
    pub(crate) fn new(query: &str, exclude: &[String]) -> Self {
        let exclude = exclude
            .iter()
            .map(|name| {
                let mut folded = String::new();
                fold(name, &mut folded);
                folded
            })
            .collect();
        Self {
            matcher: Matcher::new(query),
            exclude,
        }
    }

    /// Whether the name matches, or `None` for a folder that is left out.
    /// `scratch` is reused between names so no name allocates on its own.
    pub(crate) fn look(&self, name: &str, is_folder: bool, scratch: &mut String) -> Option<bool> {
        let matched = self.matcher.matches(name, scratch);
        // `scratch` now holds the folded name.
        let is_left_out = is_folder && self.exclude.iter().any(|excluded| excluded == scratch);
        (!is_left_out).then_some(matched)
    }
}

/// Decides whether an entry's own name matches the query, ignoring case.
enum Matcher {
    /// The name contains this text.
    Contains(String),
    /// The whole name fits this pattern: `*` is any run of characters, `?`
    /// is exactly one.
    Pattern(String),
}

impl Matcher {
    fn new(query: &str) -> Self {
        let mut folded = String::new();
        fold(query, &mut folded);
        if query.contains(['*', '?']) {
            Self::Pattern(folded)
        } else {
            Self::Contains(folded)
        }
    }

    fn matches(&self, name: &str, scratch: &mut String) -> bool {
        fold(name, scratch);
        match self {
            Self::Contains(text) => scratch.contains(text.as_str()),
            Self::Pattern(pattern) => fits_pattern(pattern, scratch),
        }
    }
}

fn fits_pattern(pattern: &str, name: &str) -> bool {
    let mut pattern = pattern.chars();
    let mut name = name.chars();
    // Where to resume after the last `*`: the pattern after it, and the name
    // from which that rest was last tried.
    let mut star = None;
    loop {
        let mut rest = pattern.clone();
        match rest.next() {
            Some('*') => {
                pattern = rest;
                star = Some((pattern.clone(), name.clone()));
                continue;
            }
            Some(expected) => {
                let mut ahead = name.clone();
                if ahead
                    .next()
                    .is_some_and(|found| expected == '?' || expected == found)
                {
                    pattern = rest;
                    name = ahead;
                    continue;
                }
            }
            None if name.as_str().is_empty() => return true,
            None => {}
        }
        // Let the last `*` take one more character and try again.
        let Some((after_star, tried)) = &mut star else {
            return false;
        };
        if tried.next().is_none() {
            return false;
        }
        pattern = after_star.clone();
        name = tried.clone();
    }
}

/// One kept match. The name is the end of `path`.
pub(crate) struct Found {
    /// Relative to the root, separated by `\`, or by `/` on a server.
    path: Box<str>,
    name_start: usize,
    kind: EntryKind,
    modified_at_ms: Option<i64>,
    size_bytes: Option<u64>,
    entry_id: Option<String>,
}

impl Found {
    /// An entry of the folder that `prefix` names with a separator at its end.
    /// `None` when it would not fit a reply.
    fn new(prefix: &str, entry: Entry) -> Option<Self> {
        Self::with_id(prefix, entry, None)
    }

    fn with_id(prefix: &str, entry: Entry, entry_id: Option<String>) -> Option<Self> {
        let found = Self {
            path: format!("{prefix}{}", entry.name).into_boxed_str(),
            name_start: prefix.len(),
            kind: entry.kind,
            modified_at_ms: entry.modified_at_ms,
            size_bytes: entry.size_bytes,
            entry_id,
        };
        // Sized with the longest id a match can get.
        let is_too_large = found.path.len() > MAX_ITEM_WIRE_BYTES / 8
            && wire_bytes(&found.display(MAX_SEARCH_RESULTS))
                .is_ok_and(|size| size > MAX_ITEM_WIRE_BYTES);
        (!is_too_large).then_some(found)
    }

    /// The same for an entry of a folder on a server. Nobody can open one by
    /// its path that is `locked`, so it is not told what it is.
    pub(crate) fn on_server(prefix: &str, row: RemoteRow) -> Option<Self> {
        let mut entry = StoredEntry::from_server(row).display();
        if entry.remote.is_some_and(|told| told.locked) {
            (entry.kind, entry.size_bytes) = (EntryKind::Unknown, None);
        }
        let id = mem::take(&mut entry.id);
        let id = (id.len() <= MAX_ENTRY_ID).then_some(id);
        Self::with_id(prefix, entry, id)
    }

    pub(crate) fn name(&self) -> &str {
        &self.path[self.name_start..]
    }

    fn display(&self, index: usize) -> SearchItem {
        SearchItem {
            id: format!("r-{index}"),
            name: self.name().to_owned(),
            path: self.path.as_ref().to_owned(),
            kind: self.kind,
            modified_at_ms: self.modified_at_ms,
            size_bytes: self.size_bytes,
            entry_id: self.entry_id.clone(),
        }
    }
}

/// How a walk ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    Complete,
    Capped(SearchCapReason),
    Cancelled,
    Failed(FaultCode),
}

#[derive(Default)]
struct Gathered {
    results: Vec<Found>,
    end: Option<Ended>,
}

/// How a walk ended, and what it had counted by then.
struct Ended {
    end: End,
    visited: usize,
    skipped: usize,
}

/// What a walk has found, and how far it has come. It is read while the walk
/// goes on.
#[derive(Default)]
pub(crate) struct Results {
    visited: AtomicUsize,
    skipped: AtomicUsize,
    /// Held only to add one match or to copy a page out, never across a
    /// folder read.
    gathered: Mutex<Gathered>,
}

impl Results {
    fn gathered(&self) -> MutexGuard<'_, Gathered> {
        self.gathered.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// So many entries were looked at by now. It never goes back.
    pub(crate) fn visit(&self, visited: usize) {
        self.visited.fetch_max(visited, Ordering::AcqRel);
    }

    /// A folder could not be read, or not to its end.
    pub(crate) fn skip(&self) {
        self.skipped.fetch_add(1, Ordering::AcqRel);
    }

    /// Adds one match. `Some` when that reached the limit or could not be done.
    pub(crate) fn add(&self, found: Found, limit: usize) -> Option<End> {
        let mut gathered = self.gathered();
        if let Some(ended) = &gathered.end {
            return Some(ended.end);
        }
        if gathered.results.try_reserve(1).is_err() {
            return Some(End::Failed(FaultCode::ResourceLimit));
        }
        gathered.results.push(found);
        (gathered.results.len() >= limit).then_some(End::Capped(SearchCapReason::ResultLimit))
    }

    /// The first end counts. Whoever still works on it changes nothing any more.
    pub(crate) fn end(&self, end: End) {
        self.end_after(self.visited.load(Ordering::Acquire), end);
    }

    /// The same for a walk in which only so many of the entries count.
    pub(crate) fn end_after(&self, visited: usize, end: End) {
        let skipped = self.skipped.load(Ordering::Acquire);
        self.gathered().end.get_or_insert(Ended {
            end,
            visited,
            skipped,
        });
    }

    /// The matches from `offset` on, as many as one reply holds, and how far
    /// the walk has come.
    pub(crate) fn page(&self, offset: usize) -> Result<SearchBatch, Fault> {
        let gathered = self.gathered();
        let total = gathered.results.len();
        if offset > total {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        let mut items = Vec::new();
        let mut bytes = 0;
        for (index, found) in gathered
            .results
            .iter()
            .enumerate()
            .skip(offset)
            .take(SEARCH_PAGE_SIZE)
        {
            let item = found.display(index);
            let size = wire_bytes(&item)?;
            if bytes + size > MAX_FRAME - 4096 {
                break;
            }
            bytes += size;
            items.push(item);
        }
        let (end, visited, skipped_directories) = match &gathered.end {
            Some(ended) => (Some(ended.end), ended.visited, ended.skipped),
            None => (
                None,
                self.visited.load(Ordering::Acquire),
                self.skipped.load(Ordering::Acquire),
            ),
        };
        let (status, cap_reason, fault) = match end {
            None => (SearchStatus::Running, None, None),
            Some(End::Complete) => (SearchStatus::Complete, None, None),
            Some(End::Capped(reason)) => (SearchStatus::Capped, Some(reason), None),
            Some(End::Cancelled) => (SearchStatus::Cancelled, None, None),
            Some(End::Failed(code)) => (SearchStatus::Error, None, Some(code)),
        };
        Ok(SearchBatch {
            offset,
            items,
            total,
            visited,
            skipped_directories,
            status,
            cap_reason,
            fault,
        })
    }
}

#[derive(Default)]
struct Shared {
    cancel: AtomicBool,
    results: Results,
}

/// Records an end for a walk that stops without one (a panic).
struct EndGuard(Arc<Shared>);

impl Drop for EndGuard {
    fn drop(&mut self) {
        self.0.results.end(End::Failed(FaultCode::InvalidState));
    }
}

/// A running or finished search. Dropping it tells the walk to stop; the
/// thread is not waited for, since it may be inside a folder read.
pub(super) struct Search {
    shared: Arc<Shared>,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Search {
    /// Opens `root` here, so a root that cannot be read is the caller's
    /// fault to report, then walks it on a thread of its own.
    pub(super) fn start(
        root: AbsolutePath,
        query: &str,
        exclude: &[String],
        limits: Limits,
    ) -> Result<Self, Fault> {
        validate_search_terms(query, exclude)?;
        let first = fs::read_dir(root.as_path()).map_err(root_fault)?;
        let walk = Walk::new(root.into_boxed_path(), query, exclude, limits);
        let shared = walk.shared.clone();
        thread::Builder::new()
            .name("name-search".into())
            .spawn(move || walk.run(first))
            .map_err(|_| Fault::new(FaultCode::ResourceLimit))?;
        Ok(Self { shared })
    }

    pub(super) fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::Release);
    }

    pub(super) fn read(&self, offset: usize) -> Result<SearchBatch, Fault> {
        self.shared.results.page(offset)
    }
}

fn wire_bytes(item: &SearchItem) -> Result<usize, Fault> {
    serde_json::to_vec(item)
        .map(|encoded| encoded.len())
        .map_err(|_| Fault::new(FaultCode::ProtocolError))
}

fn root_fault(error: io::Error) -> Fault {
    if error.kind() == io::ErrorKind::NotADirectory {
        return Fault::new(FaultCode::InvalidPath);
    }
    error.into()
}

/// Whether the walk may read the folder behind `item`. A link is never
/// followed; on Windows no reparse point of any kind is.
fn enterable(item: &DirEntry, file_type: &io::Result<fs::FileType>) -> bool {
    if !file_type
        .as_ref()
        .is_ok_and(|file_type| file_type.is_dir() && !file_type.is_symlink())
    {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        // The directory record already holds the attributes; no extra read.
        item.metadata()
            .is_ok_and(|metadata| metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
    }
    #[cfg(not(windows))]
    {
        let _ = item;
        true
    }
}

/// `folder` as the reply shows it: every part followed by `\`.
fn display_prefix(folder: &Path) -> String {
    let mut prefix = String::new();
    for part in folder.iter() {
        prefix.push_str(&part.to_string_lossy());
        prefix.push('\\');
    }
    prefix
}

pub(super) struct Walk {
    root: Box<Path>,
    query: Query,
    limits: Limits,
    shared: Arc<Shared>,
    visited: usize,
}

impl Walk {
    pub(super) fn new(root: Box<Path>, query: &str, exclude: &[String], limits: Limits) -> Self {
        Self {
            root,
            query: Query::new(query, exclude),
            limits,
            shared: Arc::default(),
            visited: 0,
        }
    }

    /// Walks from the already opened root and records how the walk ended.
    pub(super) fn run(mut self, first: ReadDir) {
        let guard = EndGuard(self.shared.clone());
        let end = self.walk(first);
        self.shared.results.end(end);
        drop(guard);
    }

    fn cancelled(&self) -> bool {
        self.shared.cancel.load(Ordering::Acquire)
    }

    /// Breadth first: every entry of a folder before any folder inside it.
    fn walk(&mut self, first: ReadDir) -> End {
        // Folders still to read, relative to the root. Only folders wait
        // here, so the limit on visited entries bounds it too.
        let mut waiting: VecDeque<PathBuf> = VecDeque::new();
        let mut scratch = String::new();
        let mut next = Some((PathBuf::new(), first));
        loop {
            let (folder, reader) = match next.take() {
                Some(opened) => opened,
                None => {
                    let Some(folder) = waiting.pop_front() else {
                        return End::Complete;
                    };
                    // Asked before every folder read, and again every few
                    // hundred entries inside one.
                    if self.cancelled() {
                        return End::Cancelled;
                    }
                    match fs::read_dir(self.root.join(&folder)) {
                        Ok(reader) => (folder, reader),
                        Err(_) => {
                            self.shared.results.skip();
                            continue;
                        }
                    }
                }
            };
            if let Some(end) = self.read_folder(&folder, reader, &mut waiting, &mut scratch) {
                return end;
            }
        }
    }

    /// Looks at every entry of one folder. `Some` ends the whole walk.
    fn read_folder(
        &mut self,
        folder: &Path,
        reader: ReadDir,
        waiting: &mut VecDeque<PathBuf>,
        scratch: &mut String,
    ) -> Option<End> {
        let mut prefix = None;
        for item in reader {
            let Ok(item) = item else {
                // The rest of this folder is unknown; the walk goes on.
                self.shared.results.skip();
                return None;
            };
            // Checked before the entry counts, so a tree of exactly the
            // limit still ends as complete.
            if self.visited == self.limits.visited {
                return Some(End::Capped(SearchCapReason::VisitedLimit));
            }
            self.visited += 1;
            self.shared.results.visit(self.visited);
            if self.visited.is_multiple_of(CANCEL_CHECK_INTERVAL) && self.cancelled() {
                return Some(End::Cancelled);
            }
            let name = item.file_name();
            let file_type = item.file_type();
            let is_folder = file_type
                .as_ref()
                .is_ok_and(|file_type| file_type.is_dir() && !file_type.is_symlink());
            let Some(matched) = self.query.look(&name.to_string_lossy(), is_folder, scratch) else {
                continue;
            };
            if matched {
                let prefix = prefix.get_or_insert_with(|| display_prefix(folder));
                if let Some(end) = self.keep(&item, prefix) {
                    return Some(end);
                }
            }
            if enterable(&item, &file_type) {
                waiting.push_back(folder.join(&name));
            }
        }
        None
    }

    /// Adds one match. `Some` when that reached a limit or could not be done.
    fn keep(&self, item: &DirEntry, prefix: &str) -> Option<End> {
        // The same values a listing shows, from the same directory record.
        let found = Found::new(prefix, StoredEntry::from_dir_entry(item).display())?;
        self.shared.results.add(found, self.limits.results)
    }
}

impl Listing {
    pub(super) fn search_open(
        &mut self,
        path: String,
        query: &str,
        exclude: &[String],
    ) -> Result<SearchBatch, Fault> {
        // The search before this one stops reading before the new one starts.
        self.search = None;
        let search = Search::start(AbsolutePath::new(path)?, query, exclude, Limits::PRODUCT)?;
        let batch = search.read(0)?;
        self.search = Some(search);
        Ok(batch)
    }

    pub(super) fn search_read(&self, offset: usize) -> Result<SearchBatch, Fault> {
        self.search
            .as_ref()
            .ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?
            .read(offset)
    }
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
