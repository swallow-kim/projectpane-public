//! Files on servers that are edited with a program on this PC.
//!
//! Each has a copy here. What somebody saves into that goes to the server by
//! itself. The record of an edit says what was on the server when that was known
//! last, and an upload only takes the place of this. Everything else is a
//! question for the person, and so is what nobody knows.
//!
//! The copies outlive the app. What was saved into one while the app was closed
//! is shown at the next start, and waits for the person.
use super::{
    RemoteHub, ServerHold,
    changes::WriteError,
    edit_copies::{Fetched, Files, on_pc, remove_parts},
    edit_upload::{Line, MOST, Outcome, Parts, Target},
    is_about_the_way,
    links::Host,
    logins::Session,
    replace::{Put, RemoteStamp},
    source::Source,
    turns::{Stop, Turns},
    watched::changed,
};
use crate::{
    domain::{Fault, FaultCode, operations::validate_leaf_name, remote::RemotePath},
    persistence::edits::{CopyStamp, Digest, EditRecord, EditStore, MAX_EDITS, Pending},
    platform::editors::{Editor, EditorChoice, HEAD, editor_for, has_vscode, is_program},
    services::{
        copy_jobs::{NameLanguage, Units, changed_name},
        id::new_id,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{Mutex as AsyncMutex, Notify, OnceCell, watch},
    task::JoinSet,
    time::{Instant, sleep, timeout},
};

/// How often somebody looks whether a copy was saved. It is sent when it looks
/// the same twice.
const LOOK: Duration = Duration::from_secs(1);
/// An editor can empty a file and take a while until it writes into it. So many
/// looks have to find it empty.
const EMPTY: u32 = 5;
/// For a person that waits, when a program is just writing the copy.
const SOON: Duration = Duration::from_millis(200);
const SOON_TRIES: usize = 15;
/// How soon something is tried again by itself: to reach a server, and to mend a
/// file that has broken there, as something can be reading that. What does not
/// work then is tried less and less often.
const AGAIN: Duration = Duration::from_secs(5);
const AGAIN_MOST: Duration = Duration::from_secs(300);
/// How long the end of the app waits until what is not whole is removed.
const LAST: Duration = Duration::from_secs(2);
/// The same for what goes into a file that is there.
const LAST_WRITE: Duration = Duration::from_secs(10);
/// Numbers that are tried for a new name.
const NAMES: u32 = 1_000;
/// From 1601, where Windows begins to count, to 1970.
const EPOCH_MS: u64 = 11_644_473_600_000;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EditState {
    /// The file is on its way to this PC.
    Opening,
    /// What is saved goes to the server.
    Watching,
    Uploading,
    /// Something else is there by now. `None` when there is no file any more.
    Conflict {
        server: Option<RemoteStamp>,
    },
    Failed {
        code: FaultCode,
    },
    /// Somebody has saved it while the app was closed, or after the end of the
    /// edit.
    Leftover,
}

/// What the person wants to do about a conflict.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConflictAnswer {
    /// The copy goes beside the file, and so does all that is saved from then on.
    NewName,
    /// It takes the place of what was shown, and of nothing else.
    Overwrite,
}

/// The copy as it is now.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Mine {
    pub size: u64,
    pub modified_ms: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditView {
    pub id: String,
    pub path: RemotePath,
    pub state: EditState,
    pub uploaded_at_ms: Option<i64>,
    /// The file on the server as it was opened or uploaded last.
    pub opened: RemoteStamp,
    /// There is none when somebody has removed the copy.
    pub mine: Option<Mine>,
    /// Something in the copy is not on the server yet, as far as its time says.
    pub unsent: bool,
    /// Only some of a copy can be in the file on the server.
    pub broken: bool,
}

pub struct RemoteEdits {
    shared: Arc<Shared>,
    /// One that follows each edit, and uploads. They end with this.
    tasks: Mutex<JoinSet<()>>,
}

struct Shared {
    hub: RemoteHub,
    store: Arc<EditStore>,
    /// What an earlier run has left is looked at once.
    is_loaded: OnceCell<()>,
    /// In the order in which they were opened.
    edits: Mutex<Vec<Arc<Edit>>>,
    /// Those whose copy is gone. An editor that still has it open can make it
    /// again.
    ended: Mutex<Vec<EditRecord>>,
    /// Whoever writes the list of them.
    saving: AsyncMutex<()>,
    /// The files that are just being opened.
    opening: Arc<Turns>,
    changed: Notify,
}

struct Edit {
    id: String,
    files: Files,
    now: Mutex<Now>,
    /// Whoever does something for it. This can take long.
    work: AsyncMutex<Work>,
    /// Ends what is under way for it.
    stop: watch::Sender<bool>,
    /// Its server stays connected as long as it is edited.
    hold: Mutex<Option<ServerHold>>,
}

struct Now {
    record: EditRecord,
    state: EditState,
    /// It ends with the next upload, as no editor is known to have it open.
    is_leftover: bool,
    /// Somebody is just ending it.
    is_ending: bool,
    /// The app ends, and nothing more goes to the server.
    is_closing: bool,
    is_over: bool,
}

#[derive(Default)]
struct Work {
    /// What the question of a conflict is about.
    shown: Option<Target>,
    /// The copy and the connection at the last upload. Without another one of
    /// these nothing is tried again that has failed.
    tried: Option<CopyStamp>,
    session: Option<Weak<Session>>,
    /// When it is tried again by itself, and how long that was put off.
    again: Option<(Instant, Duration)>,
    parts: Parts,
}

