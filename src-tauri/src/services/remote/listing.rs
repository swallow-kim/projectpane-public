//! The folders on servers that the panes show. One listing per pane, as with
//! the folders of this PC, but the app reads these itself: a request that gets
//! no answer blocks nothing, and it can be given up.
use super::{
    ConnectHow, RemoteHub,
    logins::Session,
    sftp::{self, OpenFolder},
};
use crate::{
    domain::{
        remote::{RemotePath, ServerName},
        *,
    },
    platform::worker::{Listing, Pushed, RemoteRow, RemoteStat, RemoteTarget},
};
use russh_sftp::protocol::{File, FileAttributes, SftpString};
use std::{
    mem,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    sync::{Mutex as AsyncMutex, mpsc, watch},
    task::{JoinSet, spawn_blocking},
    time::timeout,
};

/// How many times at once a folder is asked for more names.
const AT_ONCE: usize = 8;
/// A folder whose server has said nothing new this many times has no end.
const IN_VAIN: usize = 16;
/// How many links are followed at once.
const LINKS_AT_ONCE: usize = 256;
/// As long as a folder waits for the next link to be followed.
const LINK: Duration = Duration::from_secs(3);
/// After this time without an answer about a link something is wrong.
const SILENCE: Duration = Duration::from_secs(5);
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

    /// Opens an entry. The window enters a folder by itself.
    pub async fn activate(
        &self,
        identity: Identity,
        entry_id: String,
    ) -> Result<ActivationReply, Fault> {
        let RemoteTarget { path, mut kind, .. } = self.target(&identity, &entry_id).await?;
        if kind == EntryKind::Link {
            // What it leads to was not there, or did not answer in time.
            let session = self.hub.browse(path.server()).await?;
            let link = vec![(0, path.path().into())];
            let mut answers = follow(&self.hub, path.server(), &session, link);
            let answer = answers.recv().await.map(|(_, target)| target);
            kind = answer.unwrap_or(Err(Fault::new(FaultCode::Timeout)))?.kind;
        }
        if kind != EntryKind::Folder {
            return Err(Fault::new(FaultCode::UnsupportedProvider));
        }
        Ok(ActivationReply {
            identity,
            kind: ActivationKind::Folder,
            path: Some(path.to_string()),
        })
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
        let open = |session| OpenFolder::open(session, self.folder.path());
        let folder = hub.with_session(server, open).await?;
        let session = folder.session.clone();
        let names = read_names(folder, rows, progress).await;
        if let Err(Fault {
            code: FaultCode::Timeout,
        }) = names
        {
            hub.give_up(server, &session);
        }
        names?;
        let targets = self.follow_links(&session, rows).await;
        let end = move |rows: &mut Listing| {
            rows.end_remote(targets);
            Ok(())
        };
        work_on(rows.clone(), end).await
    }

    /// What the links lead to, as far as the server tells it soon.
    async fn follow_links(&self, session: &Arc<Session>, rows: &Rows) -> Vec<(usize, RemoteStat)> {
        let links = rows.lock().await.remote_links();
        if links.is_empty() {
            return Vec::new();
        }
        let folder = SftpString::from(self.folder.path());
        let links = links.into_iter();
        let links = links.map(|(place, name)| (place, folder.join(name)));
        let mut answers = follow(&self.hub, self.folder.server(), session, links.collect());
        let mut targets = Vec::new();
        while let Ok(Some((place, target))) = timeout(LINK, answers.recv()).await {
            targets.extend(target.ok().map(|target| (place, target)));
        }
        targets
    }
}

