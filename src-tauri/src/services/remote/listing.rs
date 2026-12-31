//! The folders on servers that the panes show. One listing per pane, as with
//! the folders of this PC, but the app reads these itself: a request that gets
//! no answer blocks nothing, and it can be given up.
use super::{ConnectHow, RemoteHub, sftp::OpenFolder};
use crate::{
    domain::{remote::RemotePath, *},
    platform::worker::{Listing, RemoteRow, RemoteTarget},
};
use russh_sftp::protocol::{File, FileAttributes, SftpString};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    sync::{Mutex as AsyncMutex, watch},
    task::{JoinSet, spawn_blocking},
    time::timeout,
};

/// How many requests for more names are on their way at once.
const READERS: usize = 8;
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
        let target = self.target(&identity, &entry_id).await?;
        match target.kind {
            EntryKind::Folder => Ok(ActivationReply {
                identity,
                kind: ActivationKind::Folder,
                path: Some(target.path.to_string()),
            }),
            // There is nothing where it leads.
            EntryKind::Link => Err(Fault::new(FaultCode::NotFound)),
            EntryKind::File | EntryKind::Unknown => Err(Fault::new(FaultCode::UnsupportedProvider)),
        }
    }

    pub fn cancel(&self, identity: &Identity) {
        let mut panes = self.lock();
        for pane in panes.iter_mut() {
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
    let mut result = read_rows(source, &rows, &progress).await;
    if result.is_ok() {
        let sort = |rows: &mut Listing| {
            rows.end_remote();
            Ok(())
        };
        result = work_on(rows, sort).await;
    }
    progress.send_modify(|now| now.end = Some(result));
}

async fn read_rows(
    source: Source,
    rows: &Rows,
    progress: &watch::Sender<Progress>,
) -> Result<(), Fault> {
    let open = Arc::new(source.open().await?);
    let folder = Arc::new(source.folder);
    let mut readers = JoinSet::new();
    for _ in 0..READERS {
        let (open, folder) = (open.clone(), folder.clone());
        let (rows, progress) = (rows.clone(), progress.clone());
        readers.spawn(read_names(open, folder, rows, progress));
    }
    while let Some(read) = readers.join_next().await {
        read.map_err(|_| Fault::new(FaultCode::IoError))??;
    }
    Ok(())
}

impl Source {
    async fn open(&self) -> Result<OpenFolder, Fault> {
        let (hub, folder) = (&self.hub, &self.folder);
        if self.again {
            hub.connect(folder.server(), ConnectHow::Silent).await?;
        }
        let session = hub.browse(folder.server()).await?;
        match OpenFolder::open(session.clone(), folder.path()).await {
            // It may have ended without the app knowing yet.
            Err(fault) if fault.code == FaultCode::RemoteDisconnected => {
                let session = hub.renew(folder.server(), &session).await?;
                OpenFolder::open(session, folder.path()).await
            }
            opened => opened,
        }
    }
}

async fn read_names(
    open: Arc<OpenFolder>,
    folder: Arc<RemotePath>,
    rows: Rows,
    progress: watch::Sender<Progress>,
) -> Result<(), Fault> {
    loop {
        let mut files = open.next().await?;
        if files.is_empty() {
            return Ok(());
        }
        // The folder itself and the one above are in the list too.
        files.retain(|file| !matches!(file.filename.as_bytes(), b"" | b"." | b".."));
        if files.is_empty() {
            continue;
        }
        let found = follow_links(&open, &folder, files).await;
        let has_room = rows.lock().await.push_remote(found)?;
        progress.send_if_modified(|now| !std::mem::replace(&mut now.has_rows, true));
        if !has_room {
            return Ok(());
        }
    }
}

/// A link shows what it leads to, if there is something.
async fn follow_links(open: &OpenFolder, folder: &RemotePath, files: Vec<File>) -> Vec<RemoteRow> {
    let mut rows: Vec<_> = files.into_iter().map(row).collect();
    let mut targets = JoinSet::new();
    for (place, row) in rows.iter().enumerate().filter(|(_, row)| row.link) {
        let session = open.session.clone();
        let path = SftpString::from(folder.path()).join(&row.name);
        targets.spawn(async move { (place, session.sftp.stat(path).await) });
    }
    while let Some(target) = targets.join_next().await {
        if let Ok((place, Ok(target))) = target {
            let row = &mut rows[place];
            row.kind = kind(target.attrs.permissions.unwrap_or_default());
            set_attributes(row, &target.attrs);
        }
    }
    rows
}

fn row(file: File) -> RemoteRow {
    let kind = match file.attrs.permissions {
        Some(mode) if mode & TYPE != 0 => kind(mode),
        // Some servers only tell it in the line for people.
        _ => match file.longname.bytes().next() {
            Some(b'd') => EntryKind::Folder,
            Some(b'-') => EntryKind::File,
            Some(b'l') => EntryKind::Link,
            _ => EntryKind::Unknown,
        },
    };
    let mut row = RemoteRow {
        name: file.filename.into_bytes(),
        kind,
        link: kind == EntryKind::Link,
        mode: 0,
        size: None,
        modified: None,
    };
    set_attributes(&mut row, &file.attrs);
    row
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

fn set_attributes(row: &mut RemoteRow, attributes: &FileAttributes) {
    row.mode = attributes.permissions.unwrap_or_default();
    row.size = attributes.size;
    row.modified = attributes.mtime;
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
        rows.end_remote();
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