impl Work {
    /// The pause until the next try gets twice as long.
    fn put_off(&mut self) {
        let pause = self.again.map(|(_, pause)| 2 * pause);
        let pause = pause.map_or(AGAIN, |pause| pause.min(AGAIN_MOST));
        self.again = Some((Instant::now() + pause, pause));
    }
}

/// Why something was not uploaded.
enum Trouble {
    Fault(Fault),
    /// What is there instead.
    Conflict(Option<RemoteStamp>),
    /// A program is just writing the copy.
    Busy,
}

impl From<Fault> for Trouble {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault)
    }
}

/// Where a copy goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Goal {
    /// Into the place of what is known.
    Known,
    /// Into the place of what was shown.
    Shown,
    Beside(NameLanguage),
}

fn now_ms() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as i64)
}

impl Edit {
    fn new(files: Files, record: EditRecord, state: EditState, stop: watch::Sender<bool>) -> Self {
        Self {
            id: record.id.clone(),
            files,
            now: Mutex::new(Now {
                record,
                is_leftover: state == EditState::Leftover,
                state,
                is_ending: false,
                is_closing: false,
                is_over: false,
            }),
            work: AsyncMutex::default(),
            stop,
            hold: Mutex::default(),
        }
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn record(&self) -> EditRecord {
        self.now().record.clone()
    }

    fn state(&self) -> EditState {
        self.now().state.clone()
    }

    fn change(&self, change: impl FnOnce(&mut EditRecord)) {
        change(&mut self.now().record);
    }

    fn is_over(&self) -> bool {
        self.now().is_over
    }

    fn is_broken(&self) -> bool {
        self.now().is_broken()
    }

    /// Ends what is under way, and nothing begins after that. Only what is just
    /// going into a file that is there goes on, as that would stay broken. Tells
    /// whether it is broken already and somebody can know that.
    fn stop(&self) -> bool {
        let now = self.now();
        if !now.is_writing() {
            self.stop.send_replace(true);
        }
        now.is_broken()
    }

    /// The same for the end of the app.
    fn close(&self) {
        self.now().is_closing = true;
        self.stop();
    }

    /// Whether something that somebody had open in this run is not on the server.
    /// Looks at the copy.
    fn is_unsent(&self) -> bool {
        let was_open = {
            let now = self.now();
            now.state != EditState::Opening && !now.is_leftover
        };
        was_open && self.files.is_unsent(&self.record())
    }

    fn is_stopped(&self) -> bool {
        self.now().is_closing || *self.stop.borrow()
    }

    /// From now on nobody knows what is on the server until this is there.
    fn begins(&self, digest: Digest, is_partly: bool) -> Result<(), Fault> {
        let mut now = self.now();
        // Nobody can stop it in between.
        if now.is_closing || *self.stop.borrow() {
            return Err(Fault::new(FaultCode::Cancelled));
        }
        now.record.pending = Some(Pending { digest, is_partly });
        Ok(())
    }

    /// What should open the copy as it is.
    async fn editor(&self, choice: EditorChoice) -> Result<Editor, Fault> {
        let (name, copy) = (self.record().name, self.files.copy());
        let head = on_pc(move || head(&copy)).await?;
        editor_for(choice, &name, &head, has_vscode())
    }

    /// Keeps its server connected from now on, or not any more.
    fn set_hold(&self, hold: Option<ServerHold>) {
        *self.hold.lock().unwrap_or_else(PoisonError::into_inner) = hold;
    }

    /// With a look at the copy.
    fn view(&self) -> EditView {
        let (record, state, broken) = {
            let now = self.now();
            (now.record.clone(), now.state.clone(), now.is_broken())
        };
        let mine = self.files.look();
        let unsent = match mine {
            _ if state == EditState::Opening => false,
            Ok(None) => false,
            Ok(Some(mine)) => mine != record.copy || !record.is_settled(),
            Err(_) => true,
        };
        let mine = mine
            .ok()
            .flatten()
            .map(|CopyStamp { size, modified }| Mine {
                size,
                modified_ms: (modified / 10_000) as i64 - EPOCH_MS as i64,
            });
        EditView {
            id: record.id.clone(),
            state,
            uploaded_at_ms: record.uploaded_at_ms,
            opened: stamp(&record),
            mine,
            unsent,
            broken,
            path: record.path,
        }
    }
}

async fn show(edit: Arc<Edit>) -> Result<EditView, Fault> {
    on_pc(move || Ok(edit.view())).await
}

fn stamp(record: &EditRecord) -> RemoteStamp {
    let EditRecord { size, mtime, .. } = *record;
    RemoteStamp { size, mtime }
}

impl RemoteEdits {
    /// `root` is the app's data folder. Nothing is read or made there yet.
    pub fn new(root: &Path, hub: RemoteHub) -> Self {
        Self {
            shared: Arc::new(Shared {
                hub,
                store: Arc::new(EditStore::open(root)),
                is_loaded: OnceCell::new(),
                edits: Mutex::default(),
                ended: Mutex::default(),
                saving: AsyncMutex::default(),
                opening: Arc::default(),
                changed: Notify::new(),
            }),
            tasks: Mutex::default(),
        }
    }

