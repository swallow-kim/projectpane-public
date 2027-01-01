//! File name search below a folder on a server. Nothing is indexed, as on this
//! PC: the folders are read when somebody asks, up to the same limits. That goes
//! over the connection for files if there is one, so panes do not wait for it.
//! At most one search goes on.
use super::{
    RemoteHub,
    links::{Host, Links, Route},
    logins::Session,
    paths::ServerPath,
    sftp::{Names, Opened, Told, is_about_all, stat},
};
use crate::{
    domain::{remote::RemotePath, *},
    platform::worker::{End, Found, Query, RemoteRow, Results, compare_names, show_name},
};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::{sync::oneshot, task::JoinSet};

/// How many folders are read at once, and how many times at once each of them is
/// asked for more names.
const FOLDERS: usize = 32;
const AT_ONCE: usize = 4;

pub struct RemoteSearch {
    hub: RemoteHub,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Of the newest search, also of one on this PC.
    generation: u64,
    current: Option<Current>,
}

struct Current {
    identity: SearchIdentity,
    results: Arc<Results>,
    /// The folder is there.
    is_open: bool,
    /// One task. The search ends when this is dropped.
    searching: JoinSet<()>,
}

impl State {
    /// Ends the search before this one.
    fn advance_to(&mut self, identity: &SearchIdentity) -> Result<(), Fault> {
        if identity.generation <= self.generation {
            return Err(Fault::new(FaultCode::StaleRequest));
        }
        self.generation = identity.generation;
        self.current = None;
        Ok(())
    }

    fn search(&mut self, identity: &SearchIdentity) -> Result<&mut Current, Fault> {
        let current = self.current.as_mut();
        let current = current.filter(|current| current.identity == *identity);
        current.ok_or_else(|| Fault::new(FaultCode::StaleRequest))
    }
}

