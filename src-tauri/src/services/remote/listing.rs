//! The folders on servers that the panes show. One listing per pane, as with
//! the folders of this PC, but the app reads these itself: a request that gets
//! no answer blocks nothing, and it can be given up.
use super::{
    Awaited, ConnectHow, QUICK_ANSWER, RemoteHub,
    logins::Session,
    paths::ServerPath,
    sftp::{self, IN_VAIN, Names, Opened, Told, is_about_all, stat},
};
use crate::{
    domain::{remote::RemotePath, *},
    platform::worker::{Listing, Pushed, RemoteStat, RemoteTarget},
};
use std::{
    mem,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    sync::{Mutex as AsyncMutex, watch},
    task::{JoinSet, spawn_blocking},
    time::{Instant, timeout, timeout_at},
};

/// How many times at once a folder is asked for more names, and how many links
/// are followed at first.
const AT_ONCE: usize = 8;
/// How many links are followed at once by a server that is quick.
const LINKS_AT_ONCE: usize = 256;
/// As long as a folder waits for the next link to be followed.
const LINK: Duration = Duration::from_secs(3);
/// As long as it waits for all of them. The others stay links until they are
/// opened.
const LINKS: Duration = Duration::from_secs(10);
/// As long as an answer to the window waits for a folder to be complete.
const SLICE: Duration = Duration::from_millis(50);

pub struct RemoteListings {
    hub: RemoteHub,
    panes: Mutex<[Pane; 4]>,
}

#[derive(Default)]
struct Pane {
    /// Of the newest listing in the pane, also of one of this PC.
    generation: u64,
    open: Option<Open>,
    /// The same folder as it was read before. It stays until `open` is
    /// complete, so that the pane has something when that fails.
    before: Option<Open>,
}

struct Open {
    identity: Identity,
    folder: RemotePath,
    rows: Rows,
    progress: watch::Receiver<Progress>,
    /// The window was told so, and can come back to it.
    is_complete: bool,
    /// One task. It ends when this is dropped.
    _reading: JoinSet<()>,
}

type Rows = Arc<AsyncMutex<Listing>>;

#[derive(Default)]
struct Progress {
    has_rows: bool,
    end: Option<Result<(), Fault>>,
}

impl Pane {
    fn advance_to(&mut self, identity: &Identity) -> Result<(), Fault> {
        if identity.generation <= self.generation {
            return Err(Fault::new(FaultCode::StaleRequest));
        }
        self.generation = identity.generation;
        Ok(())
    }

    fn show(&mut self, new: Open) {
        let before = [self.open.take(), self.before.take()];
        let is_usable = |old: &Open| old.folder == new.folder && old.is_complete;
        self.before = before.into_iter().flatten().find(is_usable);
        self.open = Some(new);
    }
}