    /// Resolves when something about them is another than before. Only one can
    /// wait for it.
    pub async fn changed(&self) {
        self.shared.changed.notified().await;
    }

    /// Reads what an earlier run has left. What is not on the server waits for
    /// the person, and everything else is removed.
    async fn load(&self) -> Result<(), Fault> {
        let load = async {
            let store = self.shared.store.clone();
            let read = move || {
                let records = store.load()?;
                remove_parts(store.folder());
                let sort = |mut record: EditRecord| {
                    let files = Files::of(store.folder(), &record);
                    if record.digest == Digest::NOTHING {
                        // Nobody has seen it. What does not go now goes later.
                        (record.copy, record.digest) = files.remove()?;
                    }
                    files.tidy(&record);
                    if files.is_unsent(&record) {
                        return Some((true, record));
                    }
                    let _ = files.remove_if(&record.digest);
                    record.ended_at_ms.get_or_insert_with(now_ms);
                    Some((false, record))
                };
                Ok(records.into_iter().filter_map(sort).collect::<Vec<_>>())
            };
            for (is_unsent, record) in on_pc(read).await? {
                match is_unsent {
                    true => self.leave(record),
                    false => self.shared.ended().push(record),
                }
            }
            Ok(())
        };
        let loaded = self.shared.is_loaded.get_or_try_init(|| load);
        loaded.await.copied()
    }

    /// Shows a copy that nobody is known to have open.
    fn leave(&self, mut record: EditRecord) {
        record.ended_at_ms = None;
        let files = Files::of(self.shared.store.folder(), &record);
        let (stop, _) = watch::channel(false);
        let edit = Edit::new(files, record, EditState::Leftover, stop);
        let edit = Arc::new(edit);
        self.shared.edits().push(edit.clone());
        self.shared.changed.notify_one();
        self.follow(edit);
    }

    fn follow(&self, edit: Arc<Edit>) {
        self.spawn(self.shared.clone().follow(edit));
    }

    fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        let tasks = self.tasks.lock();
        let mut tasks = tasks.unwrap_or_else(PoisonError::into_inner);
        while tasks.try_join_next().is_some() {}
        tasks.spawn(work);
    }

    /// Those that have ended and whose copies are there again.
    async fn find_copies(&self) {
        let ended = self.shared.ended().clone();
        if ended.is_empty() {
            return;
        }
        let folder = self.shared.store.folder().to_owned();
        let look = move || {
            let is_back = |record: &EditRecord| {
                let files = Files::of(&folder, record);
                let is_unsent = files.is_unsent(record);
                if !is_unsent {
                    // A program can have kept it open until now.
                    let _ = files.remove_if(&record.digest);
                }
                is_unsent
            };
            Ok(ended.into_iter().filter(is_back).collect::<Vec<_>>())
        };
        for record in on_pc(look).await.unwrap_or_default() {
            let is_it = {
                let mut ended = self.shared.ended();
                let place = ended.iter().position(|other| other.id == record.id);
                place.map(|place| ended.remove(place)).is_some()
            };
            if is_it {
                self.leave(record);
                let _ = self.shared.save().await;
            }
        }
    }

    pub async fn list(&self) -> Vec<EditView> {
        if self.load().await.is_err() {
            return Vec::new();
        }
        self.find_copies().await;
        let edits = self.shared.edits().clone();
        let views = on_pc(move || Ok(edits.iter().map(|edit| edit.view()).collect()));
        views.await.unwrap_or_default()
    }

    /// How many that somebody had open in this run are not on their server as they
    /// were saved.
    pub async fn unsent(&self) -> usize {
        let edits = self.shared.edits().clone();
        let count = move || Ok(edits.iter().filter(|edit| edit.is_unsent()).count());
        on_pc(count).await.unwrap_or_default()
    }

    /// Begins to upload all of these. The list tells what becomes of each.
    pub fn upload_all(&self) {
        for edit in self.shared.edits().clone() {
            let shared = self.shared.clone();
            self.spawn(async move {
                let look = edit.clone();
                if on_pc(move || Ok(look.is_unsent())).await == Ok(true) {
                    let mut work = edit.work.lock().await;
                    let _ = shared.upload_soon(&edit, &mut work, Goal::Known).await;
                }
            });
        }
    }

    /// Whether something goes into a file that is there, which would stay broken
    /// if the app ended now.
    pub fn is_writing(&self) -> bool {
        let edits = self.shared.edits();
        edits.iter().any(|edit| edit.now().is_writing())
    }

    /// Opens a file in an editor, which `launch` starts. One that is edited
    /// already keeps its copy. A copy that nobody is known to have open is only
    /// told, as somebody has to say first what should become of it.
    pub async fn begin<F: Future<Output = Result<(), Fault>>>(
        &self,
        path: RemotePath,
        choice: EditorChoice,
        launch: impl FnOnce(PathBuf, Editor) -> F,
    ) -> Result<EditView, Fault> {
        let name = path.name();
        let name = name.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
        validate_leaf_name(name).map_err(|_| Fault::new(FaultCode::NameNotAllowed))?;
        if is_program(name) {
            return Err(Fault::new(FaultCode::ProgramNotOpened));
        }
        self.load().await?;
        let (stop, stopped) = watch::channel(false);
        let host = Host::new(path.server());
        let mut line = Line::to(&self.shared.hub, host, Stop::when(stopped)).await?;
        let target = line.look(&path).await?;
        if let Some(refusal) = line.refusal(&target).await {
            return Err(refusal);
        }
        let address = line.address()?;
        // Whoever opens it a second time waits for the first one.
        let keys = [target.key()];
        let _turn = self.shared.opening.take(keys, &Stop::never()).await?;
        self.find_copies().await;
        loop {
            let Some(edit) = self.shared.find_file(&address, &target.place) else {
                return self.open(path, address, stop, line, (choice, launch)).await;
            };
            if edit.now().is_ending {
                // The copy is about to go.
                let _work = edit.work.lock().await;
                continue;
            }
            if edit.now().is_leftover {
                return show(edit).await;
            }
            self.shared.renew(&edit, &mut line, &target).await?;
            drop(line);
            let editor = edit.editor(choice).await?;
            launch(edit.files.copy(), editor).await?;
            return show(edit).await;
        }
    }

