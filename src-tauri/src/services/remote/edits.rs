//! Files on servers that are edited with a program on this PC.
//!
//! Each has a copy here. What somebody saves into that goes to the server by
//! itself. The record of an edit says what was on the server when that was known
//! last, and an upload only takes the place of this. Everything else is a
//! question for the person, and so is what nobody knows. Their answer is written
//! down before anything is done, so that no later try goes anywhere else.
//!
//! The copies outlive the app. What was saved into one while the app was closed
//! is shown at the next start, and waits for the person.
use super::{
    RemoteHub, ServerHold,
    changes::WriteError,
    edit_copies::{self, Discarded, Fetched, Files, find_lost, on_pc},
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
    persistence::edits::{
        CopyStamp, Digest, EditRecord, EditStore, Loaded, MAX_EDITS, MAX_ENDED, Pending,
    },
    platform::editors::{Editor, EditorChoice, HEAD, editor_for, has_vscode, is_program},
    services::{
        copy_jobs::{NameLanguage, Units, changed_name},
        id::new_id,
        operations::OperationCloseState,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    select,
    sync::{Mutex as AsyncMutex, MutexGuard as AsyncMutexGuard, Notify, OnceCell, watch},
    task::JoinSet,
    time::{Instant, sleep, timeout},
};

/// How often somebody looks whether a copy was saved.
const LOOK: Duration = Duration::from_millis(750);
/// It is sent when it still looks the same after this.
const STILL: Duration = Duration::from_millis(400);
/// The same for a person that waits, and how long they do when a program is just
/// writing the copy.
const SOON: Duration = Duration::from_millis(200);
const PATIENCE: Duration = Duration::from_secs(6);
/// An editor can empty a file and take a while until it writes into it. Only
/// what is still empty after that is sent, whoever asks for it.
const EMPTIED: Duration = Duration::from_secs(5);
/// How long a program can keep others from reading a copy until the person hears
/// of it.
const HELD: Duration = Duration::from_secs(3);
/// How often somebody looks for copies that an editor has made again after the
/// end of their edit.
const LATE: Duration = Duration::from_secs(5);
/// A file up to this size is read before another one takes its place. Somebody
/// can have changed it without another size or, within one second, another time.
const SMALL: u64 = 1 << 20;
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
/// How often a file is looked for again that leads elsewhere each time, or whose
/// last edit just ends.
const OPEN_TRIES: usize = 5;
/// How often somebody who ends an edit waits for another save.
const FINISH_TRIES: usize = 5;
/// What no copy looks like, so that only its content counts.
const NO_COPY: CopyStamp = CopyStamp {
    size: 0,
    modified: 0,
};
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
    /// Something else is there by now. `None` when it is no file.
    Conflict {
        server: Option<RemoteStamp>,
        /// There is something, such as a folder, whose place nothing can take.
        blocked: bool,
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

impl From<CopyStamp> for Mine {
    fn from(CopyStamp { size, modified }: CopyStamp) -> Self {
        Self {
            size,
            modified_ms: (modified / 10_000) as i64 - EPOCH_MS as i64,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditView {
    pub id: String,
    pub path: RemotePath,
    /// Where the copy goes instead, as somebody has decided. It is not there yet.
    pub to: Option<RemotePath>,
    pub state: EditState,
    pub uploaded_at_ms: Option<i64>,
    /// The file on the server as it was opened or uploaded last.
    pub opened: RemoteStamp,
    /// There is none when somebody has removed the copy.
    pub mine: Option<Mine>,
    /// Something in the copy is not on the server yet, as far as that is known
    /// without reading it.
    pub unsent: bool,
    /// A program lets nobody read what was saved.
    pub held: bool,
    /// Only some of a copy can be in the file on the server.
    pub broken: bool,
    /// An earlier run has left it, and nobody has opened it in this one.
    pub leftover: bool,
    /// What `discard` needs to throw away nothing but this.
    pub version: String,
}

/// A file that somebody has edited, but nobody knows any more on which server.
#[derive(Clone, Debug, Serialize)]
pub struct LostView {
    pub id: String,
    pub name: String,
    pub mine: Mine,
    pub version: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct EditList {
    pub edits: Vec<EditView>,
    pub lost: Vec<LostView>,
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
    ended: Mutex<Vec<(Files, EditRecord)>>,
    /// Files that nothing is written down about, by their way from the folder of
    /// all edits.
    lost: Mutex<Vec<PathBuf>>,
    /// Whoever writes the list of them.
    saving: AsyncMutex<()>,
    /// Whoever looks for copies of those that have ended.
    looking: AsyncMutex<()>,
    /// The files that are just being opened.
    opening: Arc<Turns>,
    /// The app closes, and what is not on a server stays on this PC.
    is_left: AtomicBool,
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
    /// A program has kept others from reading the copy for a while.
    is_held: bool,
    /// Something is just going into a file that is there.
    is_writing: bool,
    /// Somebody is just ending it.
    is_ending: bool,
    /// The app closes, and nothing more goes to the server.
    is_closing: bool,
    /// The app has ended all that it needs for an upload, and is still there.
    is_shut: bool,
    is_over: bool,
}

#[derive(Default)]
struct Work {
    /// What the question of a conflict is about.
    shown: Option<Shown>,
    /// How the copy looks, and since when.
    seen: Option<(CopyStamp, Instant)>,
    /// Since when a program lets nobody read it.
    held: Option<Instant>,
    /// The copy and the connection at the last upload. Without another one of
    /// these nothing is tried again that has failed.
    tried: Option<CopyStamp>,
    session: Option<Weak<Session>>,
    /// When it is tried again by itself, and how long that was put off.
    again: Option<(Instant, Duration)>,
    parts: Parts,
}

/// A version on the server that the person has heard of.
struct Shown {
    target: Target,
    /// What is in it. `None` when it is too large to read it for that.
    digest: Option<Digest>,
}

/// What was in a copy when it was taken for an upload.
struct Taken {
    copy: CopyStamp,
    digest: Digest,
    source: Option<Source>,
}

impl Work {
    /// The pause until the next try gets twice as long.
    fn put_off(&mut self) {
        let pause = self.again.map(|(_, pause)| 2 * pause);
        let pause = pause.map_or(AGAIN, |pause| pause.min(AGAIN_MOST));
        self.again = Some((Instant::now() + pause, pause));
    }

    /// Whether the copy has looked like `now` for a `pause`, so that nobody is
    /// just writing it.
    fn is_still(&mut self, now: CopyStamp, record: &EditRecord, pause: Duration) -> bool {
        let is_emptied = now.size == 0 && record.size != Some(0);
        let pause = if is_emptied { EMPTIED } else { pause };
        match self.seen {
            Some((seen, since)) if seen == now => since.elapsed() >= pause,
            _ => {
                self.seen = Some((now, Instant::now()));
                false
            }
        }
    }

    fn question(&self) -> EditState {
        let target = self.shown.as_ref().map(|shown| &shown.target);
        EditState::Conflict {
            server: target.and_then(Target::stamp),
            blocked: target.is_some_and(Target::is_blocked),
        }
    }
}

impl Taken {
    /// From now on this is what is on its way.
    async fn source(&mut self, files: &Files) -> Result<&Source, Fault> {
        match &mut self.source {
            Some(source) => Ok(source),
            none => Ok(none.insert(Source::Edited(files.run(Files::send).await?))),
        }
    }
}

/// Why something was not uploaded.
enum Trouble {
    Fault(Fault),
    /// The person has to say what should become of both versions. This is why, or
    /// why their last answer could not be carried out.
    Question(Fault),
    /// Their answer has not even begun to be carried out. It can be given again.
    Undecided(Fault),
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
    /// Where it belongs, as it is written down.
    Known,
    /// Into the place of what was shown.
    Shown,
    Beside(NameLanguage),
}

fn now_ms() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as i64)
}

/// What somebody sees when they throw something away.
fn version(copy: Option<CopyStamp>, is_broken: bool) -> String {
    let broken = if is_broken { " broken" } else { "" };
    match copy {
        Some(CopyStamp { size, modified }) => format!("{size} {modified}{broken}"),
        None => format!("none{broken}"),
    }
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
                is_held: false,
                is_writing: false,
                is_ending: false,
                is_closing: false,
                is_shut: false,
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
    /// going into a file that is there goes on, as that would stay broken.
    fn stop(&self) {
        let now = self.now();
        if !now.is_writing {
            self.stop.send_replace(true);
        }
    }

    /// The same when the app closes.
    fn close(&self) {
        self.now().is_closing = true;
        self.stop();
    }

    /// The app stays open after all, or this edit does.
    fn go_on(&self) {
        let mut now = self.now();
        if now.is_shut {
            return;
        }
        now.is_closing = false;
        if !now.is_ending && now.state != EditState::Opening {
            self.stop.send_replace(false);
        }
    }

    /// Gives up to open it. That is too late when an editor gets it already.
    fn cancel_opening(&self) -> Result<(), Fault> {
        let now = self.now();
        if now.state != EditState::Opening {
            return Err(Fault::new(FaultCode::StaleRequest));
        }
        self.stop.send_replace(true);
        Ok(())
    }

    /// The other side of `cancel_opening`: what was fetched is edited from now on.
    fn opens(&self, target: &Target, fetched: &Fetched) -> Result<(), Fault> {
        let mut now = self.now();
        if now.is_closing || *self.stop.borrow() {
            return Err(Fault::new(FaultCode::Cancelled));
        }
        now.fetched(target, fetched);
        Ok(())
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

    /// From now on nobody knows what is on the server until this is there. What
    /// goes into a file that is there goes in pieces of this size.
    fn begins(&self, digest: Digest, piece: Option<u64>) -> Result<(), Fault> {
        let mut now = self.now();
        // Nobody can stop it in between.
        if now.is_closing || *self.stop.borrow() {
            return Err(Fault::new(FaultCode::Cancelled));
        }
        now.is_writing = piece.is_some();
        now.record.pending = Some(Pending { digest, piece });
        Ok(())
    }

    /// What should open the copy as it is.
    async fn editor(&self, choice: EditorChoice) -> Result<Editor, Fault> {
        editor(choice, self.record().name, self.files.copy()).await
    }

    /// Keeps its server connected from now on, or not any more.
    fn set_hold(&self, hold: Option<ServerHold>) {
        *self.hold.lock().unwrap_or_else(PoisonError::into_inner) = hold;
    }

    /// With a look at the copy.
    fn view(&self) -> EditView {
        let copy = self.files.look();
        let now = self.now();
        let (record, broken, leftover) = (now.record.clone(), now.is_broken(), now.is_leftover);
        let mut state = now.state.clone();
        if now.is_shut && !leftover {
            let code = FaultCode::WorkerUnavailable;
            state = EditState::Failed { code };
        }
        let held = now.is_held;
        drop(now);
        let is_unsent = |copy: &Option<CopyStamp>| self.files.seems_unsent(&record, *copy);
        let unsent = state != EditState::Opening && copy.as_ref().map_or(true, is_unsent);
        let copy = copy.ok().flatten();
        EditView {
            id: record.id.clone(),
            state,
            uploaded_at_ms: record.uploaded_at_ms,
            opened: stamp(&record),
            mine: copy.map(Mine::from),
            unsent,
            held,
            broken,
            leftover,
            version: version(copy, broken),
            to: record.to,
            path: record.path,
        }
    }
}

async fn show(edit: Arc<Edit>) -> Result<EditView, Fault> {
    on_pc(move || Ok(edit.view())).await
}

/// What should open a file on this PC.
async fn editor(choice: EditorChoice, name: String, path: PathBuf) -> Result<Editor, Fault> {
    let head = on_pc(move || head(&path)).await?;
    editor_for(choice, &name, &head, has_vscode())
}

fn stamp(record: &EditRecord) -> RemoteStamp {
    let EditRecord { size, mtime, .. } = *record;
    RemoteStamp { size, mtime }
}

/// The records of earlier runs, each with its files and whether somebody needs
/// those, and the files that nothing is written down about. What is not needed is
/// removed.
#[expect(clippy::type_complexity, reason = "it is taken apart at once")]
fn read_all(store: &EditStore) -> Result<(Vec<(bool, Files, EditRecord)>, Vec<PathBuf>), Fault> {
    let Loaded { edits, is_old } = store.load()?;
    let folder = store.folder();
    let sort = |mut record: EditRecord| {
        let files = Files::of(folder, &record);
        if is_old {
            files.doubt(&mut record);
        }
        // What does not work is not removed, and the next look tells more.
        let _ = files.tidy(&record);
        let is_needed = files.is_unsent(&record) || files.remove_if_known(&record) == Ok(false);
        if !is_needed {
            record.ended_at_ms.get_or_insert_with(now_ms);
        }
        (is_needed, files, record)
    };
    let sorted: Vec<_> = edits.into_iter().map(sort).collect();
    let records: Vec<_> = sorted.iter().map(|(_, _, record)| record.clone()).collect();
    // By now each copy is there again that somebody needs.
    let lost = find_lost(folder, &records);
    Ok((sorted, lost))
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
                lost: Mutex::default(),
                saving: AsyncMutex::default(),
                looking: AsyncMutex::default(),
                opening: Arc::default(),
                is_left: AtomicBool::new(false),
                changed: Notify::new(),
            }),
            tasks: Mutex::default(),
        }
    }

    /// Resolves when something about them is another than before. Only one can
    /// wait for it. As long as somebody does, a save into a copy is noticed also
    /// after the end of its edit.
    pub async fn changed(&self) {
        loop {
            select! {
                () = self.shared.changed.notified() => return,
                () = sleep(LATE) => self.find_copies().await,
            }
        }
    }

    /// Reads what an earlier run has left. What somebody needs waits for them,
    /// and everything else is removed.
    async fn load(&self) -> Result<(), Fault> {
        let load = async {
            let store = self.shared.store.clone();
            let (records, lost) = on_pc(move || read_all(&store)).await?;
            for (is_needed, files, record) in records {
                match is_needed {
                    true => self.leave(files, record),
                    false => self.shared.ended().push((files, record)),
                }
            }
            let mut ended = self.shared.ended();
            ended.sort_by_key(|(_, record)| record.ended_at_ms);
            *self.shared.lost() = lost;
            Ok(())
        };
        let loaded = self.shared.is_loaded.get_or_try_init(|| load);
        loaded.await.copied()
    }

    /// Shows a copy that nobody is known to have open.
    fn leave(&self, files: Files, mut record: EditRecord) {
        // It has something else in it than what was thrown away.
        (record.ended_at_ms, record.unwanted) = (None, None);
        let (stop, _) = watch::channel(false);
        let edit = Arc::new(Edit::new(files, record, EditState::Leftover, stop));
        {
            // Whoever writes the list finds it in one of them.
            let mut edits = self.shared.edits();
            let mut ended = self.shared.ended();
            ended.retain(|(_, other)| other.id != edit.id);
            edits.push(edit.clone());
        }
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

    /// Shows those that have ended and whose copies are there again.
    async fn find_copies(&self) {
        let _looking = self.shared.looking.lock().await;
        let ended = self.shared.ended().clone();
        if ended.is_empty() {
            return;
        }
        let look = move || {
            let (mut back, mut gone) = (Vec::new(), HashSet::new());
            for (files, record) in ended {
                match files.look() {
                    Ok(None) => drop(gone.insert(record.id)),
                    Ok(Some(_)) if files.is_unsent(&record) => back.push((files, record)),
                    // A program can have kept it open until now.
                    Ok(Some(_)) => drop(files.remove_if_known(&record)),
                    // The next look tells more.
                    Err(_) => {}
                }
            }
            Ok((back, gone))
        };
        let Ok((back, gone)) = on_pc(look).await else {
            return;
        };
        {
            let mut ended = self.shared.ended();
            let mut surplus = ended.len().saturating_sub(MAX_ENDED);
            ended.retain(|(_, record)| {
                let goes = surplus > 0 && gone.contains(&record.id);
                surplus -= usize::from(goes);
                !goes
            });
        }
        if back.is_empty() {
            return;
        }
        for (files, record) in back {
            self.leave(files, record);
        }
        let _ = self.shared.save().await;
    }

    /// Fails when nobody can read what an earlier run has written down. Then the
    /// copies stay as they are.
    pub async fn list(&self) -> Result<EditList, Fault> {
        self.load().await?;
        self.find_copies().await;
        let edits = self.shared.edits().clone();
        let lost = self.shared.lost().clone();
        let folder = self.shared.store.folder().to_owned();
        let look = move || {
            let view = |path: PathBuf| {
                let copy = edit_copies::look(&folder.join(&path)).ok()??;
                let name = path.file_name()?.to_string_lossy().into_owned();
                Some(LostView {
                    id: lost_id(&path),
                    name,
                    mine: copy.into(),
                    version: version(Some(copy), false),
                })
            };
            Ok(EditList {
                edits: edits.iter().map(|edit| edit.view()).collect(),
                lost: lost.into_iter().filter_map(view).collect(),
            })
        };
        on_pc(look).await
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
                if on_pc(move || Ok(look.is_unsent())).await == Ok(true)
                    && let Ok(mut work) = shared.take(&edit).await
                {
                    let _ = shared.upload_soon(&edit, &mut work, Goal::Known).await;
                }
            });
        }
    }

    /// Whether something goes into a file that is there, which would stay broken
    /// if the app ended now.
    pub fn is_writing(&self) -> bool {
        let edits = self.shared.edits();
        edits.iter().any(|edit| edit.now().is_writing)
    }

    /// Waits until everything that was saved is on its server, or until somebody
    /// leaves the rest on this PC. Even then nothing is cut off that would leave
    /// a broken file there. `tell` gets what the window shows meanwhile. `false`
    /// when the app stays open after all.
    pub async fn settle(
        &self,
        is_closing: impl Fn() -> bool,
        tell: impl Fn(OperationCloseState),
    ) -> bool {
        let mut told = None;
        while is_closing() {
            let state = match self.obstacle().await {
                Some(state) => state,
                None => return is_closing(),
            };
            if told != Some(state) {
                tell(state);
                told = Some(state);
            }
            sleep(SOON).await;
        }
        false
    }

    /// Why the app should not end now.
    pub async fn obstacle(&self) -> Option<OperationCloseState> {
        let is_left = || self.shared.is_left.load(Ordering::Acquire);
        if !is_left() && self.unsent().await > 0 && !is_left() {
            return Some(OperationCloseState::EditsUnsent);
        }
        self.is_writing().then_some(OperationCloseState::Stopping)
    }

    /// The app ends, and what is not on a server stays on this PC. No upload
    /// begins from now on.
    pub fn leave_unsent(&self) {
        self.shared.is_left.store(true, Ordering::Release);
        for edit in &*self.shared.edits() {
            edit.close();
        }
    }

    /// The app does not end after all.
    pub fn go_on(&self) {
        self.shared.is_left.store(false, Ordering::Release);
        for edit in &*self.shared.edits() {
            edit.go_on();
        }
    }

    /// Opens a file in an editor, which `launch` starts. One that is edited
    /// already keeps its copy. When the person has to say first what should
    /// become of that, it is only told.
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
        self.find_copies().await;
        let (stop, stopped) = watch::channel(false);
        let host = Host::new(path.server());
        let mut line = Line::to(&self.shared.hub, host, Stop::when(stopped)).await?;
        let address = line.address()?;
        for _ in 0..OPEN_TRIES {
            let target = line.look(&path).await?;
            if let Some(refusal) = line.refusal(&target).await {
                return Err(refusal);
            }
            // Whoever opens it a second time waits for the first one.
            let keys = [target.key(&address)];
            let _turn = self.shared.opening.take(keys, &Stop::never()).await?;
            let Some(edit) = self.shared.find_file(&address, &target.place) else {
                let place = target.place;
                let how = (choice, launch);
                return self.open(path, address, place, stop, line, how).await;
            };
            if edit.now().is_ending {
                // The copy is about to go.
                let _work = edit.work.lock().await;
                continue;
            }
            if edit.now().waits_for_somebody() {
                return show(edit).await;
            }
            if !self.shared.renew(&edit, &mut line, &path, &target).await? {
                continue;
            }
            drop(line);
            let editor = edit.editor(choice).await?;
            launch(edit.files.copy(), editor).await?;
            return show(edit).await;
        }
        Err(changed())
    }

    async fn open<F: Future<Output = Result<(), Fault>>>(
        &self,
        path: RemotePath,
        address: String,
        place: Digest,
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
            to: None,
            place,
            size: None,
            mtime: None,
            digest: Digest::NOTHING,
            is_broken: false,
            copy: NO_COPY,
            unwanted: None,
            uploaded_at_ms: None,
            pending: None,
            ended_at_ms: None,
        };
        let files = Files::of(self.shared.store.folder(), &record);
        let hold = self.shared.hub.hold(record.path.server());
        let edit = Arc::new(Edit::new(files, record, EditState::Opening, stop));
        edit.set_hold(Some(hold));
        self.shared.edits().push(edit.clone());
        if self.shared.is_left.load(Ordering::Acquire) {
            // The app ends, and has not seen this one.
            edit.close();
        }
        self.shared.changed.notify_one();
        let editor = {
            let _work = edit.work.lock().await;
            let editor = self.shared.fetch(&edit, &mut line, choice).await;
            if editor.is_err() {
                edit.files.close().await;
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
            let record = edit.record();
            let remove = move |files: &Files| files.remove_if_known(&record);
            if edit.files.run(remove).await != Ok(false) {
                self.shared.end(&edit).await;
            }
        }
        self.follow(edit.clone());
        launched?;
        show(edit).await
    }

    /// Gives up a file that is still on its way here. Later it is not that what
    /// somebody wants to end.
    pub fn cancel_opening(&self, id: &str) -> Result<(), Fault> {
        self.find(id)?.cancel_opening()
    }

    /// Opens the copy once more as it is, without a look at the server.
    pub async fn reopen<F: Future<Output = Result<(), Fault>>>(
        &self,
        id: &str,
        choice: EditorChoice,
        launch: impl FnOnce(PathBuf, Editor) -> F,
    ) -> Result<(), Fault> {
        if let Some((_, path)) = self.find_lost(id) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let editor = editor(choice, name.into_owned(), path.clone()).await?;
            return launch(path, editor).await;
        }
        let edit = self.find(id)?;
        if edit.files.run(Files::look).await?.is_none() {
            let _work = self.shared.take(&edit).await?;
        }
        let editor = edit.editor(choice).await?;
        launch(edit.files.copy(), editor).await?;
        if edit.now().is_leftover {
            let hold = self.shared.hub.hold(edit.record().path.server());
            edit.set_hold(Some(hold));
            edit.now().is_leftover = false;
            self.shared.changed.notify_one();
        }
        Ok(())
    }

    fn find(&self, id: &str) -> Result<Arc<Edit>, Fault> {
        let edits = self.shared.edits();
        let edit = edits.iter().find(|edit| edit.id == id).cloned();
        edit.ok_or_else(|| Fault::new(FaultCode::StaleRequest))
    }

    /// A file that nothing is written down about, and where it is.
    fn find_lost(&self, id: &str) -> Option<(PathBuf, PathBuf)> {
        let lost = self.shared.lost();
        let path = lost.iter().find(|path| lost_id(path) == id)?;
        Some((path.clone(), self.shared.store.folder().join(path)))
    }

    /// Uploads what is in the copy without waiting for a save.
    pub async fn upload_now(&self, id: &str) -> Result<(), Fault> {
        let edit = self.find(id)?;
        let mut work = self.shared.take(&edit).await?;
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
        let mut work = self.shared.take_question(&edit).await?;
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
        let mut work = self.shared.take_question(&edit).await?;
        let path = edit.record().path;
        let mut line = self.shared.line(&edit).await?;
        let target = line.fetch(&path, &edit.files, false).await?;
        let read = |files: &Files| {
            files.protect_theirs()?;
            Ok(files.fetched()?.digest)
        };
        let digest = Some(edit.files.run(read).await?);
        work.shown = Some(Shown { target, digest });
        edit.now().state = work.question();
        self.shared.changed.notify_one();
        launch(edit.files.theirs(), edit.files.copy()).await
    }

    /// Ends an edit and removes its copy. What is not on the server goes there
    /// before that, and when it cannot the edit goes on.
    pub async fn finish(&self, id: &str) -> Result<(), Fault> {
        let edit = self.find(id)?;
        edit.now().is_ending = true;
        let finished = self.try_to_finish(&edit).await;
        edit.now().is_ending = false;
        finished
    }

    async fn try_to_finish(&self, edit: &Edit) -> Result<(), Fault> {
        let mut work = edit.work.lock().await;
        for _ in 0..FINISH_TRIES {
            if edit.is_over() {
                return Ok(());
            }
            self.shared.restore(edit).await?;
            if edit.files.run(Files::look).await?.is_some() {
                let upload = self.shared.upload_soon(edit, &mut work, Goal::Known);
                upload.await?;
            }
            let record = edit.record();
            let remove = move |files: &Files| files.remove_if_known(&record);
            // Otherwise somebody has saved it at the last moment. A program can
            // also have it open. Then it is removed later.
            if !edit.is_over() && edit.files.run(remove).await != Ok(false) {
                self.shared.end(edit).await;
            }
        }
        Err(Fault::new(FaultCode::Busy))
    }

    /// Ends an edit without uploading anything more, and throws away what is in
    /// its copy. Fails when that is not the `version` any more that the person has
    /// seen: somebody has saved it again, or the file on the server has just been
    /// broken, and the copy can still mend that.
    pub async fn discard(&self, id: &str, version: &str) -> Result<(), Fault> {
        if let Some((name, _)) = self.find_lost(id) {
            return self.discard_lost(name, version).await;
        }
        let edit = self.find(id)?;
        if edit.state() == EditState::Opening || show(edit.clone()).await?.version != version {
            return Err(Fault::new(FaultCode::StaleRequest));
        }
        edit.now().is_ending = true;
        edit.stop();
        let _work = edit.work.lock().await;
        let discarded = self.try_to_discard(&edit, version).await;
        edit.now().is_ending = false;
        if discarded.is_err() {
            edit.go_on();
        }
        discarded
    }

    async fn try_to_discard(&self, edit: &Edit, seen: &str) -> Result<(), Fault> {
        if edit.is_over() {
            return Ok(());
        }
        let copy = edit.files.run(Files::look).await?;
        let is_broken = edit.is_broken();
        if version(copy, is_broken) != seen {
            let has_broken = is_broken && version(copy, false) == seen;
            return Err(Fault::new(match has_broken {
                true => FaultCode::PartlyWritten,
                false => FaultCode::StaleRequest,
            }));
        }
        let discarded = edit.files.run(move |files| files.discard(copy)).await?;
        let unwanted = match discarded {
            Discarded::Gone => None,
            Discarded::Held(content) => Some(content),
            Discarded::Newer => return Err(Fault::new(FaultCode::StaleRequest)),
        };
        edit.change(|record| {
            record.give_up();
            (record.to, record.unwanted) = (None, unwanted);
        });
        self.shared.end(edit).await;
        Ok(())
    }

    async fn discard_lost(&self, name: PathBuf, seen: &str) -> Result<(), Fault> {
        let folder = self.shared.store.folder().to_owned();
        let (file, seen) = (name.clone(), seen.to_owned());
        let discard = move || {
            let copy = edit_copies::look(&folder.join(&file))?;
            match copy.filter(|copy| version(Some(*copy), false) == seen) {
                Some(copy) => edit_copies::discard(&folder, &file, copy),
                None => Ok(None),
            }
        };
        let left = on_pc(discard).await?;
        let left = left.ok_or_else(|| Fault::new(FaultCode::StaleRequest))?;
        {
            let mut lost = self.shared.lost();
            lost.retain(|lost| *lost != name && !left.contains(lost));
            lost.extend(left);
        }
        self.shared.changed.notify_one();
        Ok(())
    }

    /// Ends all uploads, and none begins after that. What goes into a file that is
    /// there gets some time for it. What is not on the server by then is shown at
    /// the next start.
    pub async fn shutdown(&self) {
        self.leave_unsent();
        let edits = self.shared.edits().clone();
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
        for edit in &edits {
            edit.now().is_shut = true;
        }
        self.shared.changed.notify_one();
    }
}