/// Adds the names as they come, until there are no more or no more fit.
async fn read_names(
    folder: OpenFolder,
    rows: &Rows,
    progress: &watch::Sender<Progress>,
) -> Result<(), Fault> {
    let folder = Arc::new(folder);
    let mut asked = JoinSet::new();
    let ask = |asked: &mut JoinSet<_>| {
        let folder = folder.clone();
        asked.spawn(async move { folder.next().await });
    };
    for _ in 0..AT_ONCE {
        ask(&mut asked);
    }
    let (mut end, mut is_first, mut in_vain) = (None, true, 0);
    while let Some(answer) = asked.join_next().await {
        let files = match answer.map_err(|_| Fault::new(FaultCode::IoError))? {
            Ok(files) => files,
            Err(fault) if is_about_all(&fault) => return Err(fault),
            // Some servers fail when they are asked again after the end.
            Err(fault) => {
                end.get_or_insert(Err(fault));
                continue;
            }
        };
        if files.is_empty() {
            end = Some(Ok(()));
            continue;
        }
        // The folder itself and the one above are in the list too.
        let files = files.into_iter();
        let files = files.filter(|file| !matches!(file.filename.as_bytes(), b"" | b"." | b".."));
        match rows.lock().await.push_remote(files.map(row).collect())? {
            Pushed::Full => return Ok(()),
            Pushed::New => {
                in_vain = 0;
                progress.send_if_modified(|now| !mem::replace(&mut now.has_rows, true));
            }
            Pushed::Nothing if in_vain == IN_VAIN => {
                return Err(Fault::new(FaultCode::ProtocolError));
            }
            Pushed::Nothing => in_vain += 1,
        }
        // The first names are followed by the answer whether there are more, so
        // it is not asked for these again: a small folder is read by then.
        if end.is_none() && !mem::take(&mut is_first) {
            ask(&mut asked);
        }
    }
    end.unwrap_or(Ok(()))
}

/// Whether it is about more than the request that failed.
fn is_about_all(fault: &Fault) -> bool {
    matches!(
        fault.code,
        FaultCode::RemoteDisconnected | FaultCode::Timeout
    )
}

type Answer = (usize, Result<RemoteStat, Fault>);

/// Asks what links lead to. The answers come one by one, with the number of the
/// link, and end early when the server says nothing more.
///
/// The rest of what has been asked is waited for also when nobody wants the
/// answers any more: a link to a place that never answers holds up everything
/// that is asked after it.
fn follow(
    hub: &RemoteHub,
    server: &ServerName,
    session: &Arc<Session>,
    links: Vec<(usize, SftpString)>,
) -> mpsc::UnboundedReceiver<Answer> {
    let (hub, server, session) = (hub.clone(), server.clone(), session.clone());
    let (tell, answers) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut links = links.into_iter();
        let mut asked = JoinSet::new();
        loop {
            while asked.len() < LINKS_AT_ONCE
                && !tell.is_closed()
                && let Some((number, link)) = links.next()
            {
                let session = session.clone();
                asked.spawn(async move { (number, session.sftp.stat(link).await) });
            }
            match timeout(SILENCE, asked.join_next()).await {
                Ok(Some(Ok((number, target)))) => {
                    let target = target.map(|target| stat(&target.attrs));
                    let _ = tell.send((number, target.map_err(|error| sftp::fault(&error))));
                }
                Ok(Some(Err(_))) => {}
                Ok(None) => return,
                Err(_) => break,
            }
        }
        drop(tell);
        hub.revive(&server, &session).await;
    });
    answers
}

fn row(file: File) -> RemoteRow {
    let mut stat = stat(&file.attrs);
    if file.attrs.permissions.unwrap_or_default() & TYPE == 0 {
        // Some servers only tell it in the line for people.
        stat.kind = match file.longname.bytes().next() {
            Some(b'd') => EntryKind::Folder,
            Some(b'-') => EntryKind::File,
            Some(b'l') => EntryKind::Link,
            _ => EntryKind::Unknown,
        };
    }
    RemoteRow {
        name: file.filename.into_bytes(),
        stat,
    }
}

fn stat(attributes: &FileAttributes) -> RemoteStat {
    let mode = attributes.permissions.unwrap_or_default();
    RemoteStat {
        kind: kind(mode),
        mode,
        size: attributes.size,
        modified: attributes.mtime,
    }
}

/// The bits of the permissions that tell the type.
const TYPE: u32 = 0o170_000;

fn kind(mode: u32) -> EntryKind {
    match mode & TYPE {
        0o040_000 => EntryKind::Folder,
        0o100_000 => EntryKind::File,
        0o120_000 => EntryKind::Link,
        _ => EntryKind::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{persistence::servers::ServerStore, platform::credentials::WindowsCredentials};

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
        let folder = RemotePath::parse("sftp://web/").unwrap().unwrap();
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

    #[tokio::test]
    async fn the_answer_that_completes_a_list_ends_the_one_before() {
        let root = tempfile::tempdir().unwrap();
        let listings = RemoteListings::new(RemoteHub::new(
            || panic!("no server is needed"),
            root.path().into(),
            ServerStore::open(root.path()),
            Arc::new(WindowsCredentials),
        ));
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
