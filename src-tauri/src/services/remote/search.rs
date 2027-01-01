//! File name search below a folder on a server. Nothing is indexed, as on this
//! PC: the folders are read when somebody asks, up to the same limits. That goes
//! over the connection for files if there is one, so panes do not wait for it.
//! At most one search goes on.
use super::{
    RemoteHub,
    links::{Host, Links, Route},
    logins::Session,
    names::look,
    paths::ServerPath,
    sftp::{Names, Opened, Told, is_about_all, stat},
    windows::Junctions,
};
use crate::{
    domain::{remote::RemotePath, *},
    platform::worker::{End, Found, Query, RemoteRow, Results, compare_names, show_name},
};
use std::{
    collections::{HashMap, VecDeque},
    mem,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::{join, sync::oneshot, task::JoinSet, try_join};

/// How many times at once a folder is asked for more names.
const AT_ONCE: usize = 4;
/// How many folders can wait for their turn, and how many names can be in them. So
/// one that takes long hardly holds up the others.
const FOLDERS_AHEAD: usize = 1_024;
const NAMES_AHEAD: usize = 4 * MAX_SEARCH_VISITED;

pub struct RemoteSearch {
    hub: RemoteHub,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Of the newest search, also of one on this PC.
    generation: u64,
    current: Option<Current>,
    /// Somebody has given this one up already, and it has not begun yet.
    given_up: Option<SearchIdentity>,
}

struct Current {
    identity: SearchIdentity,
    results: Arc<Results>,
    /// The folder is there, or nobody waits for it any more.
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
        match self.given_up.take_if(|given_up| given_up == identity) {
            Some(_) => Err(Fault::new(FaultCode::Cancelled)),
            None => Ok(()),
        }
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
                counts: Arc::default(),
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
    /// can still be read. One that only comes after this does not begin.
    pub fn cancel(&self, identity: &SearchIdentity) {
        let mut state = self.lock();
        if let Ok(search) = state.search(identity) {
            search.searching = JoinSet::new();
            search.results.end(End::Cancelled);
            search.is_open = true;
        } else if identity.generation > state.generation {
            state.given_up = Some(identity.clone());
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
    counts: Arc<Counts>,
}

impl Search {
    async fn run(self, is_open: oneshot::Sender<Result<(), Fault>>) {
        let (mut links, reader, top) = match self.open().await {
            Ok(opened) => opened,
            Err(fault) => {
                let _ = is_open.send(Err(fault));
                return;
            }
        };
        let _ = is_open.send(Ok(()));
        let end = links.answer(&self.hub, self.walk(reader, top)).await;
        // Some of the folders can still be under way.
        links.leave();
        let end = end.unwrap_or_else(|fault| End::Failed(fault.code));
        self.results.end_after(self.counts.taken(), end);
    }

    async fn open(&self) -> Result<(Links, Reader, Opened), Fault> {
        let route = Route::only(Host::new(self.root.server()));
        let mut links = Links::to_look(&self.hub, &route).await?;
        let session = links.to()?.clone();
        let top = Opened::folder(session.clone(), self.root.path());
        let top = async { try_join!(top, Junctions::of(&session)) };
        let top = links.answer(&self.hub, session.patiently(top));
        let (top, junctions) = top.await?;
        let reader = Reader {
            session,
            junctions,
            query: self.query.clone(),
            results: self.results.clone(),
            counts: self.counts.clone(),
        };
        Ok((links, reader, top))
    }

    /// Breadth first, as on this PC: everything in a folder comes before what is
    /// in the folders inside it. Many of them are read at once, but each waits
    /// for its turn, so the same names are found every time.
    async fn walk(&self, reader: Reader, top: Opened) -> Result<End, Fault> {
        let counts = &*self.counts;
        let at_once = reader.session.budget.folders_at_once();
        let first = Folder {
            path: ServerPath::from(&self.root),
            shown: String::new(),
        };
        let mut waiting = VecDeque::new();
        let mut reading = JoinSet::new();
        reading.spawn(reader.clone().read(0, first, Some(top)));
        let mut begun = 1;
        // Those that were read, by their numbers, until it is their turn.
        let mut read = HashMap::new();
        loop {
            while let Some(Read {
                folder,
                inside,
                is_cut,
                fault,
            }) = read.remove(&counts.next())
            {
                let (number, room) = (counts.next(), counts.room());
                let is_full = inside.count > room;
                if is_cut && !is_full {
                    // There was no room for more at that time.
                    counts.forget(number);
                    reading.spawn(reader.clone().read(number, folder, None));
                    break;
                }
                counts.take();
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
                match fault {
                    Some(fault) if is_about_all(&fault) => return Err(fault),
                    Some(fault) if number == 0 && inside.count == 0 => return Err(fault),
                    Some(_) => self.results.skip(),
                    None => {}
                }
                waiting.extend(inside.folders.into_iter().map(|(_, folder)| folder));
            }
            while reading.len() < at_once
                && counts.has_room_for(begun)
                && let Some(folder) = waiting.pop_front()
            {
                reading.spawn(reader.clone().read(begun, folder, None));
                begun += 1;
            }
            match reading.join_next().await {
                Some(Ok((number, folder))) => read.insert(number, folder),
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

/// A folder that was read, as far as that was possible.
struct Read {
    folder: Folder,
    inside: Inside,
    /// Nobody has asked for the rest, as there was no room for it.
    is_cut: bool,
    /// Why the rest is missing.
    fault: Option<Fault>,
}

/// What it takes to read the folders of a search.
#[derive(Clone)]
struct Reader {
    session: Arc<Session>,
    /// On a server with Windows.
    junctions: Option<Junctions>,
    query: Arc<Query>,
    results: Arc<Results>,
    counts: Arc<Counts>,
}

impl Reader {
    /// Reads the folder with this number, and gives the number back. It can be
    /// `opened` already.
    async fn read(self, number: usize, folder: Folder, opened: Option<Opened>) -> (usize, Read) {
        let mut read = Read {
            folder,
            inside: Inside::default(),
            is_cut: false,
            fault: None,
        };
        let names = self.names(number, &mut read, opened);
        read.fault = self.session.budget.read(names).await.err();
        read.inside.sort();
        (number, read)
    }

    async fn names(
        &self,
        number: usize,
        read: &mut Read,
        opened: Option<Opened>,
    ) -> Result<(), Fault> {
        let opened = match opened {
            Some(opened) => opened,
            None => match self.session.patiently(self.open(&read.folder)).await? {
                Some(opened) => opened,
                None => return Ok(()),
            },
        };
        let told = self.all_names(number, read, opened).await;
        if read.folder.path.show() == "/" {
            self.leave_out_made_up(&mut read.inside).await?;
        }
        told
    }

    /// `None` for a junction. What is behind it belongs to another folder, or to
    /// one that the search came from.
    async fn open(&self, folder: &Folder) -> Result<Option<Opened>, Fault> {
        let opened = Opened::folder(self.session.clone(), &folder.path);
        match self.junctions {
            None => opened.await.map(Some),
            Some(junctions) if junctions.can_be_told() => {
                let is_one = junctions.is_one(&self.session, &folder.path);
                let (opened, is_one) = join!(biased; opened, is_one);
                match is_one? {
                    Some(true) => Ok(None),
                    _ => opened.map(Some),
                }
            }
            Some(_) => Err(Fault::new(FaultCode::UnsupportedProvider)),
        }
    }

    async fn all_names(&self, number: usize, read: &mut Read, opened: Opened) -> Result<(), Fault> {
        let mut names = Names::of(opened, AT_ONCE);
        // What was told before all came once more.
        let mut before = Inside::default();
        let mut scratch = String::new();
        while !read.is_cut {
            let told = match self.session.patiently(names.next()).await {
                Ok(told) => told,
                Err(fault) => {
                    if before.count > read.inside.count {
                        self.counts.forget(number);
                        self.counts.add(number, before.count);
                        read.inside = before;
                    }
                    return Err(fault);
                }
            };
            match told {
                None => break,
                Some(Told::Again) => {
                    self.counts.forget(number);
                    before = mem::take(&mut read.inside);
                }
                Some(Told::Names(rows)) => {
                    read.is_cut = self.counts.add(number, rows.len());
                    // Before it is their turn, so that somebody sees it go on.
                    self.results
                        .visit(self.counts.all().min(MAX_SEARCH_VISITED));
                    for row in rows {
                        let Read { folder, inside, .. } = read;
                        inside.add(row, folder, &self.query, &mut scratch);
                    }
                }
            }
        }
        Ok(())
    }

    /// Folders at the top of the server that Linux makes up. No file of anybody is
    /// in there, and they hardly have an end.
    async fn leave_out_made_up(&self, inside: &mut Inside) -> Result<(), Fault> {
        for (name, folder) in mem::take(&mut inside.folders) {
            match self.session.patiently(self.is_made_up(&name)).await {
                Ok(true) => {}
                Ok(false) => inside.folders.push((name, folder)),
                Err(fault) if is_about_all(&fault) => return Err(fault),
                // It may be one.
                Err(_) => inside.closed += 1,
            }
        }
        Ok(())
    }

    async fn is_made_up(&self, name: &str) -> Result<bool, Fault> {
        let (sign, kind) = match name {
            "proc" => ("self", EntryKind::Link),
            "sys" => ("kernel", EntryKind::Folder),
            "dev" => ("null", EntryKind::Unknown),
            _ => return Ok(false),
        };
        let sign = ServerPath::top().inside(name)?.inside(sign)?;
        let there = look(&self.session, &sign).await?;
        Ok(there.is_some_and(|there| stat(&there).kind == kind))
    }
}

/// Which folder has its turn, and how many names were told. Many folders are read
/// at once, but they count one after the other. All limits are here, except for
/// the one on results.
#[derive(Default)]
struct Counts(Mutex<Window>);

#[derive(Default)]
struct Window {
    /// How many names were in the folders that had their turn.
    taken: usize,
    /// The number of the next one, and how many names were told so far in that
    /// and in those after it.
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

    /// More names of a folder were told. Tells whether there is no room for the
    /// rest: the search seems to end there, or too many wait for their turn.
    fn add(&self, number: usize, count: usize) -> bool {
        let mut window = self.lock();
        *window.of(number) += count;
        let place = number - window.next;
        let until: usize = window.ahead.iter().take(place + 1).sum();
        let all: usize = window.ahead.iter().sum();
        window.taken + until > MAX_SEARCH_VISITED || (place > 0 && all > NAMES_AHEAD)
    }

    /// The names of a folder come once more.
    fn forget(&self, number: usize) {
        *self.lock().of(number) = 0;
    }

    /// The number of the folder whose turn it is.
    fn next(&self) -> usize {
        self.lock().next
    }

    /// How many names the search still looks at from there on.
    fn room(&self) -> usize {
        MAX_SEARCH_VISITED - self.taken()
    }

    /// The folder has had its turn.
    fn take(&self) {
        let mut window = self.lock();
        window.taken += window.ahead.pop_front().unwrap_or_default();
        window.next += 1;
    }

    /// How many names the search has looked at.
    fn taken(&self) -> usize {
        self.lock().taken.min(MAX_SEARCH_VISITED)
    }

    /// The same with those in folders that wait for their turn.
    fn all(&self) -> usize {
        let window = self.lock();
        window.taken + window.ahead.iter().sum::<usize>()
    }

    /// Whether the folder with this number may be read by now.
    fn has_room_for(&self, number: usize) -> bool {
        let is_near = number < self.next() + FOLDERS_AHEAD;
        is_near && self.all() <= MAX_SEARCH_VISITED
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domain::remote::ServerName,
        services::remote::in_memory::{Slow, hub},
    };
    use std::time::Duration;
    use tokio::time::{Instant, sleep};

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

    fn search_id(generation: u64) -> SearchIdentity {
        SearchIdentity {
            search_id: "search".into(),
            generation,
        }
    }

    async fn start(search: &RemoteSearch, query: &str) {
        let started = search.start(StartNameSearch {
            identity: search_id(1),
            root: "sftp://web/srv".into(),
            query: query.into(),
            exclude: Vec::new(),
        });
        started.await.unwrap();
    }

    fn read(search: &RemoteSearch) -> SearchBatch {
        let request = ReadNameSearch {
            identity: search_id(1),
            offset: 0,
        };
        search.read(request).unwrap().batch
    }

    /// There is only one connection, as for everybody who has typed a password.
    #[tokio::test(start_paused = true)]
    async fn a_search_lets_go_of_a_silent_connection_that_panes_need() {
        let server = ServerName::parse("web").unwrap();
        let files = Slow {
            entries: 30,
            mode: 0o100_644,
            names: (10, Duration::from_millis(100)),
            silent_from: Some(3),
            ..Slow::default()
        };
        let (hub, _data) = hub(&server, files).await;
        let search = RemoteSearch::new(hub.clone());
        let began = Instant::now();
        start(&search, "entry").await;

        while read(&search).status == SearchStatus::Running {
            sleep(Duration::from_millis(100)).await;
        }

        assert!(began.elapsed() < Duration::from_secs(9));
        let end = read(&search);
        assert_eq!(end.fault, Some(FaultCode::Timeout));
        // All that was told stays.
        assert_eq!((end.total, end.visited), (20, 20));
        sleep(Duration::from_secs(11)).await;
        assert!(hub.connected(&server).is_none());
    }

    /// They want to read a folder too, and the search has very many.
    #[tokio::test(start_paused = true)]
    async fn others_only_wait_for_the_folders_that_are_being_read() {
        let server = ServerName::parse("web").unwrap();
        let folders = Slow {
            entries: 10,
            mode: 0o040_755,
            names: (10, Duration::from_millis(100)),
            ..Slow::default()
        };
        let (hub, _data) = hub(&server, folders).await;
        let search = RemoteSearch::new(hub.clone());
        start(&search, "nothing").await;
        sleep(Duration::from_secs(5)).await;
        assert_eq!(read(&search).status, SearchStatus::Running);

        let session = hub.connected(&server).unwrap();
        let began = Instant::now();
        session.budget.read(async {}).await;

        let waited = began.elapsed();
        assert!(waited <= Duration::from_millis(200), "{waited:?}");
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

        // The first one is told once more, and then it has fewer.
        counts.forget(0);
        counts.take();
        assert!(!counts.add(1, 0));
        counts.forget(2);
        assert_eq!((counts.taken(), counts.all()), (0, half + 1));
        counts.take();
        assert_eq!((counts.taken(), counts.room()), (half + 1, half - 1));
        assert!(!counts.add(2, half - 1));
        assert!(counts.add(3, 1));
    }

    #[test]
    fn no_more_folders_are_read_ahead_while_one_takes_long() {
        let counts = Counts::default();
        assert!(counts.has_room_for(FOLDERS_AHEAD - 1));
        assert!(!counts.has_room_for(FOLDERS_AHEAD));
        counts.take();
        assert!(counts.has_room_for(FOLDERS_AHEAD));

        counts.add(5, MAX_SEARCH_VISITED);
        assert!(counts.has_room_for(6));
        counts.add(1, 1);
        assert!(!counts.has_room_for(6));
    }

    /// Those at the end do not know how many names are before them, so each of
    /// them could be told as many as the whole search looks at.
    #[test]
    fn no_more_names_are_told_ahead_while_one_folder_takes_long() {
        let counts = Counts::default();
        let mut told = 0;
        for number in (1..32).rev() {
            while !counts.add(number, 100) {
                told += 100;
            }
        }
        assert!(told <= NAMES_AHEAD, "{told}");
        // The one whose turn it is has all the room that there is.
        assert!(!counts.add(0, MAX_SEARCH_VISITED));
        assert!(counts.add(0, 1));
    }
}