impl RemoteSearch {
    pub fn new(hub: RemoteHub) -> Self {
        Self {
            hub,
            state: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a search, and answers once its folder is open. It connects to the
    /// server if that needs nobody and has not failed before.
    pub async fn start(&self, request: StartNameSearch) -> Result<SearchReply, Fault> {
        let StartNameSearch {
            identity,
            root,
            query,
            exclude,
        } = request;
        identity.validate()?;
        validate_search_terms(&query, &exclude)?;
        let root = RemotePath::parse(&root);
        let root = root.ok_or_else(|| Fault::new(FaultCode::InvalidPath))??;
        let (tell, is_open) = oneshot::channel();
        {
            let mut state = self.lock();
            state.advance_to(&identity)?;
            let results = Arc::<Results>::default();
            let search = Search {
                hub: self.hub.clone(),
                root,
                query: Arc::new(Query::new(&query, &exclude)),
                results: results.clone(),
            };
            let mut searching = JoinSet::new();
            searching.spawn(search.run(tell));
            state.current = Some(Current {
                identity: identity.clone(),
                results,
                is_open: false,
                searching,
            });
        }
        let opened = is_open.await;
        {
            let mut state = self.lock();
            let search = state.search(&identity)?;
            match opened {
                Ok(Ok(())) => search.is_open = true,
                Ok(Err(fault)) => {
                    state.current = None;
                    return Err(fault);
                }
                Err(_) => return Err(Fault::new(FaultCode::Cancelled)),
            }
        }
        self.read(ReadNameSearch {
            identity,
            offset: 0,
        })
    }

    /// The matches from `offset` on, and how far the search is.
    pub fn read(&self, request: ReadNameSearch) -> Result<SearchReply, Fault> {
        let ReadNameSearch { identity, offset } = request;
        identity.validate()?;
        if offset > MAX_SEARCH_RESULTS {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        let results = {
            let mut state = self.lock();
            let search = state.search(&identity)?;
            if !search.is_open {
                return Err(Fault::new(FaultCode::Busy));
            }
            if search.searching.try_join_next().is_some() {
                // The first end counts, so this only is one when it broke off.
                search.results.end(End::Failed(FaultCode::InvalidState));
            }
            search.results.clone()
        };
        let batch = results.page(offset)?;
        Ok(SearchReply { identity, batch })
    }

    /// Ends the search of `identity` if it is the current one. What it has found
    /// can still be read.
    pub fn cancel(&self, identity: &SearchIdentity) {
        if let Ok(search) = self.lock().search(identity) {
            search.searching = JoinSet::new();
            search.results.end(End::Cancelled);
        }
    }

    /// A search on this PC takes the place of the one here.
    pub fn leave(&self, identity: &SearchIdentity) -> Result<(), Fault> {
        identity.validate()?;
        self.lock().advance_to(identity)
    }

    pub fn has(&self, identity: &SearchIdentity) -> bool {
        self.lock().search(identity).is_ok()
    }
}

struct Search {
    hub: RemoteHub,
    root: RemotePath,
    query: Arc<Query>,
    results: Arc<Results>,
}

impl Search {
    async fn run(self, is_open: oneshot::Sender<Result<(), Fault>>) {
        let (mut links, top) = match self.open().await {
            Ok(opened) => opened,
            Err(fault) => {
                let _ = is_open.send(Err(fault));
                return;
            }
        };
        let _ = is_open.send(Ok(()));
        let end = links.answer(&self.hub, self.walk(top)).await;
        // Some of the folders can still be under way.
        links.leave();
        let end = end.unwrap_or_else(|fault| End::Failed(fault.code));
        self.results.end(end);
    }

    async fn open(&self) -> Result<(Links, Opened), Fault> {
        let route = Route::only(Host::new(self.root.server()));
        let mut links = Links::to_work(&self.hub, &route).await?;
        let top = Opened::folder(links.to()?.clone(), self.root.path());
        let top = links.answer(&self.hub, top).await?;
        Ok((links, top))
    }

    /// Breadth first, as on this PC: everything in a folder comes before what is
    /// in the folders inside it. Many of them are read at once, but each waits
    /// for its turn, so the same names are found every time.
    async fn walk(&self, top: Opened) -> Result<End, Fault> {
        let reader = Reader {
            session: top.session.clone(),
            query: self.query.clone(),
            results: self.results.clone(),
            counts: Arc::default(),
        };
        let first = Folder {
            path: ServerPath::from(&self.root),
            shown: String::new(),
        };
        let mut waiting = VecDeque::new();
        let mut reading = JoinSet::new();
        reading.spawn(reader.clone().read(0, first, Some(top)));
        // Those that were read, by their numbers, until it is their turn.
        let mut read = HashMap::new();
        let (mut begun, mut next, mut visited) = (1, 0, 0);
        loop {
            while let Some(inside) = read.remove(&next) {
                next += 1;
                let inside: Inside = match inside {
                    Ok(inside) => inside,
                    Err(fault) if next == 1 || is_about_all(&fault) => return Err(fault),
                    Err(_) => {
                        self.results.skip();
                        reader.counts.take(0);
                        continue;
                    }
                };
                reader.counts.take(inside.count);
                let room = MAX_SEARCH_VISITED - visited;
                let is_full = inside.is_cut || inside.count > room;
                visited += inside.count.min(room);
                (0..inside.closed).for_each(|_| self.results.skip());
                for (place, found) in inside.matches {
                    if place < room
                        && let Some(end) = self.results.add(found, MAX_SEARCH_RESULTS)
                    {
                        return Ok(end);
                    }
                }
                if is_full {
                    return Ok(End::Capped(SearchCapReason::VisitedLimit));
                }
                waiting.extend(inside.folders.into_iter().map(|(_, folder)| folder));
            }
            while reading.len() < FOLDERS
                && reader.counts.all() <= MAX_SEARCH_VISITED
                && let Some(folder) = waiting.pop_front()
            {
                reading.spawn(reader.clone().read(begun, folder, None));
                begun += 1;
            }
            match reading.join_next().await {
                Some(Ok((number, inside))) => read.insert(number, inside),
                Some(Err(_)) => return Err(Fault::new(FaultCode::IoError)),
                None => return Ok(End::Complete),
            };
        }
    }
}

/// A folder in the way of a search.
struct Folder {
    path: ServerPath,
    /// Its place below the first one, with a `/` at the end.
    shown: String,
}

/// What was found in one.
#[derive(Default)]
struct Inside {
    /// With their places in what the server has told.
    matches: Vec<(usize, Found)>,
    /// With their names.
    folders: Vec<(String, Folder)>,
    /// How many folders nobody can enter.
    closed: usize,
    count: usize,
    /// The search ends here at the latest, so the rest was not read.
    is_cut: bool,
}

impl Inside {
    fn add(&mut self, row: RemoteRow, around: &Folder, query: &Query, scratch: &mut String) {
        let place = self.count;
        self.count += 1;
        let (name, is_locked) = show_name(&row.name);
        let is_folder = row.stat.kind == EntryKind::Folder;
        let Some(is_match) = query.look(&name, is_folder, scratch) else {
            return;
        };
        if is_folder {
            match around.path.inside(row.name.clone()) {
                Ok(path) if !is_locked => {
                    let shown = format!("{}{name}/", around.shown);
                    self.folders.push((name, Folder { path, shown }));
                }
                _ => self.closed += 1,
            }
        }
        if is_match && let Some(found) = Found::on_server(&around.shown, row) {
            self.matches.push((place, found));
        }
    }

    /// Servers tell names in no order.
    fn sort(&mut self) {
        let Self {
            matches, folders, ..
        } = self;
        matches.sort_by(|(_, one), (_, other)| compare_names(one.name(), other.name()));
        folders.sort_by(|(one, _), (other, _)| compare_names(one, other));
    }
}

/// What it takes to read the folders of a search.
#[derive(Clone)]
struct Reader {
    session: Arc<Session>,
    query: Arc<Query>,
    results: Arc<Results>,
    counts: Arc<Counts>,
}

impl Reader {
    /// Reads the folder with this number, and gives the number back. It can be
    /// `opened` already.
    async fn read(
        self,
        number: usize,
        folder: Folder,
        opened: Option<Opened>,
    ) -> (usize, Result<Inside, Fault>) {
        let inside = self.inside(number, &folder, opened);
        (number, self.session.budget.read(inside).await)
    }

    async fn inside(
        &self,
        number: usize,
        folder: &Folder,
        opened: Option<Opened>,
    ) -> Result<Inside, Fault> {
        let opened = match opened {
            Some(opened) => opened,
            None => Opened::folder(self.session.clone(), &folder.path).await?,
        };
        let mut names = Names::of(opened, AT_ONCE);
        let (mut inside, mut scratch) = (Inside::default(), String::new());
        while !inside.is_cut
            && let Some(told) = names.next().await?
        {
            let Told::Names(rows) = told else {
                self.counts.forget(number);
                inside = Inside::default();
                continue;
            };
            inside.is_cut = self.counts.add(number, rows.len());
            // Before it is their turn, so that somebody sees it go on.
            let all = self.counts.all().min(MAX_SEARCH_VISITED);
            self.results.visit(all);
            for row in rows {
                inside.add(row, folder, &self.query, &mut scratch);
            }
        }
        if folder.path.show() == "/" {
            let mut real = Vec::new();
            for (name, inner) in inside.folders {
                if !self.is_made_up(&name).await {
                    real.push((name, inner));
                }
            }
            inside.folders = real;
        }
        inside.sort();
        Ok(inside)
    }

    /// Whether a folder at the top of the server is one that Linux makes up. No
    /// file of anybody is in there, and it hardly has an end.
    async fn is_made_up(&self, name: &str) -> bool {
        let (sign, kind) = match name {
            "proc" => ("/proc/self", EntryKind::Link),
            "sys" => ("/sys/kernel", EntryKind::Folder),
            "dev" => ("/dev/null", EntryKind::Unknown),
            _ => return false,
        };
        let told = self.session.sftp.lstat(sign).await;
        told.is_ok_and(|told| stat(&told.attrs).kind == kind)
    }
}

/// How many names were read so far. Many folders are read at once, but they count
/// one after the other.
#[derive(Default)]
struct Counts(Mutex<Window>);

#[derive(Default)]
struct Window {
    /// In all folders that had their turn.
    taken: usize,
    /// The number of the next one, and what was read so far in that and in those
    /// after it.
    next: usize,
    ahead: VecDeque<usize>,
}

impl Window {
    fn of(&mut self, number: usize) -> &mut usize {
        let place = number - self.next;
        if self.ahead.len() <= place {
            self.ahead.resize(place + 1, 0);
        }
        &mut self.ahead[place]
    }
}

impl Counts {
    fn lock(&self) -> MutexGuard<'_, Window> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds some to a folder. Tells whether the search ends there at the latest,
    /// as it does not get beyond so many.
    fn add(&self, number: usize, count: usize) -> bool {
        let mut window = self.lock();
        *window.of(number) += count;
        let until = window.ahead.iter().take(number - window.next + 1);
        window.taken + until.sum::<usize>() > MAX_SEARCH_VISITED
    }

    /// The names of a folder come once more.
    fn forget(&self, number: usize) {
        *self.lock().of(number) = 0;
    }

    /// The next folder had its turn, and so many names were in it.
    fn take(&self, count: usize) {
        let mut window = self.lock();
        window.ahead.pop_front();
        window.taken += count;
        window.next += 1;
    }

    fn all(&self) -> usize {
        let window = self.lock();
        window.taken + window.ahead.iter().sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domain::remote::ServerName,
        services::remote::in_memory::{Slow, hub},
    };

    #[tokio::test]
    async fn a_search_that_has_broken_off_is_not_said_to_go_on() {
        let server = ServerName::parse("web").unwrap();
        let (hub, _data) = hub(&server, Slow::default()).await;
        let search = RemoteSearch::new(hub);
        let identity = SearchIdentity {
            search_id: "search".into(),
            generation: 1,
        };
        let mut searching = JoinSet::new();
        let walk = searching.spawn(async { panic!("a fault of ours") });
        search.lock().current = Some(Current {
            identity: identity.clone(),
            results: Arc::default(),
            is_open: true,
            searching,
        });
        while !walk.is_finished() {
            tokio::task::yield_now().await;
        }

        let read = search.read(ReadNameSearch {
            identity,
            offset: 0,
        });

        let batch = read.unwrap().batch;
        assert_eq!(batch.status, SearchStatus::Error);
        assert_eq!(batch.fault, Some(FaultCode::InvalidState));
    }

    #[test]
    fn a_folder_is_cut_when_those_before_it_have_as_many_names_as_are_looked_at() {
        let counts = Counts::default();
        let half = MAX_SEARCH_VISITED / 2;

        assert!(!counts.add(1, half));
        assert!(!counts.add(0, half));
        // Those that come later do not count for it.
        assert!(counts.add(2, 1));
        assert!(!counts.add(0, 0));
        assert!(counts.add(1, 1));
        assert_eq!(counts.all(), 2 * half + 2);

        // The first one has failed, or is told once more.
        counts.take(0);
        assert!(!counts.add(1, 0));
        counts.forget(2);
        assert_eq!(counts.all(), half + 1);
        counts.take(half + 1);
        assert!(!counts.add(2, half - 1));
        assert!(counts.add(3, 1));
    }
}