    async fn open<F: Future<Output = Result<(), Fault>>>(
        &self,
        path: RemotePath,
        address: String,
        stop: watch::Sender<bool>,
        mut line: Line,
        (choice, launch): (EditorChoice, impl FnOnce(PathBuf, Editor) -> F),
    ) -> Result<EditView, Fault> {
        if self.shared.edits().len() >= MAX_EDITS {
            return Err(Fault::new(FaultCode::ResourceLimit));
        }
        let record = EditRecord {
            id: new_id()?,
            name: path.name().unwrap_or_default().to_owned(),
            path,
            address,
            place: Digest::NOTHING,
            size: None,
            mtime: None,
            digest: Digest::NOTHING,
            is_broken: false,
            copy: CopyStamp {
                size: 0,
                modified: 0,
            },
            uploaded_at_ms: None,
            pending: None,
            ended_at_ms: None,
        };
        let files = Files::of(self.shared.store.folder(), &record);
        let hold = self.shared.hub.hold(record.path.server());
        let edit = Arc::new(Edit::new(files, record, EditState::Opening, stop));
        edit.set_hold(Some(hold));
        self.shared.edits().push(edit.clone());
        self.shared.changed.notify_one();
        let editor = {
            let _work = edit.work.lock().await;
            let editor = self.shared.fetch(&edit, &mut line, choice).await;
            if editor.is_err() {
                let _ = edit.files.run(|files| Ok(files.remove())).await;
                self.shared.forget(&edit);
                let _ = self.shared.save().await;
            }
            editor?
        };
        drop(line);
        let launched = launch(edit.files.copy(), editor).await;
        // After a timeout it can still start.
        if matches!(&launched, Err(fault) if fault.code != FaultCode::Timeout) {
            let _work = edit.work.lock().await;
            let is = edit.record().digest;
            let removed = edit.files.run(move |files| files.remove_if(&is)).await;
            if removed != Ok(false) {
                self.shared.end(&edit).await;
            }
        }
        self.follow(edit.clone());
        launched?;
        show(edit).await
    }

    /// Opens the copy once more as it is, without a look at the server.
    pub async fn reopen<F: Future<Output = Result<(), Fault>>>(
        &self,
        id: &str,
        choice: EditorChoice,
        launch: impl FnOnce(PathBuf, Editor) -> F,
    ) -> Result<(), Fault> {
        let edit = self.find(id)?;
        let editor = edit.editor(choice).await?;
        launch(edit.files.copy(), editor).await?;
        if edit.now().is_leftover {
            let hold = self.shared.hub.hold(edit.record().path.server());
            edit.set_hold(Some(hold));
            edit.now().is_leftover = false;
        }
        Ok(())
    }

    fn find(&self, id: &str) -> Result<Arc<Edit>, Fault> {
        let edits = self.shared.edits();
        let edit = edits.iter().find(|edit| edit.id == id).cloned();
        edit.ok_or_else(|| Fault::new(FaultCode::StaleRequest))
    }

    /// Uploads what is in the copy without waiting for a save.
    pub async fn upload_now(&self, id: &str) -> Result<(), Fault> {
        let edit = self.find(id)?;
        let mut work = edit.work.lock().await;
        self.shared.upload_soon(&edit, &mut work, Goal::Known).await
    }

    /// Uploads after a conflict. Fails, and has another question, when something
    /// else has come there since that was shown.
    pub async fn resolve(
        &self,
        id: &str,
        answer: ConflictAnswer,
        language: NameLanguage,
    ) -> Result<(), Fault> {
        let edit = self.find(id)?;
        let mut work = edit.work.lock().await;
        if !matches!(edit.state(), EditState::Conflict { .. }) {
            return Err(Fault::new(FaultCode::StaleRequest));
        }
        let goal = match answer {
            ConflictAnswer::NewName => Goal::Beside(language),
            ConflictAnswer::Overwrite => Goal::Shown,
        };
        self.shared.upload_soon(&edit, &mut work, goal).await
    }

    /// Fetches what is on the server and lets `launch` show it beside the copy.
    /// From then on the question is about this version.
    pub async fn compare<F: Future<Output = Result<(), Fault>>>(
        &self,
        id: &str,
        launch: impl FnOnce(PathBuf, PathBuf) -> F,
    ) -> Result<(), Fault> {
        let edit = self.find(id)?;
        let mut work = edit.work.lock().await;
        if !matches!(edit.state(), EditState::Conflict { .. }) {
            return Err(Fault::new(FaultCode::StaleRequest));
        }
        let path = edit.record().path;
        let mut line = self.shared.line(&edit).await?;
        let theirs = edit.files.theirs();
        let shown = line.fetch(&path, &theirs, false).await?;
        let server = shown.stamp();
        edit.now().state = EditState::Conflict { server };
        work.shown = Some(shown);
        self.shared.changed.notify_one();
        launch(theirs, edit.files.copy()).await
    }