impl RemoteListings {
    pub fn new(hub: RemoteHub) -> Self {
        Self {
            hub,
            panes: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, [Pane; 4]> {
        self.panes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends what the pane shows, as something newer takes its place.
    pub fn leave(&self, identity: &Identity) -> Result<(), Fault> {
        identity.validate()?;
        let pane = &mut self.lock()[identity.pane];
        pane.advance_to(identity)?;
        (pane.open, pane.before) = (None, None);
        Ok(())
    }

    /// Gives the first rows as soon as there are some, or everything if that
    /// takes hardly longer. With `again` it connects to the server even if that
    /// did not work the last time.
    ///
    /// Another listing of the same folder can be used until this one is
    /// complete, and also after it has failed.
    pub async fn start(
        &self,
        identity: Identity,
        folder: RemotePath,
        view: ListingView,
        again: bool,
    ) -> Result<Reply, Fault> {
        identity.validate()?;
        let rows = Arc::new(AsyncMutex::new(Listing::on_server(folder.clone(), view)?));
        let (tell, mut progress) = watch::channel(Progress::default());
        {
            let pane = &mut self.lock()[identity.pane];
            pane.advance_to(&identity)?;
            let mut reading = JoinSet::new();
            let source = Source {
                hub: self.hub.clone(),
                folder: folder.clone(),
                again,
            };
            reading.spawn(read_folder(source, rows.clone(), tell));
            pane.show(Open {
                identity: identity.clone(),
                folder,
                rows,
                progress: progress.clone(),
                is_complete: false,
                _reading: reading,
            });
        }
        let first = progress.wait_for(|now| now.has_rows || now.end.is_some());
        first.await.map_err(|_| Fault::new(FaultCode::Cancelled))?;
        self.wait_a_little(&identity).await?;
        let limit = DISPLAY_PAGE_SIZE;
        self.ask(identity, Request::Window { offset: 0, limit })
            .await
    }

    /// The rows from `offset` on, or without one how far the reading is.
    pub async fn read(&self, identity: Identity, offset: Option<usize>) -> Result<Reply, Fault> {
        let request = match offset {
            Some(offset) => Request::Window {
                offset,
                limit: DISPLAY_PAGE_SIZE,
            },
            None => {
                self.wait_a_little(&identity).await?;
                Request::Progress
            }
        };
        self.ask(identity, request).await
    }

    pub async fn set_view(&self, identity: Identity, view: ListingView) -> Result<Reply, Fault> {
        let mut reply = self.ask(identity, Request::SetView { view }).await?;
        reply.batch.entries.truncate(DISPLAY_PAGE_SIZE);
        Ok(reply)
    }

    pub async fn locate(&self, identity: Identity, entry_id: String) -> Result<LocateReply, Fault> {
        let work = move |rows: &mut Listing| rows.locate(&entry_id);
        let located = self.work_on(&identity, work).await?;
        Ok(LocateReply {
            identity,
            revision: located.revision,
            index: located.index,
        })
    }

    /// The next entry after position `after` whose name starts with `prefix`.
    pub async fn find(
        &self,
        identity: Identity,
        prefix: String,
        after: Option<usize>,
    ) -> Result<FoundEntry, Fault> {
        let work = move |rows: &mut Listing| rows.find_prefix(&prefix, after);
        let found = self.work_on(&identity, work).await?;
        Ok(FoundEntry {
            identity,
            revision: found.revision,
            index: found.index,
            entry_id: found.entry_id,
        })
    }

    /// Where an entry is, and what it is.
    pub async fn target(&self, identity: &Identity, entry_id: &str) -> Result<RemoteTarget, Fault> {
        let entry_id = entry_id.to_owned();
        let work = move |rows: &mut Listing| rows.remote_target(&entry_id);
        self.work_on(identity, work).await
    }

    /// Tells what an entry is and where. The window enters a folder by itself,
    /// and lets a file be edited.
    pub async fn activate(
        &self,
        identity: Identity,
        entry_id: String,
    ) -> Result<ActivationReply, Fault> {
        let RemoteTarget { path, mut kind, .. } = self.target(&identity, &entry_id).await?;
        if kind == EntryKind::Link {
            // What it leads to was not there, or did not answer in time.
            kind = self.follow(&path).await?.kind;
        }
        let kind = match kind {
            EntryKind::Folder => ActivationKind::Folder,
            EntryKind::File => ActivationKind::File,
            _ => return Err(Fault::new(FaultCode::SpecialFile)),
        };
        Ok(ActivationReply {
            identity,
            kind,
            path: Some(path.to_string()),
        })
    }

    async fn follow(&self, link: &RemotePath) -> Result<RemoteStat, Fault> {
        let ask = |session: Arc<Session>| async move {
            let awaited = Awaited::new(&self.hub, link.server(), &session);
            let target = session.sftp.stat(link.path());
            let Some(target) = session.unless_silent(QUICK_ANSWER, target).await else {
                return Ok(None);
            };
            awaited.has_come();
            let target = target.map_err(sftp::fault)?;
            Ok(Some(stat(&target.attrs)))
        };
        let target = self.hub.with_session(link.server(), ask).await?;
        target.ok_or_else(|| Fault::new(FaultCode::Timeout))
    }

    /// Also when `start` has not come yet, as something else in the pane is
    /// still ending.
    pub fn cancel(&self, identity: &Identity) {
        if let Some(pane) = self.lock().get_mut(identity.pane) {
            pane.generation = pane.generation.max(identity.generation);
            pane.open.take_if(|open| open.identity == *identity);
            pane.before.take_if(|before| before.identity == *identity);
        }
    }

    pub fn has(&self, identity: &Identity) -> bool {
        self.get(identity).is_ok()
    }

    fn get(&self, identity: &Identity) -> Result<(Rows, watch::Receiver<Progress>), Fault> {
        let panes = self.lock();
        let pane = panes.get(identity.pane);
        let mut open = pane.into_iter().flat_map(|pane| [&pane.open, &pane.before]);
        open.find_map(|open| open.as_ref().filter(|open| open.identity == *identity))
            .map(|open| (open.rows.clone(), open.progress.clone()))
            .ok_or_else(|| Fault::new(FaultCode::StaleRequest))
    }

    /// Until the folder is complete, but not for long. A folder that could not
    /// be read to its end is not shown any more.
    async fn wait_a_little(&self, identity: &Identity) -> Result<(), Fault> {
        let (_, mut progress) = self.get(identity)?;
        let _ = timeout(SLICE, progress.wait_for(|now| now.end.is_some())).await;
        let end = progress.borrow().end.clone().unwrap_or(Ok(()));
        if end.is_err() {
            self.cancel(identity);
        }
        end
    }

    async fn ask(&self, identity: Identity, request: Request) -> Result<Reply, Fault> {
        let work = move |rows: &mut Listing| rows.handle(request);
        let batch = self.work_on(&identity, work).await?;
        if batch.complete {
            self.complete(&identity);
        }
        Ok(Reply { identity, batch })
    }

    /// The folder takes the place of what was read before.
    fn complete(&self, identity: &Identity) {
        let pane = &mut self.lock()[identity.pane];
        let is_asked = |open: &&mut Open| open.identity == *identity;
        if let Some(open) = pane.open.as_mut().filter(is_asked) {
            open.is_complete = true;
            pane.before = None;
        }
    }

    async fn work_on<T: Send + 'static>(
        &self,
        identity: &Identity,
        work: impl FnOnce(&mut Listing) -> Result<T, Fault> + Send + 'static,
    ) -> Result<T, Fault> {
        let (rows, _) = self.get(identity)?;
        let done = work_on(rows, work).await?;
        // Something else can have taken its place meanwhile.
        self.get(identity)?;
        Ok(done)
    }
}

/// A list of 100,000 rows is not sorted or searched in passing.
async fn work_on<T: Send + 'static>(
    rows: Rows,
    work: impl FnOnce(&mut Listing) -> Result<T, Fault> + Send + 'static,
) -> Result<T, Fault> {
    let mut rows = rows.lock_owned().await;
    let done = spawn_blocking(move || work(&mut rows)).await;
    done.map_err(|_| Fault::new(FaultCode::IoError))?
}

// ------------------------------------------------------------- the reading

struct Source {
    hub: RemoteHub,
    folder: RemotePath,
    again: bool,
}

async fn read_folder(source: Source, rows: Rows, progress: watch::Sender<Progress>) {
    let end = source.read(&rows, &progress).await;
    progress.send_modify(|now| now.end = Some(end));
}

impl Source {
    async fn read(&self, rows: &Rows, progress: &watch::Sender<Progress>) -> Result<(), Fault> {
        let (hub, server) = (&self.hub, self.folder.server());
        if self.again {
            hub.connect(server, ConnectHow::Silent).await?;
        }
        let open = |session| async move {
            let awaited = Awaited::new(hub, server, &session);
            let folder = Opened::folder(session, self.folder.path()).await;
            awaited.has_come();
            folder
        };
        let folder = hub.with_session(server, open).await?;
        let session = folder.session.clone();
        let awaited = Awaited::new(hub, server, &session);
        let names = read_names(folder, rows, progress).await;
        awaited.has_come();
        if let Err(Fault {
            code: FaultCode::Timeout,
        }) = names
        {
            hub.give_up(server, &session);
        }
        names?;
        let links = rows.lock().await.remote_links();
        let (targets, _) = follow(hub, &session, &self.folder, links, LINKS_AT_ONCE).await;
        let end = move |rows: &mut Listing| {
            rows.end_remote(targets);
            Ok(())
        };
        work_on(rows.clone(), end).await
    }
}

/// What the links in a folder lead to, as far as the server tells it soon, and
/// whether it has told it of all of them. Each `T` belongs to one link. A quick
/// server is asked about more and more of them at once, up to `most`.
pub(super) async fn follow<T: Send + 'static>(
    hub: &RemoteHub,
    session: &Arc<Session>,
    folder: &RemotePath,
    links: Vec<(T, Vec<u8>)>,
    most: usize,
) -> (Vec<(T, RemoteStat)>, bool) {
    let mut links = links.into_iter();
    let end = Instant::now() + LINKS;
    let awaited = Awaited::new(hub, folder.server(), session);
    let folder = ServerPath::from(folder);
    let (mut asked, mut at_once) = (JoinSet::new(), AT_ONCE);
    let (mut targets, mut are_all) = (Vec::new(), true);
    loop {
        // A slow server is not asked for much more than it can tell by the
        // end, as what is asked next has to wait for the rest.
        while asked.len() < at_once
            && let Some((link, name)) = links.next()
        {
            // Nobody can say what others are.
            let Ok(path) = folder.inside(name) else {
                continue;
            };
            let session = session.clone();
            asked.spawn(async move { (link, session.sftp.stat(&path).await) });
        }
        let next = end.min(Instant::now() + LINK);
        match timeout_at(next, asked.join_next()).await {
            Ok(Some(target)) => {
                at_once = most.min(at_once + 1);
                match target {
                    Ok((link, Ok(target))) => targets.push((link, stat(&target.attrs))),
                    Ok((_, Err(error))) => are_all &= !is_about_all(&sftp::fault(error)),
                    Err(_) => are_all = false,
                }
            }
            Ok(None) => {
                awaited.has_come();
                return (targets, are_all);
            }
            Err(_) => return (targets, false),
        }
    }
}