impl Shared {
    fn edits(&self) -> MutexGuard<'_, Vec<Arc<Edit>>> {
        self.edits.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whoever needs the edits as well takes them first.
    fn ended(&self) -> MutexGuard<'_, Vec<(Files, EditRecord)>> {
        self.ended.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lost(&self) -> MutexGuard<'_, Vec<PathBuf>> {
        self.lost.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// Writes down what goes on, for the next start of the app. What is still on
    /// its way here has nothing yet that somebody could need.
    async fn save(&self) -> Result<(), Fault> {
        let _saving = self.saving.lock().await;
        let records = {
            let edits = self.edits();
            let ended = self.ended();
            let is_here = |edit: &&Arc<Edit>| edit.state() != EditState::Opening;
            let edits = edits.iter().filter(is_here).map(|edit| edit.record());
            let ended = ended.iter().map(|(_, record)| record.clone());
            edits.chain(ended).collect::<Vec<_>>()
        };
        let store = self.store.clone();
        on_pc(move || store.save(&records)).await
    }

    async fn end(&self, edit: &Edit) {
        if edit.is_over() {
            return;
        }
        let mut record = edit.record();
        record.ended_at_ms = Some(now_ms());
        {
            // Whoever writes the list finds it in one of them.
            let mut edits = self.edits();
            let mut ended = self.ended();
            edits.retain(|other| other.id != edit.id);
            ended.push((edit.files.clone(), record));
        }
        self.forget(edit);
        // Without it the next start only finds that the copy is gone.
        let _ = self.save().await;
    }