    /// Ends an edit and removes its copy. What is not on the server goes there
    /// before that, and when it cannot the edit goes on.
    pub async fn finish(&self, id: &str) -> Result<(), Fault> {
        let edit = self.find(id)?;
        edit.now().is_ending = true;
        let mut work = edit.work.lock().await;
        let finished = self.try_to_finish(&edit, &mut work).await;
        edit.now().is_ending = false;
        finished
    }

    async fn try_to_finish(&self, edit: &Edit, work: &mut Work) -> Result<(), Fault> {
        for _ in 0..SOON_TRIES {
            if edit.is_over() {
                return Ok(());
            }
            if edit.files.run(Files::look).await?.is_some() {
                self.shared.upload_soon(edit, work, Goal::Known).await?;
            }
            let is = edit.record().digest;
            let removed = edit.files.run(move |files| files.remove_if(&is)).await;
            // Otherwise somebody has saved it at the last moment. A program can
            // also have it open. Then it is removed later.
            if removed != Ok(false) {
                self.shared.end(edit).await;
            }
        }
        Err(Fault::new(FaultCode::Busy))
    }

    /// Ends an edit without uploading anything more. Fails when the file on the
    /// server has just been broken, as the copy can still mend it.
    pub async fn discard(&self, id: &str) -> Result<(), Fault> {
        let edit = self.find(id)?;
        edit.now().is_ending = true;
        let is_known = edit.stop();
        let _work = edit.work.lock().await;
        let discarded = self.try_to_discard(&edit, is_known).await;
        if discarded.is_err() {
            // It goes on.
            edit.stop.send_replace(false);
        }
        edit.now().is_ending = false;
        discarded
    }

    async fn try_to_discard(&self, edit: &Edit, is_known: bool) -> Result<(), Fault> {
        if edit.is_over() {
            return Ok(());
        }
        if edit.is_broken() && !is_known {
            return Err(Fault::new(FaultCode::PartlyWritten));
        }
        // A program can have it open. Nobody wants what is in it.
        let rest = edit.files.run(|files| Ok(files.remove())).await?;
        edit.change(|record| {
            if let Some(rest) = rest {
                (record.copy, record.digest) = rest;
            }
            record.settle();
        });
        self.shared.end(edit).await;
        Ok(())
    }

    /// Ends all uploads, and none begins after that. What goes into a file that is
    /// there gets some time for it. What is not on the server by then is shown at
    /// the next start.
    pub async fn shutdown(&self) {
        let edits = self.shared.edits().clone();
        for edit in &edits {
            edit.close();
        }
        let end = async {
            for edit in &edits {
                let _work = edit.work.lock().await;
            }
        };
        if timeout(LAST, end).await.is_err() {
            let written = async {
                while self.is_writing() {
                    sleep(SOON).await;
                }
            };
            let _ = timeout(LAST_WRITE, written).await;
        }
    }
}

impl Shared {
    fn edits(&self) -> MutexGuard<'_, Vec<Arc<Edit>>> {
        self.edits.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ended(&self) -> MutexGuard<'_, Vec<EditRecord>> {
        self.ended.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn find_file(&self, address: &str, place: &Digest) -> Option<Arc<Edit>> {
        let edits = self.edits();
        let mut edits = edits.iter().filter(|edit| {
            let record = &edit.now().record;
            record.address == address && record.place == *place
        });
        edits.next().cloned()
    }

    fn forget(&self, edit: &Edit) {
        self.edits().retain(|other| other.id != edit.id);
        edit.now().is_over = true;
        edit.set_hold(None);
        self.changed.notify_one();
    }

    /// Writes down what goes on, for the next start of the app.
    async fn save(&self) -> Result<(), Fault> {
        let _saving = self.saving.lock().await;
        let mut records: Vec<_> = self.edits().iter().map(|edit| edit.record()).collect();
        records.extend(self.ended().iter().cloned());
        let store = self.store.clone();
        on_pc(move || store.save(&records)).await
    }

    async fn end(&self, edit: &Edit) {
        if edit.is_over() {
            return;
        }
        self.forget(edit);
        let mut record = edit.record();
        record.ended_at_ms = Some(now_ms());
        self.ended().push(record);
        // Without it the next start only finds that the copy is gone.
        let _ = self.save().await;
    }

    /// The connection for something about an edit. Another server that has got
    /// the name is refused. Nobody looks at the app when they save something in an
    /// editor, so it is also tried when that has not worked before.
    async fn line(&self, edit: &Edit) -> Result<Line, Fault> {
        let record = edit.record();
        self.hub.forget_failure(record.path.server());
        let host = Host::known(record.path.server(), &record.address);
        let stop = Stop::when(edit.stop.subscribe());
        Line::to(&self.hub, host, stop).await
    }