/// Adds the names as they come, until there are no more or no more fit.
async fn read_names(
    folder: Opened,
    rows: &Rows,
    progress: &watch::Sender<Progress>,
) -> Result<(), Fault> {
    let mut names = Names::of(folder, AT_ONCE);
    // How many names have come, and how many of them come once more.
    let (mut count, mut again) = (0_usize, 0_usize);
    let mut in_vain = 0;
    while let Some(told) = names.next().await? {
        let Told::Names(new) = told else {
            again = count;
            continue;
        };
        let is_known = !new.is_empty() && again > 0;
        count += new.len();
        again = again.saturating_sub(new.len());
        match rows.lock().await.push_remote(new)? {
            Pushed::Full => return Ok(()),
            Pushed::New => {
                in_vain = 0;
                progress.send_if_modified(|now| !mem::replace(&mut now.has_rows, true));
            }
            Pushed::Nothing if is_known => {}
            Pushed::Nothing if in_vain == IN_VAIN => {
                return Err(Fault::new(FaultCode::ProtocolError));
            }
            Pushed::Nothing => in_vain += 1,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        super::in_memory::{Slow, hub},
        *,
    };

    fn folder() -> RemotePath {
        RemotePath::parse("sftp://web/").unwrap().unwrap()
    }

    fn identity(generation: u64) -> Identity {
        Identity {
            pane: 0,
            tab_id: "tab".into(),
            request_id: format!("request-{generation}"),
            generation,
        }
    }

    /// A reading that has all rows, but has not said yet that it is over.
    fn open(generation: u64) -> (Open, watch::Sender<Progress>) {
        let folder = folder();
        let mut rows = Listing::on_server(folder.clone(), ListingView::default()).unwrap();
        rows.end_remote(Vec::new());
        let (tell, progress) = watch::channel(Progress::default());
        let open = Open {
            identity: identity(generation),
            folder,
            rows: Arc::new(AsyncMutex::new(rows)),
            progress,
            is_complete: false,
            _reading: JoinSet::new(),
        };
        (open, tell)
    }

    async fn start(listings: &RemoteListings, generation: u64) {
        let start = listings.start(
            identity(generation),
            folder(),
            ListingView::default(),
            false,
        );
        start.await.unwrap();
    }

    /// Reads to the end as the window does.
    async fn end(listings: &RemoteListings, generation: u64) -> Result<Batch, Fault> {
        loop {
            let batch = listings.read(identity(generation), None).await?.batch;
            if batch.complete {
                return Ok(batch);
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_folder_with_slow_links_is_complete_after_a_while() {
        let server = Slow {
            entries: 2_000,
            mode: 0o120_777,
            names: (100, Duration::ZERO),
            link: Duration::from_secs(1),
            ..Slow::default()
        };
        let (hub, _data) = hub(folder().server(), server).await;
        let listings = RemoteListings::new(hub);
        let began = Instant::now();

        start(&listings, 1).await;
        let batch = end(&listings, 1).await.unwrap();

        assert_eq!(batch.total, 2_000);
        let took = began.elapsed();
        assert!(took < Duration::from_secs(11), "{took:?}");
        // Neither does what is still asked then hold up the next folder for long.
        start(&listings, 2).await;
        let took = began.elapsed() - took;
        assert!(took < Duration::from_secs(20), "{took:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_folder_is_read_on_when_something_else_gets_no_answer() {
        let server = Slow {
            entries: 30,
            mode: 0o100_644,
            names: (1, Duration::from_secs(1)),
            ..Slow::default()
        };
        let (hub, _data) = hub(folder().server(), server).await;
        let session = hub.browse(folder().server()).await.unwrap();
        let listings = RemoteListings::new(hub.clone());
        start(&listings, 1).await;

        // In another pane it was a link.
        hub.revive(folder().server(), &session).await;

        assert_eq!(end(&listings, 1).await.unwrap().total, 30);
        let after = hub.browse(folder().server()).await;
        assert!(after.is_ok_and(|after| Arc::ptr_eq(&after, &session)));
    }

    #[tokio::test]
    async fn the_answer_that_completes_a_list_ends_the_one_before() {
        let (hub, _data) = hub(folder().server(), Slow::default()).await;
        let listings = RemoteListings::new(hub);
        let ((before, _), (new, _tell)) = (open(1), open(2));
        {
            let pane = &mut listings.lock()[0];
            pane.generation = 2;
            (pane.before, pane.open) = (Some(before), Some(new));
        }

        let answer = listings.read(identity(2), None).await.unwrap();

        // The window asks no more now.
        assert!(answer.batch.complete);
        assert!(!listings.has(&identity(1)));
        assert!(listings.has(&identity(2)));
    }
}