    /// Nobody else does anything for this edit as long as somebody has this. Its
    /// copy is there again if it was removed and something in it is needed.
    async fn take<'a>(&self, edit: &'a Edit) -> Result<AsyncMutexGuard<'a, Work>, Fault> {
        let work = edit.work.lock().await;
        if edit.is_over() {
            return Err(Fault::new(FaultCode::StaleRequest));
        }
        self.restore(edit).await?;
        Ok(work)
    }

    /// The same for the answer to the question of a conflict.
    async fn take_question<'a>(&self, edit: &'a Edit) -> Result<AsyncMutexGuard<'a, Work>, Fault> {
        let work = self.take(edit).await?;
        match edit.state() {
            EditState::Conflict { .. } => Ok(work),
            _ => Err(Fault::new(FaultCode::StaleRequest)),
        }
    }

    /// Only for whoever has the work of it.
    async fn restore(&self, edit: &Edit) -> Result<(), Fault> {
        let record = edit.record();
        edit.files.run(move |files| files.restore(&record)).await
    }

    /// The connection for something about an edit. Another server that has got
    /// the name is refused. Nobody looks at the app when they save something in an
    /// editor, so it is also tried when that has not worked before.
    async fn line(&self, edit: &Edit) -> Result<Line, Fault> {
        if edit.now().is_shut {
            return Err(Fault::new(FaultCode::WorkerUnavailable));
        }
        let record = edit.record();
        self.hub.forget_failure(record.path.server());
        let host = Host::known(record.path.server(), &record.address);
        let stop = Stop::when(edit.stop.subscribe());
        Line::to(&self.hub, host, stop).await
    }

    /// Makes the copy of a file that was not edited before. It is written down
    /// what will be in it before it is there.
    async fn fetch(
        &self,
        edit: &Edit,
        line: &mut Line,
        choice: EditorChoice,
    ) -> Result<Editor, Fault> {
        let record = edit.record();
        let target = line.fetch(&record.path, &edit.files, true).await?;
        if target.place != record.place {
            // A link leads elsewhere by now, where another edit can be.
            return Err(changed());
        }
        let fetched = edit.files.run(Files::fetched).await?;
        let editor = editor_for(choice, &record.name, &fetched.head, has_vscode())?;
        edit.opens(&target, &fetched)?;
        self.save().await?;
        if !edit.files.run(Files::install).await? {
            return Err(Fault::new(FaultCode::DestinationExists));
        }
        self.changed.notify_one();
        Ok(editor)
    }

    /// Fetches a file again that somebody else has changed, or whose copy is
    /// gone, before it is opened another time by `path`. Nothing that was saved
    /// here goes away for that. `false` when this is not the edit of it any more.
    async fn renew(
        &self,
        edit: &Edit,
        line: &mut Line,
        path: &RemotePath,
        target: &Target,
    ) -> Result<bool, Fault> {
        // An upload can be under way. Nobody has to wait for that.
        let Ok(mut work) = timeout(SOON, edit.work.lock()).await else {
            return Ok(true);
        };
        let before = edit.record();
        if edit.is_over() || before.place != target.place {
            return Ok(false);
        }
        self.restore(edit).await?;
        if before.is_settled() && before.to.is_none() && before.path != *path {
            // The other way can lead elsewhere by now.
            edit.change(|record| record.path = path.clone());
            edit.set_hold(Some(self.hub.hold(path.server())));
            self.save().await?;
        }
        let record = edit.record();
        let look = move |files: &Files| Ok((files.look()?.is_none(), files.is_unsent(&record)));
        let (is_gone, is_unsent) = edit.files.run(look).await?;
        let is_known = is_told(&stamp(&before)) && target.stamp() == Some(stamp(&before));
        let may_go = !is_unsent && edit.state() == EditState::Watching;
        if !is_gone && (is_known || !may_go) {
            return Ok(true);
        }
        let target = line.fetch(path, &edit.files, true).await?;
        if target.place != before.place {
            edit.files.close().await;
            return Ok(false);
        }
        // Somebody can save it right after it is there.
        let renew = move |files: &Files| {
            let fetched = files.fetched()?;
            let is_renewed = files.renew(&before)?;
            files.close_theirs();
            Ok(is_renewed.then_some(fetched))
        };
        // The editor does not let go of it, or there is something new in it. The
        // next upload shows that there are two versions then.
        if let Some(fetched) = edit.files.run(renew).await? {
            edit.now().fetched(&target, &fetched);
            (work.shown, work.seen, work.again) = (None, None, None);
            self.save().await?;
            self.changed.notify_one();
        }
        Ok(true)
    }

    /// Looks at the copy of an edit until it ends, and uploads what is saved.
    async fn follow(self: Arc<Self>, edit: Arc<Edit>) {
        let mut pause = LOOK;
        loop {
            sleep(pause).await;
            pause = LOOK;
            let mut work = edit.work.lock().await;
            if edit.is_over() {
                return;
            }
            if edit.is_stopped() {
                // It goes on when nobody ends it after all.
                work.seen = None;
                continue;
            }
            let copy = edit.files.run(Files::look).await;
            let record = edit.record();
            let is_needed = |now: &CopyStamp| {
                *now != record.copy || !record.is_settled() || record.to.is_some()
            };
            let Some(now) = copy.ok().flatten().filter(is_needed) else {
                work.seen = None;
                continue;
            };
            if !work.is_still(now, &record, STILL) {
                pause = STILL;
                continue;
            }
            let may_go = match edit.state() {
                EditState::Watching => true,
                EditState::Failed { .. } => {
                    work.tried != Some(now)
                        || self.is_connected_anew(&record, &work)
                        || self.is_worth_a_try(&edit, &mut work).await
                }
                _ => false,
            };
            if may_go {
                // Whoever looks at the list sees what is wrong.
                let _ = self.upload(&edit, &mut work, Goal::Known, now).await;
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

    /// The same as `upload` for somebody who waits for it. What a program is just
    /// writing is not sent for them either.
    async fn upload_soon(&self, edit: &Edit, work: &mut Work, goal: Goal) -> Result<(), Fault> {
        let end = Instant::now() + PATIENCE;
        loop {
            let now = edit.files.run(Files::look).await?;
            let now = now.ok_or_else(|| Fault::new(FaultCode::NotFound))?;
            if work.is_still(now, &edit.record(), SOON) {
                match self.upload(edit, work, goal, now).await {
                    Ok(()) => return Ok(()),
                    Err(Trouble::Busy) => {}
                    Err(
                        Trouble::Fault(fault)
                        | Trouble::Question(fault)
                        | Trouble::Undecided(fault),
                    ) => return Err(fault),
                }
            }
            if Instant::now() >= end {
                return Err(Fault::new(FaultCode::Busy));
            }
            sleep(SOON).await;
        }
    }

    /// Uploads the copy, which has looked like `now` for a while, unless that is
    /// on the server already.
    async fn upload(
        &self,
        edit: &Edit,
        work: &mut Work,
        goal: Goal,
        now: CopyStamp,
    ) -> Result<(), Trouble> {
        let before = (edit.state(), edit.now().is_held);
        let done = self.try_to_upload(edit, work, goal, now).await;
        let state = match (&done, &before.0) {
            (Ok(()), _) => EditState::Watching,
            (Err(Trouble::Question(_)), _) => work.question(),
            (Err(Trouble::Fault(fault)), _) if fault.code != FaultCode::Cancelled => {
                let session = self.hub.connected(edit.record().path.server());
                work.session = session.map(|session| Arc::downgrade(&session));
                EditState::Failed { code: fault.code }
            }
            // Their answer counts from now on, and nobody has to ask again.
            (_, EditState::Conflict { .. }) if work.shown.is_none() => EditState::Watching,
            (_, before) => before.clone(),
        };
        match &done {
            Err(Trouble::Fault(fault)) if fault.code == FaultCode::Cancelled => work.tried = None,
            Err(Trouble::Fault(fault))
                if !edit.record().is_settled() || is_about_the_way(fault) =>
            {
                // Otherwise the time of the next try is known.
                if work.again.is_none() {
                    work.put_off();
                }
            }
            Err(Trouble::Busy) => {}
            _ => work.again = None,
        }
        let is_held = match &done {
            Err(Trouble::Busy) => work.held.get_or_insert_with(Instant::now).elapsed() >= HELD,
            _ => {
                work.held = None;
                false
            }
        };
        let after = (state, is_held);
        let is_same = matches!(done, Err(Trouble::Busy)) && after == before;
        {
            let mut now = edit.now();
            (now.state, now.is_held) = after;
            now.is_writing = false;
        }
        if done.is_ok() {
            work.shown = None;
            if edit.now().is_leftover {
                let record = edit.record();
                let remove = move |files: &Files| files.remove_if_known(&record);
                match edit.files.run(remove).await {
                    Ok(false) => edit.now().state = EditState::Leftover,
                    _ => self.end(edit).await,
                }
            }
        }
        if !is_same {
            self.changed.notify_one();
        }
        done
    }

    async fn try_to_upload(
        &self,
        edit: &Edit,
        work: &mut Work,
        goal: Goal,
        now: CopyStamp,
    ) -> Result<(), Trouble> {
        let digest = edit.files.run(move |files| files.take(now)).await?;
        let mut mine = Taken {
            copy: now,
            digest: digest.ok_or(Trouble::Busy)?,
            source: None,
        };
        work.tried = Some(now);
        let record = edit.record();
        let is_there = mine.digest == record.digest && record.is_settled() && record.to.is_none();
        if goal == Goal::Known && is_there {
            edit.change(|record| record.copy = now);
            return Ok(());
        }
        edit.now().state = EditState::Uploading;
        self.changed.notify_one();
        let mut line = match self.line(edit).await {
            Err(fault) if goal != Goal::Known => return Err(Trouble::Undecided(fault)),
            line => line?,
        };
        line.clean_up(&mut work.parts).await;
        let done = self.put_where_it_belongs(edit, work, &mut line, &mut mine, goal);
        let done = done.await;
        work.parts = line.left();
        let record = edit.record();
        let settle = move |files: &Files| {
            files.settled(&record);
            Ok(())
        };
        let _ = edit.files.run(settle).await;
        done
    }

    async fn put_where_it_belongs(
        &self,
        edit: &Edit,
        work: &mut Work,
        line: &mut Line,
        mine: &mut Taken,
        goal: Goal,
    ) -> Result<(), Trouble> {
        match goal {
            Goal::Known => {}
            Goal::Shown => self.take_over(edit, work, line).await?,
            Goal::Beside(language) => {
                return self.put_beside(edit, work, line, mine, language).await;
            }
        }
        if let Some(to) = edit.record().to {
            match self.put_to(edit, line, mine, &to).await {
                Ok(true) => return Ok(()),
                // An earlier version of it has arrived there.
                Ok(false) => {}
                Err(fault) => return Err(self.refused(edit, work, line, fault).await),
            }
        }
        self.put_over(edit, work, line, mine).await
    }

    /// Somebody wants the copy in the place of what was shown to them. So that is
    /// the known version from now on, if it is still there.
    async fn take_over(
        &self,
        edit: &Edit,
        work: &mut Work,
        line: &mut Line,
    ) -> Result<(), Trouble> {
        let path = edit.record().path;
        let target = line.look(&path).await.map_err(Trouble::Undecided)?;
        let shown = work.shown.as_ref();
        let Some(shown) = shown.filter(|shown| !target.is_another(&shown.target)) else {
            return Err(self.ask_again(edit, work, line).await);
        };
        if target.is_blocked() {
            return Err(self.ask_again(edit, work, line).await);
        }
        let digest = shown.digest.unwrap_or(Digest::NOTHING);
        edit.change(|record| {
            record.give_up();
            match target.stamp() {
                Some(stamp) => {
                    (record.size, record.mtime) = (stamp.size, stamp.mtime);
                    (record.place, record.digest) = (target.place, digest);
                    // What is in the copy counts, whatever it looks like.
                    record.copy = NO_COPY;
                }
                // Nothing is there any more.
                None => record.to = Some(path),
            }
        });
        self.save().await.map_err(Trouble::Undecided)?;
        work.shown = None;
        Ok(())
    }

    /// Puts the copy into the place of the file, as long as that is the known
    /// version.
    async fn put_over(
        &self,
        edit: &Edit,
        work: &mut Work,
        line: &mut Line,
        mine: &mut Taken,
    ) -> Result<(), Trouble> {
        let path = edit.record().path;
        let done = async {
            let target = line.look(&path).await?;
            match self.is_to_go(edit, line, &target, mine).await? {
                true => self.put(edit, line, &target, mine, &path).await,
                false => Ok(()),
            }
        };
        match done.await {
            Err(Fault {
                code: FaultCode::RemoteChanged | FaultCode::DestinationExists,
                ..
            }) => Err(self.ask(edit, work, line, changed()).await),
            done => Ok(done?),
        }
    }

    /// Puts it beside the file, where nothing is. That is where it belongs from
    /// then on, also when it does not work at once.
    async fn put_beside(
        &self,
        edit: &Edit,
        work: &mut Work,
        line: &mut Line,
        mine: &mut Taken,
        language: NameLanguage,
    ) -> Result<(), Trouble> {
        let path = edit.record().path;
        let parts = path.parent().zip(path.name());
        let (folder, name) = parts.ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
        let units = match self.hub.has_windows(&path) {
            true => Units::Windows,
            false => Units::Bytes,
        };
        for number in 1..=NAMES {
            let to = folder.join(&changed_name(name, language, units, number))?;
            let target = line.look(&to).await.map_err(Trouble::Undecided)?;
            if !target.is_free() {
                continue;
            }
            edit.change(|record| {
                record.give_up();
                record.to = Some(to.clone());
            });
            self.save().await?;
            match self.put_to(edit, line, mine, &to).await {
                Ok(_) => {
                    work.shown = None;
                    return Ok(());
                }
                // Somebody has just taken it.
                Err(fault) if fault.code == FaultCode::DestinationExists => {
                    edit.change(|record| record.to = None);
                }
                Err(fault) => return Err(self.refused(edit, work, line, fault).await),
            }
        }
        Err(Trouble::Undecided(Fault::new(FaultCode::DestinationExists)))
    }

    /// Puts it where somebody has said, if nothing is there. `false` when it was
    /// there already, but with less in it.
    async fn put_to(
        &self,
        edit: &Edit,
        line: &mut Line,
        mine: &mut Taken,
        to: &RemotePath,
    ) -> Result<bool, Fault> {
        let target = line.look(to).await?;
        if target.is_free() {
            self.put(edit, line, &target, mine, to).await?;
            return Ok(true);
        }
        // An upload can have arrived without an answer.
        let Some(digest) = self.is_ours(edit, line, &target).await? else {
            edit.change(EditRecord::give_up);
            return Err(Fault::new(FaultCode::DestinationExists));
        };
        let is_mine = digest == mine.digest;
        let copy = if is_mine { mine.copy } else { NO_COPY };
        let there = target.stamp().unwrap_or_default();
        let arrived = self.arrived(edit, &target, there, (copy, digest), to);
        arrived.await;
        Ok(is_mine)
    }

    /// What is in `target` if that is what was on its way when it broke.
    async fn is_ours(
        &self,
        edit: &Edit,
        line: &mut Line,
        target: &Target,
    ) -> Result<Option<Digest>, Fault> {
        let pending = edit.record().pending;
        let (Some(pending), Some(there)) = (pending, target.stamp()) else {
            return Ok(None);
        };
        let sent = edit.files.run(|files| Ok(files.pending_size())).await?;
        let may_be = there.size.is_none_or(|size| Some(size) == sent);
        if !may_be || !line.read(target, &edit.files).await? {
            return Ok(None);
        }
        let digest = self.read_theirs(edit).await?;
        Ok(Some(digest).filter(|digest| *digest == pending.digest))
    }

    async fn read_theirs(&self, edit: &Edit) -> Result<Digest, Fault> {
        let read = |files: &Files| {
            let digest = files.fetched()?.digest;
            files.close_theirs();
            Ok(digest)
        };
        edit.files.run(read).await
    }

    /// What is wrong when it cannot go where somebody has said. As long as it may
    /// have come there, or can come there later, it goes nowhere else. Otherwise
    /// they have to say something else.
    async fn refused(
        &self,
        edit: &Edit,
        work: &mut Work,
        line: &mut Line,
        fault: Fault,
    ) -> Trouble {
        let is_open = edit.record().pending.is_some()
            || is_about_the_way(&fault)
            || fault.code == FaultCode::Cancelled;
        if is_open {
            work.shown = None;
            return Trouble::Fault(fault);
        }
        let trouble = self.ask(edit, work, line, fault).await;
        match &trouble {
            Trouble::Question(_) => {
                edit.change(|record| record.to = None);
                let _ = self.save().await;
            }
            // It is not asked yet.
            _ => work.shown = None,
        }
        trouble
    }

    /// Something else is there than what an answer was about.
    async fn ask_again(&self, edit: &Edit, work: &mut Work, line: &mut Line) -> Trouble {
        match self.ask(edit, work, line, changed()).await {
            Trouble::Fault(fault) => Trouble::Undecided(fault),
            asked => asked,
        }
    }

    /// Lets the person say what should become of the copy and of what is there
    /// now, and tells them `why`.
    async fn ask(&self, edit: &Edit, work: &mut Work, line: &mut Line, why: Fault) -> Trouble {
        match self.look_closely(edit, line).await {
            Ok(shown) => {
                work.shown = Some(shown);
                Trouble::Question(why)
            }
            Err(fault) => Trouble::Fault(fault),
        }
    }

    /// What is in the place of the file now, and what is in it when that does not
    /// take long.
    async fn look_closely(&self, edit: &Edit, line: &mut Line) -> Result<Shown, Fault> {
        let path = edit.record().path;
        let target = line.look(&path).await?;
        let size = target.stamp().map(|stamp| stamp.size);
        if size.is_some_and(|size| size.is_none_or(|size| size <= SMALL)) {
            match line.fetch(&path, &edit.files, false).await {
                Ok(target) => {
                    let digest = Some(self.read_theirs(edit).await?);
                    return Ok(Shown { target, digest });
                }
                Err(fault) if is_about_the_way(&fault) || fault.code == FaultCode::Cancelled => {
                    return Err(fault);
                }
                // It cannot be read, or changes all the time.
                Err(_) => edit.files.close().await,
            }
        }
        let digest = None;
        Ok(Shown { target, digest })
    }

    /// Whether `mine` still has to go to `target`. Fails when something is there
    /// that nobody here knows.
    async fn is_to_go(
        &self,
        edit: &Edit,
        line: &mut Line,
        target: &Target,
        mine: &Taken,
    ) -> Result<bool, Fault> {
        let record = edit.record();
        let there = target.stamp().filter(|_| target.place == record.place);
        let there = there.ok_or_else(changed)?;
        let pending = record.pending.as_ref();
        let piece = pending.and_then(|pending| pending.piece);
        let is_large = there.size.is_some_and(|size| size > SMALL);
        let looks_same = is_told(&there) && there == stamp(&record);
        if looks_same && piece.is_none() && (is_large || record.digest == Digest::NOTHING) {
            return Ok(true);
        }
        // Somebody can have changed it within the same second, or nothing but its
        // time, and what was on its way can have arrived. Only the content tells.
        if let Some(size) = there.size {
            let sent = match pending {
                Some(_) => edit.files.run(|files| Ok(files.pending_size())).await?,
                None => None,
            };
            let is_rest = sent.is_some_and(|sent| size == sent || piece.is_some() && size < sent);
            let was_there = record.size.is_none_or(|before| before == size);
            if size > MOST || !(is_rest || was_there || size == mine.copy.size) {
                return Err(changed());
            }
        }
        if !line.read(target, &edit.files).await? {
            return Err(changed());
        }
        let look = move |files: &Files| {
            let digest = files.fetched()?.digest;
            let is_part = match piece {
                Some(piece) => files.is_part(piece)?,
                None => false,
            };
            files.close_theirs();
            Ok((digest, is_part))
        };
        let (digest, is_part) = edit.files.run(look).await?;
        if digest == mine.digest {
            let mine = (mine.copy, mine.digest);
            let arrived = self.arrived(edit, target, there, mine, &record.path);
            arrived.await;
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
        if piece.is_some() {
            // What tells whose the half is makes way for the next upload.
            self.save().await?;
        }
        Ok(true)
    }

    /// Puts `mine` to `target`, which is at `path`.
    async fn put(
        &self,
        edit: &Edit,
        line: &mut Line,
        target: &Target,
        mine: &mut Taken,
        path: &RemotePath,
    ) -> Result<(), Fault> {
        let content = (mine.copy, mine.digest);
        let source = mine.source(&edit.files).await?;
        let mut put = self.put_anew(edit, line, target, source, content.1).await;
        if matches!(put, Ok(Put::Later)) {
            put = self.put_into(edit, line, target, source, content.1).await;
        }
        let outcome = match put {
            Ok(Put::Done { stamp, .. }) => Outcome::Arrived(stamp),
            Ok(Put::Later) => Outcome::Same(Fault::new(FaultCode::UnsupportedProvider)),
            Err(error) => line.look_after(error).await,
        };
        let fault = match outcome {
            Outcome::Arrived(stamp) => {
                self.arrived(edit, target, stamp, content, path).await;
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
        edit.begins(mine, None)?;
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
        edit.begins(mine, Some(line.piece()?))?;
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
            (record.path, record.to) = (path.clone(), None);
            (record.size, record.mtime) = (there.size, there.mtime);
            (record.copy, record.digest) = mine;
            record.place = target.place;
            record.settle();
            record.uploaded_at_ms = Some(now_ms());
        });
        edit.files.close().await;
        // If that fails, the next start finds out that it is there.
        let _ = self.save().await;
    }
}

impl Now {
    fn is_partly(&self) -> bool {
        let pending = self.record.pending.as_ref();
        pending.is_some_and(|pending| pending.piece.is_some())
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

    /// Whether somebody has to say what should become of the copy before it is
    /// edited any further.
    fn waits_for_somebody(&self) -> bool {
        self.is_leftover || matches!(self.state, EditState::Conflict { .. })
    }

    /// What was fetched is the same here and there.
    fn fetched(&mut self, target: &Target, fetched: &Fetched) {
        let stamp = target.stamp().unwrap_or_default();
        let record = &mut self.record;
        (record.size, record.mtime) = (stamp.size, stamp.mtime);
        (record.place, record.digest) = (target.place, fetched.digest);
        (record.copy, record.to) = (fetched.stamp, None);
        record.settle();
        self.state = EditState::Watching;
    }
}

fn is_told(stamp: &RemoteStamp) -> bool {
    stamp.size.is_some() && stamp.mtime.is_some()
}

/// What the window calls a file that nothing is written down about.
fn lost_id(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// How a file begins.
fn head(path: &Path) -> Result<Vec<u8>, Fault> {
    let mut head = Vec::new();
    let file = File::open(path)?;
    file.take(HEAD as u64).read_to_end(&mut head)?;
    Ok(head)
}