    /// Makes the copy of a file that was not edited before.
    async fn fetch(
        &self,
        edit: &Edit,
        line: &mut Line,
        choice: EditorChoice,
    ) -> Result<Editor, Fault> {
        let (record, copy) = (edit.record(), edit.files.copy());
        // If the app crashes meanwhile, the next start removes what has come.
        self.save().await?;
        let target = line.fetch(&record.path, &copy, true).await?;
        let fetched = on_pc(move || Files::fetched(&copy)).await?;
        let editor = editor_for(choice, &record.name, &fetched.head, has_vscode())?;
        edit.now().fetched(&target, &fetched);
        self.save().await?;
        self.changed.notify_one();
        Ok(editor)
    }

    /// Fetches a file again that somebody else has changed, or whose copy is
    /// gone, before it is opened another time. Nothing that was saved here goes
    /// away for that.
    async fn renew(&self, edit: &Edit, line: &mut Line, target: &Target) -> Result<(), Fault> {
        // An upload can be under way. Nobody has to wait for that.
        let Ok(mut work) = timeout(SOON, edit.work.lock()).await else {
            return Ok(());
        };
        if edit.is_over() {
            return Ok(());
        }
        let record = edit.record();
        let is = record.clone();
        let look = move |files: &Files| Ok((files.look()?.is_none(), files.is_unsent(&is)));
        let (is_gone, is_unsent) = edit.files.run(look).await?;
        let is_known = is_told(&stamp(&record)) && target.stamp() == Some(stamp(&record));
        let may_go = !is_unsent && edit.state() == EditState::Watching;
        if !is_gone && (is_known || !may_go) {
            return Ok(());
        }
        let theirs = edit.files.theirs();
        let target = line.fetch(&record.path, &theirs, true).await?;
        let renew = move |files: &Files| {
            let is_renewed = files.renew(&record.digest)?;
            let fetched = Files::fetched(&files.copy());
            files.close_theirs();
            Ok(is_renewed.then_some(fetched?))
        };
        // The editor does not let go of it, or there is something new in it. The
        // next upload shows that there are two versions then.
        if let Some(fetched) = edit.files.run(renew).await? {
            edit.now().fetched(&target, &fetched);
            work.shown = None;
            self.save().await?;
            self.changed.notify_one();
        }
        Ok(())
    }

    /// Looks at the copy of an edit until it ends, and uploads what is saved.
    async fn follow(self: Arc<Self>, edit: Arc<Edit>) {
        let mut seen: Option<(CopyStamp, u32)> = None;
        loop {
            sleep(LOOK).await;
            let mut work = edit.work.lock().await;
            if edit.is_over() {
                return;
            }
            if edit.is_stopped() {
                // It goes on when nobody ends it after all.
                continue;
            }
            let copy = edit.files.run(Files::look).await;
            let (record, state) = (edit.record(), edit.state());
            let now = match copy {
                Ok(Some(now)) if now != record.copy || !record.is_settled() => now,
                _ => {
                    seen = None;
                    continue;
                }
            };
            let may_go = match state {
                EditState::Watching => true,
                EditState::Failed { .. } => {
                    work.tried != Some(now)
                        || self.is_connected_anew(&record, &work)
                        || self.is_worth_a_try(&edit, &mut work).await
                }
                _ => false,
            };
            let looks = match seen {
                Some((before, looks)) if before == now => looks + 1,
                _ => 0,
            };
            seen = Some((now, looks));
            let is_emptied = now.size == 0 && record.copy.size > 0;
            if may_go && looks >= if is_emptied { EMPTY } else { 1 } {
                // Whoever looks at the list sees what is wrong.
                let _ = self.upload(&edit, &mut work, Goal::Known).await;
            }
        }
    }

    fn is_connected_anew(&self, record: &EditRecord, work: &Work) -> bool {
        let now = self.hub.connected(record.path.server());
        let now = now.map(|session| Arc::downgrade(&session));
        let before = work.session.as_ref();
        now.is_some_and(|now| before.is_none_or(|before| !before.ptr_eq(&now)))
    }

    /// Whether it is time to try something again. When the server is not there
    /// yet, nobody has to hear that once more.
    async fn is_worth_a_try(&self, edit: &Edit, work: &mut Work) -> bool {
        if work.again.is_none_or(|(at, _)| at > Instant::now()) {
            return false;
        }
        work.put_off();
        !matches!(self.line(edit).await, Err(fault) if is_about_the_way(&fault))
    }

    /// The same as `upload` for somebody who waits for it.
    async fn upload_soon(&self, edit: &Edit, work: &mut Work, goal: Goal) -> Result<(), Fault> {
        if edit.is_over() {
            return Err(Fault::new(FaultCode::StaleRequest));
        }
        for _ in 0..SOON_TRIES {
            match self.upload(edit, work, goal).await {
                Err(Trouble::Busy) => sleep(SOON).await,
                Err(Trouble::Conflict(_)) => return Err(Fault::new(FaultCode::RemoteChanged)),
                Err(Trouble::Fault(fault)) => return Err(fault),
                Ok(()) => return Ok(()),
            }
        }
        Err(Fault::new(FaultCode::Busy))
    }

    /// Uploads what is in the copy now, unless that is on the server already.
    async fn upload(&self, edit: &Edit, work: &mut Work, goal: Goal) -> Result<(), Trouble> {
        let before = edit.state();
        let done = self.try_to_upload(edit, work, goal).await;
        edit.now().state = match &done {
            Ok(()) => EditState::Watching,
            Err(Trouble::Busy) => before,
            Err(Trouble::Conflict(server)) => EditState::Conflict { server: *server },
            Err(Trouble::Fault(fault)) => {
                let session = self.hub.connected(edit.record().path.server());
                work.session = session.map(|session| Arc::downgrade(&session));
                EditState::Failed { code: fault.code }
            }
        };
        match &done {
            Err(Trouble::Fault(fault)) if edit.is_broken() || is_about_the_way(fault) => {
                // Otherwise the time of the next try is known.
                if work.again.is_none() {
                    work.put_off();
                }
            }
            Err(Trouble::Busy) => {}
            _ => work.again = None,
        }
        if done.is_ok() {
            work.shown = None;
            if edit.now().is_leftover {
                let is = edit.record().digest;
                match edit.files.run(move |files| files.remove_if(&is)).await {
                    Ok(false) => edit.now().state = EditState::Leftover,
                    _ => self.end(edit).await,
                }
            }
        }
        self.changed.notify_one();
        done
    }

    async fn try_to_upload(&self, edit: &Edit, work: &mut Work, goal: Goal) -> Result<(), Trouble> {
        let mine = edit.files.run(Files::take).await?;
        let mine = mine.ok_or(Trouble::Busy)?;
        work.tried = Some(mine.0);
        let record = edit.record();
        let is_there = mine.1 == record.digest && record.is_settled();
        if goal == Goal::Known && is_there {
            edit.change(|record| record.copy = mine.0);
            return Ok(());
        }
        edit.now().state = EditState::Uploading;
        self.changed.notify_one();
        let mut line = self.line(edit).await?;
        line.clean_up(&mut work.parts).await;
        let done = match goal {
            Goal::Beside(language) => {
                let done = self.put_beside(edit, &mut line, mine, language).await;
                done.map_err(Trouble::Fault)
            }
            _ => self.put_over(edit, work, &mut line, mine, goal).await,
        };
        work.parts = line.left();
        if edit.record().pending.is_none() {
            let settle = |files: &Files| {
                files.settled();
                Ok(())
            };
            let _ = edit.files.run(settle).await;
        }
        done
    }

    /// Puts the copy `mine` into the place of the file.
    async fn put_over(
        &self,
        edit: &Edit,
        work: &mut Work,
        line: &mut Line,
        mine: (CopyStamp, Digest),
        goal: Goal,
    ) -> Result<(), Trouble> {
        let path = edit.record().path;
        let shown = work.shown.take().filter(|_| goal == Goal::Shown);
        let done = async {
            let target = line.look(&path).await?;
            let is_to_go = match &shown {
                Some(shown) if !target.is_another(shown) => true,
                Some(_) => return Err(changed()),
                None => self.is_to_go(edit, line, &target, mine).await?,
            };
            if !is_to_go {
                return Ok(());
            }
            let source = Source::Edited(edit.files.run(Files::send).await?);
            self.put(edit, line, &target, &source, mine, &path).await
        };
        match done.await {
            Err(Fault {
                code: FaultCode::RemoteChanged | FaultCode::DestinationExists,
                ..
            }) => {
                let shown = line.look(&path).await?;
                let server = shown.stamp();
                work.shown = Some(shown);
                Err(Trouble::Conflict(server))
            }
            done => Ok(done?),
        }
    }

    /// Puts it beside the file, where nothing is.
    async fn put_beside(
        &self,
        edit: &Edit,
        line: &mut Line,
        mine: (CopyStamp, Digest),
        language: NameLanguage,
    ) -> Result<(), Fault> {
        let path = edit.record().path;
        let parts = path.parent().zip(path.name());
        let (folder, name) = parts.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
        let units = match self.hub.has_windows(&path) {
            true => Units::Windows,
            false => Units::Bytes,
        };
        let source = Source::Edited(edit.files.run(Files::send).await?);
        for number in 1..=NAMES {
            let path = folder.join(&changed_name(name, language, units, number))?;
            let target = line.look(&path).await?;
            if !target.is_free() {
                continue;
            }
            match self.put(edit, line, &target, &source, mine, &path).await {
                Err(fault) if fault.code == FaultCode::DestinationExists => {}
                done => return done,
            }
        }
        Err(Fault::new(FaultCode::DestinationExists))
    }

    /// Whether `mine` still has to go to `target`. Fails when something is there
    /// that nobody here knows.
    async fn is_to_go(
        &self,
        edit: &Edit,
        line: &mut Line,
        target: &Target,
        mine: (CopyStamp, Digest),
    ) -> Result<bool, Fault> {
        let record = edit.record();
        let there = target.stamp().filter(|_| target.place == record.place);
        let there = there.ok_or_else(changed)?;
        let pending = record.pending.as_ref();
        let is_partly = pending.is_some_and(|pending| pending.is_partly);
        if is_told(&there) && there == stamp(&record) && !is_partly {
            edit.change(|record| record.pending = None);
            return Ok(true);
        }
        // Somebody can have changed nothing but its time, and what was on its way
        // can have arrived. Only the content tells that.
        let sent = match pending {
            Some(_) => edit.files.run(|files| Ok(files.pending_size())).await?,
            None => None,
        };
        let size = there.size.filter(|size| *size <= MOST);
        let size = size.ok_or_else(changed)?;
        let is_rest = sent.is_some_and(|sent| size == sent || is_partly && size < sent);
        if !is_rest && ![record.size, Some(mine.0.size)].contains(&Some(size)) {
            return Err(changed());
        }
        let theirs = edit.files.theirs();
        if line
            .fetch(&record.path, &theirs, false)
            .await?
            .is_another(target)
        {
            return Err(changed());
        }
        let look = move |files: &Files| {
            let digest = Files::fetched(&files.theirs())?.digest;
            let is_part = is_partly && files.is_part()?;
            files.close_theirs();
            Ok((digest, is_part))
        };
        let (digest, is_part) = edit.files.run(look).await?;
        if digest == mine.1 {
            self.arrived(edit, target, there, mine, &record.path).await;
            return Ok(false);
        }
        let is_known = digest == record.digest;
        let is_whole = pending.is_some_and(|pending| pending.digest == digest);
        if !is_known && !is_whole && !is_part {
            return Err(changed());
        }
        edit.change(|record| {
            (record.size, record.mtime) = (there.size, there.mtime);
            (record.digest, record.pending) = (digest, None);
            if !is_known {
                record.is_broken = !is_whole;
            }
        });
        Ok(true)
    }

    /// Puts `source`, which is the copy `mine`, to `target`, which is at `path`.
    async fn put(
        &self,
        edit: &Edit,
        line: &mut Line,
        target: &Target,
        source: &Source,
        mine: (CopyStamp, Digest),
        path: &RemotePath,
    ) -> Result<(), Fault> {
        let mut put = self.put_anew(edit, line, target, source, mine.1).await;
        if matches!(put, Ok(Put::Later)) {
            put = self.put_into(edit, line, target, source, mine.1).await;
        }
        let outcome = match put {
            Ok(Put::Done { stamp, .. }) => Outcome::Arrived(stamp),
            Ok(Put::Later) => Outcome::Same(Fault::new(FaultCode::UnsupportedProvider)),
            Err(error) => line.look_after(error).await,
        };
        let fault = match outcome {
            Outcome::Arrived(stamp) => {
                self.arrived(edit, target, stamp, mine, path).await;
                return Ok(());
            }
            Outcome::Same(fault) => {
                edit.change(|record| record.pending = None);
                fault
            }
            Outcome::Partly => Fault::new(FaultCode::PartlyWritten),
            Outcome::Unclear => Fault::new(FaultCode::OutcomeUnknown),
        };
        let _ = self.save().await;
        Err(fault)
    }

    /// Lets a new file take the place of `target`.
    async fn put_anew(
        &self,
        edit: &Edit,
        line: &mut Line,
        target: &Target,
        source: &Source,
        mine: Digest,
    ) -> Result<Put, WriteError> {
        edit.begins(mine, false)?;
        // The app can crash in the middle of it.
        self.save().await?;
        line.put(target, source, false).await
    }

    /// Writes into the file that is there.
    async fn put_into(
        &self,
        edit: &Edit,
        line: &mut Line,
        target: &Target,
        source: &Source,
        mine: Digest,
    ) -> Result<Put, WriteError> {
        // It can be given up as long as it waits for that.
        let _turn = line.alone().await?;
        edit.begins(mine, true)?;
        self.save().await?;
        line.put(target, source, true).await
    }

    /// The copy `mine` is at `path` now, and looks like this there.
    async fn arrived(
        &self,
        edit: &Edit,
        target: &Target,
        there: RemoteStamp,
        mine: (CopyStamp, Digest),
        path: &RemotePath,
    ) {
        edit.change(|record| {
            record.path = path.clone();
            (record.size, record.mtime) = (there.size, there.mtime);
            (record.copy, record.digest) = mine;
            record.place = target.place;
            record.settle();
            record.uploaded_at_ms = Some(now_ms());
        });
        let close = |files: &Files| {
            files.close_theirs();
            Ok(())
        };
        let _ = edit.files.run(close).await;
        // If that fails, the next start finds out that it is there.
        let _ = self.save().await;
    }
}

impl Now {
    fn is_partly(&self) -> bool {
        let pending = self.record.pending.as_ref();
        pending.is_some_and(|pending| pending.is_partly)
    }

    /// Whether something is just going into a file that is there.
    fn is_writing(&self) -> bool {
        self.state == EditState::Uploading && self.is_partly()
    }

    /// Whether that has stopped halfway, so that only some of a copy can be in
    /// the file. In a conflict there is something else in it by now.
    fn is_broken(&self) -> bool {
        let is_known = matches!(
            self.state,
            EditState::Uploading | EditState::Conflict { .. }
        );
        !is_known && (self.is_partly() || self.record.is_broken)
    }

    /// What was fetched is the same here and there.
    fn fetched(&mut self, target: &Target, fetched: &Fetched) {
        let stamp = target.stamp().unwrap_or_default();
        let record = &mut self.record;
        (record.size, record.mtime) = (stamp.size, stamp.mtime);
        (record.place, record.digest) = (target.place, fetched.digest);
        record.copy = fetched.stamp;
        record.settle();
        self.state = EditState::Watching;
    }
}

fn is_told(stamp: &RemoteStamp) -> bool {
    stamp.size.is_some() && stamp.mtime.is_some()
}

/// How a file begins.
fn head(path: &Path) -> Result<Vec<u8>, Fault> {
    let mut head = Vec::new();
    let file = File::open(path)?;
    file.take(HEAD as u64).read_to_end(&mut head)?;
    Ok(head)
}
