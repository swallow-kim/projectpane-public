#![cfg(windows)]
//! Files on servers that are edited with a program on this PC. With the ssh.exe
//! of Windows and test servers, and without anything of the user's own. No
//! editor is started: the tests write into the copies as one does.

#[path = "support/credentials.rs"]
mod credentials;
#[path = "support/remote_app.rs"]
mod remote_app;
#[path = "support/ssh_client.rs"]
mod ssh_client;
#[path = "support/ssh_server.rs"]
mod ssh_server;

use std::{
    fs::{self, File, OpenOptions},
    future::ready,
    io::{self, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use FaultCode::*;
use OperationCloseState::{EditsUnsent, Stopping};
use projectpane_core::{
    domain::{Fault, FaultCode},
    platform::editors::{Editor, EditorChoice},
    services::{
        copy_jobs::NameLanguage,
        operations::OperationCloseState,
        remote::{
            ConnectHow,
            edits::{ConflictAnswer, EditList, EditState, EditView, LostView, Mine, RemoteEdits},
            replace::RemoteStamp,
            transfer::Choice::Overwrite,
        },
    },
};
use remote_app::{
    App, Done, LARGE, all_files, code, count, large, name, on, saved, set_time, up_to,
};
use ssh_client::{SOON, server, time_goes_by, until};
use ssh_server::{Login, TestServer, TestServerOptions, disk::OTHER};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

/// Long enough for everything that a save brings about by itself.
const A_WHILE: Duration = Duration::from_secs(4);

/// Somebody with an editor.
struct Desk {
    app: App,
    edits: RemoteEdits,
    /// The data folder of the app.
    data: TempDir,
    opened: Arc<Mutex<Vec<(PathBuf, Editor)>>>,
}

impl Desk {
    fn at(server: &TestServer) -> Self {
        Self::with(App::new([("web", server)]))
    }

    fn with(app: App) -> Self {
        let data = tempfile::tempdir().unwrap();
        Self {
            edits: RemoteEdits::new(data.path(), app.hub.clone()),
            app,
            data,
            opened: Arc::default(),
        }
    }

    /// The app ends and starts again.
    fn start_again(&mut self) {
        self.edits = RemoteEdits::new(self.data.path(), self.app.hub.clone());
    }

    async fn begin(&self, path: &str) -> Result<EditView, Fault> {
        let opened = self.opened.clone();
        let launch = move |path, editor| {
            opened.lock().unwrap().push((path, editor));
            ready(Ok(()))
        };
        let begin = self.edits.begin(on(path), EditorChoice::Notepad, launch);
        timeout(SOON, begin).await.expect("it opens soon")
    }

    async fn reopen(&self, id: &str) -> Result<(), Fault> {
        let opened = self.opened.clone();
        let launch = move |path, editor| {
            opened.lock().unwrap().push((path, editor));
            ready(Ok(()))
        };
        let reopen = self.edits.reopen(id, EditorChoice::Notepad, launch);
        timeout(SOON, reopen).await.expect("it opens soon")
    }

    async fn list(&self) -> Vec<EditView> {
        self.edits.list().await.unwrap().edits
    }

    /// Throws away what somebody has just seen of it.
    async fn discard(&self, edit: &EditView) -> Result<(), Fault> {
        self.edits.discard(&edit.id, &edit.version).await
    }

    /// Opens a file and gives the path of its copy on this PC.
    async fn open(&self, path: &str) -> PathBuf {
        self.begin(path).await.unwrap();
        self.opened.lock().unwrap().last().unwrap().0.clone()
    }

    /// Waits until the only file that is edited is like this.
    async fn until(&self, is: impl Fn(&EditView) -> bool) -> EditView {
        let look = async {
            loop {
                if let [edit] = &self.list().await[..]
                    && is(edit)
                {
                    return edit.clone();
                }
                sleep(Duration::from_millis(20)).await;
            }
        };
        match timeout(SOON, look).await {
            Ok(edit) => edit,
            Err(_) => panic!("they stay like this: {:?}", self.list().await),
        }
    }

    async fn until_failed(&self) -> EditView {
        let has_failed = |edit: &EditView| matches!(edit.state, EditState::Failed { .. });
        self.until(has_failed).await
    }

    async fn until_uploaded(&self) -> EditView {
        let is_done = |edit: &EditView| edit.state == EditState::Watching && !edit.unsent;
        self.until(is_done).await
    }

    async fn until_conflict(&self) -> (EditView, Option<RemoteStamp>) {
        let is_conflict = |edit: &EditView| matches!(edit.state, EditState::Conflict { .. });
        let edit = self.until(is_conflict).await;
        let EditState::Conflict { server, .. } = edit.state else {
            unreachable!();
        };
        (edit, server)
    }

    async fn resolve(&self, edit: &EditView, answer: ConflictAnswer) -> Result<(), Fault> {
        let resolve = self.edits.resolve(&edit.id, answer, NameLanguage::Ko);
        timeout(SOON, resolve).await.expect("it is done soon")
    }

    /// All that the app has written for this, but for the list of them.
    fn all_files(&self) -> Vec<PathBuf> {
        let mut files = all_files(self.data.path());
        files.retain(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            path.is_file() && !name.starts_with("index.json")
        });
        files
    }
}

/// A file as the person finds it, that nobody has touched for long.
fn write(server: &ssh_server::Shared, path: &str, content: impl AsRef<[u8]>) {
    server.write(path, content);
    server.change(path, |file| file.time = 1_600_000_000);
}

/// Everything that the server does for one connection takes this long.
fn hold(_: &ssh_server::Shared) {
    thread::sleep(Duration::from_millis(600));
}

fn cut(server: &ssh_server::Shared) {
    server.drop_connections();
}

/// How often a file was written and has got its name after that.
fn uploads(server: &ssh_server::Shared) -> usize {
    count(server, "posix-rename ") + count(server, "rename ") + count(server, "truncate ")
}

/// Waits until the server has nothing more to do.
async fn until_quiet(server: &ssh_server::Shared) -> usize {
    loop {
        let asked = server.requests().len();
        sleep(Duration::from_millis(300)).await;
        if server.requests().len() == asked {
            return asked;
        }
    }
}

// ------------------------------------------------------------ what is saved

#[tokio::test]
async fn a_save_reaches_the_server_within_two_seconds() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);

    let copy = desk.open("web/srv/config.yml").await;
    assert_eq!(copy.file_name().unwrap(), "config.yml");
    assert_eq!(fs::read(&copy).unwrap(), b"old");
    let edit = desk.until_uploaded().await;
    assert_eq!(
        (edit.path, edit.uploaded_at_ms),
        (on("web/srv/config.yml"), None)
    );

    // The PC can be busy with other tests, but not each time.
    let mut times = Vec::new();
    for content in ["new", "newer", "newest"] {
        fs::write(&copy, content).unwrap();
        let saved = Instant::now();
        until(|| server.read("/srv/config.yml") == content.as_bytes()).await;
        times.push(saved.elapsed());
        desk.until_uploaded().await;
    }
    let quickest = *times.iter().min().unwrap();
    assert!(quickest < Duration::from_secs(2), "{times:?}");
    assert!(desk.until_uploaded().await.uploaded_at_ms.is_some());
    assert_eq!(server.names("/srv"), ["config.yml"]);
}

/// What has just changed is looked at again before it is its turn.
#[tokio::test]
async fn a_save_is_on_its_way_in_less_than_a_second() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;

    let mut times = Vec::new();
    for number in 2..8 {
        // Not in step with the looks of the app.
        sleep(Duration::from_millis(125 * number)).await;
        let asked = server.requests().len();
        fs::write(&copy, format!("{number} saves")).unwrap();
        let saved = Instant::now();
        until(|| server.requests().len() > asked).await;
        times.push(saved.elapsed());
        until(|| server.read("/srv/config.yml") == format!("{number} saves").as_bytes()).await;
        desk.until_uploaded().await;
    }
    times.sort();
    // The PC can be busy with other tests, but not each time.
    assert!(times[2] < Duration::from_secs(1), "{times:?}");
}

/// A build on the server goes by its clock, whatever this PC has for a time.
#[tokio::test]
async fn an_uploaded_file_keeps_its_permissions_and_gets_the_time_of_the_server() {
    let server = server(Login::Open);
    write(&server, "/srv/run.sh", "old");
    server.change("/srv/run.sh", |file| file.mode = 0o100_750);
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/run.sh").await;
    let before = server.inode("/srv/run.sh").unwrap().time;

    fs::write(&copy, "new").unwrap();
    set_time(&copy, 1_500_000_000);
    until(|| server.read("/srv/run.sh") == b"new").await;
    desk.until_uploaded().await;

    let file = server.inode("/srv/run.sh").unwrap();
    assert_eq!(file.mode, 0o100_750);
    assert!(file.time > before, "{} after {before}", file.time);
}

#[tokio::test]
async fn saving_the_same_content_uploads_nothing() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let asked = until_quiet(&server).await;

    fs::write(&copy, "old").unwrap();
    sleep(A_WHILE).await;

    // The server is not even asked anything.
    assert_eq!(server.requests().len(), asked);
    assert_eq!(desk.until_uploaded().await.uploaded_at_ms, None);
}

#[tokio::test]
async fn five_quick_saves_upload_the_last_content() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;

    for number in 1..=5 {
        fs::write(&copy, format!("save {number}")).unwrap();
        sleep(Duration::from_millis(100)).await;
    }
    until(|| server.read("/srv/config.yml") == b"save 5").await;
    sleep(A_WHILE).await;

    assert_eq!(uploads(&server), 1, "{:?}", server.requests());
}

#[tokio::test]
async fn a_half_written_save_is_not_uploaded() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;

    let mut file = File::create(&copy).unwrap();
    for part in ["one ", "two ", "three"] {
        sleep(Duration::from_millis(500)).await;
        file.write_all(part.as_bytes()).unwrap();
    }
    drop(file);
    until(|| server.read("/srv/config.yml") == b"one two three").await;

    assert_eq!(uploads(&server), 1, "{:?}", server.requests());
}

/// Some programs keep a document for themselves as long as it is open.
#[tokio::test]
async fn a_save_that_nobody_can_read_is_told() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let mut alone = OpenOptions::new();
    let mut program = alone.write(true).share_mode(0).open(&copy).unwrap();
    program.write_all(b"new").unwrap();

    let edit = desk.until(|edit| edit.held).await;
    assert!(edit.unsent, "{edit:?}");
    assert_eq!(edit.state, EditState::Watching);
    assert_eq!(desk.edits.obstacle().await, Some(EditsUnsent));
    assert_eq!(server.read("/srv/config.yml"), b"old");

    drop(program);
    until(|| server.read("/srv/config.yml") == b"new").await;
    assert!(!desk.until_uploaded().await.held);
}

/// Some editors empty a file and only work out then what comes into it.
#[tokio::test]
async fn a_file_that_is_emptied_before_it_is_written_is_not_uploaded_empty() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;

    fs::write(&copy, "").unwrap();
    sleep(Duration::from_millis(2_500)).await;
    fs::write(&copy, "new").unwrap();
    until(|| server.read("/srv/config.yml") == b"new").await;
    assert_eq!(uploads(&server), 1, "{:?}", server.requests());

    // Somebody can want it empty all the same.
    fs::write(&copy, "").unwrap();
    until(|| server.read("/srv/config.yml").is_empty()).await;
}

#[tokio::test]
async fn an_editor_that_deletes_and_recreates_the_file_is_followed() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let asked = until_quiet(&server).await;

    fs::remove_file(&copy).unwrap();
    sleep(Duration::from_millis(2_500)).await;
    assert_eq!(server.requests().len(), asked);
    fs::write(&copy, "new").unwrap();
    until(|| server.read("/srv/config.yml") == b"new").await;

    // Others write beside it and swap.
    let beside = copy.with_file_name("config.yml~1");
    fs::write(&beside, "newer").unwrap();
    fs::rename(&beside, &copy).unwrap();
    until(|| server.read("/srv/config.yml") == b"newer").await;
}

/// The editor has it open alone for a while, as Word does.
#[tokio::test]
async fn a_copy_that_nobody_else_may_read_is_waited_for() {
    use std::os::windows::fs::OpenOptionsExt;
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let asked = until_quiet(&server).await;

    let mut alone = OpenOptions::new();
    let mut file = alone.write(true).share_mode(0).open(&copy).unwrap();
    file.write_all(b"new").unwrap();
    sleep(A_WHILE).await;
    assert_eq!(server.requests().len(), asked);
    drop(file);

    until(|| server.read("/srv/config.yml") == b"new").await;
}

#[tokio::test]
async fn a_save_during_an_upload_is_uploaded_after_it() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let again = copy.clone();
    let save = move |server: &ssh_server::Shared| {
        assert_eq!(server.read("/srv/config.yml"), b"old");
        fs::write(&again, "second").unwrap();
    };
    server.when("posix-rename ", 1, save);

    fs::write(&copy, "first").unwrap();
    until(|| server.read("/srv/config.yml") == b"first").await;
    until(|| server.read("/srv/config.yml") == b"second").await;
    desk.until_uploaded().await;
}

/// An editor empties a file, and takes a while until it writes into it. Nobody
/// wants to have an empty one on the server, whatever they click meanwhile.
#[tokio::test]
async fn a_copy_that_was_just_emptied_is_never_sent() {
    for click in ["upload", "finish", "upload all", "overwrite", "new name"] {
        let server = server(Login::Open);
        write(&server, "/srv/config.yml", "old");
        let desk = Desk::at(&server);
        let copy = desk.open("web/srv/config.yml").await;
        let (mut edit, mut path) = (desk.until_uploaded().await, "/srv/config.yml");
        if ["overwrite", "new name"].contains(&click) {
            write(&server, path, "theirs");
            fs::write(&copy, "mine").unwrap();
            edit = desk.until_conflict().await.0;
        }

        let mut editor = File::create(&copy).unwrap();
        let writes = async {
            sleep(Duration::from_millis(1_500)).await;
            editor.write_all(b"new").unwrap();
            drop(editor);
        };
        let clicks = async {
            match click {
                "upload" => desk.edits.upload_now(&edit.id).await.unwrap(),
                "finish" => desk.edits.finish(&edit.id).await.unwrap(),
                "overwrite" => desk
                    .resolve(&edit, ConflictAnswer::Overwrite)
                    .await
                    .unwrap(),
                "new name" => {
                    path = "/srv/config (내 수정본).yml";
                    desk.resolve(&edit, ConflictAnswer::NewName).await.unwrap();
                }
                _ => desk.edits.upload_all(),
            }
        };
        tokio::join!(writes, clicks);

        let arrives = until(|| server.names("/srv").contains(&path[5..].to_owned()));
        arrives.await;
        until(|| server.read(path) == b"new").await;
        assert_eq!(uploads(&server), 1, "{click}");
    }
}

// --------------------------------------------------- what others have changed

/// Nothing but what is in it tells that.
#[tokio::test]
async fn a_change_of_the_same_size_in_the_same_second_is_a_conflict() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "port=1");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;

    write(&server, "/srv/config.yml", "port=2");
    fs::write(&copy, "port=3").unwrap();
    let (edit, _) = desk.until_conflict().await;
    assert_eq!(server.read("/srv/config.yml"), b"port=2");

    // It is the same with the one that was shown.
    write(&server, "/srv/config.yml", "port=4");
    let answer = desk.resolve(&edit, ConflictAnswer::Overwrite).await;
    assert_eq!(code(answer), RemoteChanged);
    assert_eq!(server.read("/srv/config.yml"), b"port=4");
    desk.resolve(&edit, ConflictAnswer::Overwrite)
        .await
        .unwrap();
    assert_eq!(server.read("/srv/config.yml"), b"port=3");
}

/// Somebody has decided that the other version should stay.
#[tokio::test]
async fn a_new_name_that_could_not_be_reached_is_tried_again_and_not_the_old_one() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    write(&server, "/srv/config.yml", "theirs");
    fs::write(&copy, "mine").unwrap();
    let (edit, _) = desk.until_conflict().await;

    server.when("write /srv/.projectpane-", 1, cut);
    let answer = desk.resolve(&edit, ConflictAnswer::NewName).await;
    assert_eq!(code(answer), RemoteDisconnected);
    // What was there first is back, and would be known again.
    write(&server, "/srv/config.yml", "old");
    time_goes_by(Duration::from_secs(12)).await;

    let edit = desk.until_uploaded().await;
    assert_eq!(edit.path, on("web/srv/config (내 수정본).yml"));
    assert_eq!(server.read("/srv/config (내 수정본).yml"), b"mine");
    assert_eq!(server.read("/srv/config.yml"), b"old");
}

/// The file is there, and the line broke before the answer.
#[tokio::test]
async fn a_new_name_that_nobody_has_heard_of_is_not_followed_by_another_one() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    write(&server, "/srv/config.yml", "theirs");
    fs::write(&copy, "mine").unwrap();
    let (edit, _) = desk.until_conflict().await;

    server.when("rename /srv/.projectpane-", 1, |server| server.go_away());
    desk.resolve(&edit, ConflictAnswer::NewName)
        .await
        .unwrap_err();
    server.come_back();
    time_goes_on(Duration::from_secs(90)).await;

    let edit = desk.until_uploaded().await;
    assert_eq!(edit.path, on("web/srv/config (내 수정본).yml"));
    let names = ["config (내 수정본).yml", "config.yml"];
    assert_eq!(server.names("/srv"), names);
    assert_eq!(server.read("/srv/config.yml"), b"theirs");
}

/// The new name was free when somebody chose it.
#[tokio::test]
async fn a_new_name_that_somebody_else_takes_meanwhile_is_left_to_them() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    write(&server, "/srv/config.yml", "theirs");
    fs::write(&copy, "mine").unwrap();
    let (edit, _) = desk.until_conflict().await;

    server.when("write /srv/.projectpane-", 1, cut);
    desk.resolve(&edit, ConflictAnswer::NewName)
        .await
        .unwrap_err();
    let taken = "/srv/config (내 수정본).yml";
    write(&server, taken, "of somebody else");
    time_goes_by(Duration::from_secs(12)).await;

    let (edit, _) = desk.until_conflict().await;
    desk.resolve(&edit, ConflictAnswer::NewName).await.unwrap();
    assert_eq!(server.read(taken), b"of somebody else");
    assert_eq!(server.read("/srv/config (내 수정본 2).yml"), b"mine");
    assert_eq!(server.read("/srv/config.yml"), b"theirs");
}

/// The question comes back with the reason. Nothing goes anywhere before that is
/// answered.
#[tokio::test]
async fn a_new_name_that_may_not_be_used_is_asked_about_once_more() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    write(&server, "/srv/config.yml", "theirs");
    fs::write(&copy, "mine").unwrap();
    let (edit, _) = desk.until_conflict().await;

    server.change("/srv", |folder| folder.mode = 0o040_555);
    let answer = desk.resolve(&edit, ConflictAnswer::NewName).await;
    assert_eq!(code(answer), AccessDenied);
    write(&server, "/srv/config.yml", "old");
    sleep(A_WHILE).await;
    let (edit, _) = desk.until_conflict().await;
    assert_eq!(server.read("/srv/config.yml"), b"old");

    server.change("/srv", |folder| folder.mode = 0o040_755);
    desk.resolve(&edit, ConflictAnswer::NewName).await.unwrap();
    assert_eq!(server.read("/srv/config (내 수정본).yml"), b"mine");
}

/// It is opened by the one way after the other, and the first one leads
/// elsewhere by now.
#[tokio::test]
async fn a_file_that_is_opened_by_another_way_is_fetched_and_uploaded_by_that() {
    let server = server(Login::Open);
    for release in ["1", "2"] {
        let path = format!("/srv/releases/{release}/app.conf");
        write(&server, &path, format!("of {release}"));
    }
    server.link("/srv/current", "releases/1");
    let desk = Desk::at(&server);
    desk.open("web/srv/current/app.conf").await;

    server.put_a_link("/srv/current", "releases/2");
    write(&server, "/srv/releases/1/app.conf", "new of 1");
    let copy = desk.open("web/srv/releases/1/app.conf").await;
    assert_eq!(fs::read(&copy).unwrap(), b"new of 1");

    fs::write(&copy, "mine").unwrap();
    until(|| server.read("/srv/releases/1/app.conf") == b"mine").await;
    let edit = desk.until_uploaded().await;
    assert_eq!(edit.path, on("web/srv/releases/1/app.conf"));
    assert_eq!(server.read("/srv/releases/2/app.conf"), b"of 2");
}

/// Some servers never tell how large a file is, or only once it is open.
#[tokio::test]
async fn a_server_that_tells_no_sizes_asks_no_question_for_every_save() {
    for hides in ["size", "size by path"] {
        let server = TestServer::start(TestServerOptions {
            hides: if hides == "size" {
                &["size"]
            } else {
                &["size by path"]
            },
            ..TestServerOptions::default()
        });
        write(&server, "/srv/config.yml", "old");
        let desk = Desk::at(&server);
        let copy = desk.open("web/srv/config.yml").await;

        for content in ["new", "a longer one"] {
            fs::write(&copy, content).unwrap();
            until(|| server.read("/srv/config.yml") == content.as_bytes()).await;
            desk.until_uploaded().await;
        }
        write(&server, "/srv/config.yml", "theirs");
        fs::write(&copy, "mine").unwrap();
        desk.until_conflict().await;
        assert_eq!(server.read("/srv/config.yml"), b"theirs");
    }
}

/// Somebody else could be told that it is gone, and would take its place.
#[tokio::test]
async fn a_folder_in_the_place_of_a_file_is_not_replaced() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let removed = server.disk().remove(b"/srv/config.yml", false);
    removed.unwrap();
    server.make_folder("/srv/config.yml");

    fs::write(&copy, "mine").unwrap();
    let (edit, _) = desk.until_conflict().await;
    let (server_has, blocked) = (None, true);
    let state = EditState::Conflict {
        server: server_has,
        blocked,
    };
    assert_eq!(edit.state, state);
    let answer = desk.resolve(&edit, ConflictAnswer::Overwrite).await;
    assert_eq!(code(answer), RemoteChanged);
    desk.resolve(&edit, ConflictAnswer::NewName).await.unwrap();
    assert_eq!(server.read("/srv/config (내 수정본).yml"), b"mine");
}

#[tokio::test]
async fn a_changed_server_file_stops_the_upload() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;

    server.write("/srv/config.yml", "theirs");
    server.change("/srv/config.yml", |file| file.time = 1_700_000_000);
    fs::write(&copy, "mine!").unwrap();
    let (edit, there) = desk.until_conflict().await;

    let (size, mtime) = (Some(6), Some(1_700_000_000));
    assert_eq!(there, Some(RemoteStamp { size, mtime }));
    let (size, mtime) = (Some(3), Some(1_600_000_000));
    assert_eq!(edit.opened, RemoteStamp { size, mtime });
    assert_eq!(edit.mine.unwrap().size, 5);
    assert!(edit.unsent);
    // Another save changes nothing about that.
    fs::write(&copy, "mine again").unwrap();
    sleep(A_WHILE).await;
    assert_eq!(server.read("/srv/config.yml"), b"theirs");
    assert_eq!(server.names("/srv"), ["config.yml"]);
    assert_eq!(fs::read(&copy).unwrap(), b"mine again");
}

#[tokio::test]
async fn a_deleted_server_file_stops_the_upload() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;

    let removed = server.disk().remove(b"/srv/config.yml", false);
    removed.unwrap();
    fs::write(&copy, "mine").unwrap();
    let (edit, there) = desk.until_conflict().await;
    assert_eq!(there, None);
    assert_eq!(server.names("/srv"), [""; 0]);

    desk.resolve(&edit, ConflictAnswer::Overwrite)
        .await
        .unwrap();
    assert_eq!(server.read("/srv/config.yml"), b"mine");
    desk.until_uploaded().await;
}

#[tokio::test]
async fn new_name_upload_leaves_the_server_version() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    write(&server, "/srv/config (내 수정본).yml", "of somebody else");
    write(&server, "/srv/config.yml", "theirs");

    fs::write(&copy, "mine").unwrap();
    let (edit, _) = desk.until_conflict().await;
    desk.resolve(&edit, ConflictAnswer::NewName).await.unwrap();

    let new = "/srv/config (내 수정본 2).yml";
    assert_eq!(server.read(new), b"mine");
    let edit = desk.until_uploaded().await;
    assert_eq!(edit.path, on(&format!("web{new}")));
    // What comes next goes there as well.
    fs::write(&copy, "mine again").unwrap();
    until(|| server.read(new) == b"mine again").await;
    assert_eq!(server.read("/srv/config.yml"), b"theirs");
    let other = server.read("/srv/config (내 수정본).yml");
    assert_eq!(other, b"of somebody else");
}

/// Also when it is too large to look at what is in it each time.
#[tokio::test]
async fn an_overwrite_only_replaces_the_version_that_was_shown() {
    for size in [6, 1_500_000] {
        let server = server(Login::Open);
        write(&server, "/srv/config.yml", "old");
        let desk = Desk::at(&server);
        let copy = desk.open("web/srv/config.yml").await;
        write(&server, "/srv/config.yml", vec![b't'; size]);
        fs::write(&copy, "mine").unwrap();
        let (edit, _) = desk.until_conflict().await;

        let again = vec![b'T'; size + 1];
        write(&server, "/srv/config.yml", &again);
        let answer = desk.resolve(&edit, ConflictAnswer::Overwrite).await;
        assert_eq!(code(answer), RemoteChanged, "{size}");
        let (edit, there) = desk.until_conflict().await;
        assert_eq!(there.unwrap().size, Some(size as u64 + 1));
        assert!(server.read("/srv/config.yml") == again, "{size}");

        desk.resolve(&edit, ConflictAnswer::Overwrite)
            .await
            .unwrap();
        assert_eq!(server.read("/srv/config.yml"), b"mine");
        fs::write(&copy, "mine again").unwrap();
        until(|| server.read("/srv/config.yml") == b"mine again").await;
    }
}

/// The person looks at both, and then the own one should go there.
#[tokio::test]
async fn an_overwrite_is_about_the_version_that_was_compared() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    write(&server, "/srv/config.yml", "theirs");
    fs::write(&copy, "mine").unwrap();
    let (edit, _) = desk.until_conflict().await;

    write(&server, "/srv/config.yml", "theirs again");
    let compared = Mutex::default();
    let launch = |theirs: PathBuf, mine| {
        let content = fs::read(&theirs).unwrap();
        *compared.lock().unwrap() = Some((content, theirs, mine));
        ready(Ok(()))
    };
    desk.edits.compare(&edit.id, launch).await.unwrap();
    let (content, theirs, mine) = compared.into_inner().unwrap().unwrap();
    assert_eq!((&*content, &mine), (&b"theirs again"[..], &copy));
    assert_eq!(theirs.file_name(), copy.file_name());
    let (edit, there) = desk.until_conflict().await;
    assert_eq!(there.unwrap().size, Some(12));

    desk.resolve(&edit, ConflictAnswer::Overwrite)
        .await
        .unwrap();
    assert_eq!(server.read("/srv/config.yml"), b"mine");
    desk.until_uploaded().await;
    assert!(!theirs.exists());
}

/// Such as by `touch`, or by somebody who has made the same change.
#[tokio::test]
async fn a_file_with_the_same_content_is_no_other_one_for_its_time() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;

    server.change("/srv/config.yml", |file| file.time += 100);
    fs::write(&copy, "mine").unwrap();
    until(|| server.read("/srv/config.yml") == b"mine").await;
    desk.until_uploaded().await;

    server.write("/srv/config.yml", "ours");
    server.change("/srv/config.yml", |file| file.time += 200);
    let before = server.inode("/srv/config.yml");
    fs::write(&copy, "ours").unwrap();
    until(|| count(&server, "read /srv/config.yml") >= 3).await;
    desk.until_uploaded().await;
    assert_eq!(server.inode("/srv/config.yml"), before);
}

/// A new release is there, and both files look the same, or even are.
#[tokio::test]
async fn a_folder_that_leads_elsewhere_by_then_is_a_conflict() {
    for contents in [["of 1", "of 2"], ["the same", "the same"]] {
        let server = server(Login::Open);
        let files = ["/srv/releases/1/app.conf", "/srv/releases/2/app.conf"];
        for (path, content) in files.iter().zip(contents) {
            write(&server, path, content);
        }
        server.link("/srv/current", "releases/1");
        let desk = Desk::at(&server);
        let copy = desk.open("web/srv/current/app.conf").await;

        server.put_a_link("/srv/current", "releases/2");
        fs::write(&copy, "mine").unwrap();
        let (edit, _) = desk.until_conflict().await;
        for (path, content) in files.iter().zip(contents) {
            assert_eq!(server.read(path), content.as_bytes());
        }

        desk.resolve(&edit, ConflictAnswer::Overwrite)
            .await
            .unwrap();
        assert_eq!(server.read(files[1]), b"mine");
        assert_eq!(server.read(files[0]), contents[0].as_bytes());
    }
}

#[tokio::test]
async fn a_link_stays_one_and_the_file_behind_it_is_written() {
    let server = server(Login::Open);
    write(&server, "/etc/available/site", "old");
    server.link("/etc/enabled/site", "../available/site");
    let desk = Desk::at(&server);
    let copy = desk.open("web/etc/enabled/site").await;

    fs::write(&copy, "new").unwrap();
    until(|| server.read("/etc/available/site") == b"new").await;
    desk.until_uploaded().await;

    let link = server.inode("/etc/enabled/site").unwrap();
    assert_eq!(link.target().unwrap(), b"../available/site");
}

/// The entry in the list stands for another server by then.
#[tokio::test]
async fn another_server_that_has_got_the_name_gets_nothing() {
    let (old, new) = (server(Login::Open), server(Login::Open));
    for server in [&old, &new] {
        write(server, "/srv/config.yml", "old");
    }
    let app = App::new([]);
    let save = app.hub.save_server(saved("web", &old), false);
    save.await.unwrap();
    let desk = Desk::with(app);
    let copy = desk.open("web/srv/config.yml").await;

    let save = desk.app.hub.save_server(saved("web", &new), true);
    save.await.unwrap();
    fs::write(&copy, "mine").unwrap();
    let failed = EditState::Failed {
        code: ServerChanged,
    };
    let edit = desk.until(|edit| edit.state == failed).await;

    assert!(edit.unsent);
    for server in [&old, &new] {
        assert_eq!(server.read("/srv/config.yml"), b"old");
    }
}

// --------------------------------------------------------- broken connections

#[tokio::test]
async fn a_failed_upload_retries_after_reconnect_and_keeps_the_copy() {
    let server = server(Login::Password("right"));
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    desk.app.log_in("right").await;
    let copy = desk.open("web/srv/config.yml").await;

    server.drop_connections();
    fs::write(&copy, "new").unwrap();
    let edit = desk.until_failed().await;
    assert!(edit.unsent);
    let visits = server.visits();
    time_goes_by(Duration::from_secs(60)).await;
    // Nobody is asked for a password because of a save, and the server hears of
    // no login that cannot work.
    assert!(desk.app.hub.prompts().is_empty());
    assert_eq!(server.visits(), visits);
    assert_eq!(fs::read(&copy).unwrap(), b"new");
    assert_eq!(server.read("/srv/config.yml"), b"old");

    desk.app.log_in("right").await;
    until(|| server.read("/srv/config.yml") == b"new").await;
    desk.until_uploaded().await;
}

/// One that the server opens without the person is made again at once.
#[tokio::test]
async fn a_save_after_a_broken_line_connects_again_when_that_needs_nobody() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;

    server.drop_connections();
    fs::write(&copy, "new").unwrap();
    until(|| server.read("/srv/config.yml") == b"new").await;
    desk.until_uploaded().await;
}

/// Nobody has to look at the app or to save it once more.
#[tokio::test]
async fn an_upload_that_has_broken_is_tried_again_by_itself() {
    let server = server(Login::Open);
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    // A pane shows the folder, and its connection stays.
    desk.app.hub.browse(&name("web")).await.unwrap();
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write /srv/.projectpane-", 2, cut);

    fs::write(&copy, large()).unwrap();
    let edit = desk.until_failed().await;
    assert!(edit.unsent && !edit.broken);
    assert_eq!(server.read("/srv/data.bin"), b"old");

    time_goes_by(Duration::from_secs(12)).await;
    until(|| server.read("/srv/data.bin") == large()).await;
    desk.until_uploaded().await;
}

/// The time goes by for the app, and so slowly that a login needs only a few
/// seconds of it.
async fn time_goes_on(time: Duration) {
    for _ in 0..time.as_secs() / 5 {
        time_goes_by(Duration::from_secs(5)).await;
        sleep(Duration::from_millis(200)).await;
    }
}

/// This PC has no network for a while.
#[tokio::test]
async fn a_server_that_is_not_there_is_tried_less_and_less_until_it_is() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;

    server.go_away();
    fs::write(&copy, "new").unwrap();
    desk.until_failed().await;
    let visits = server.visits();
    for _ in 0..24 {
        time_goes_on(Duration::from_secs(5)).await;
        // Nobody sees that it was not there once more.
        let edit = desk.list().await.remove(0);
        assert!(matches!(edit.state, EditState::Failed { .. }), "{edit:?}");
    }
    let tries = server.visits() - visits;
    assert!((3..=5).contains(&tries), "{tries} tries in two minutes");

    server.come_back();
    time_goes_on(Duration::from_secs(90)).await;
    until(|| server.read("/srv/config.yml") == b"new").await;
    desk.until_uploaded().await;
}

/// That is not put off because it has not worked before.
#[tokio::test]
async fn a_save_connects_again_also_when_that_has_not_worked_for_the_one_before() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    server.go_away();
    fs::write(&copy, "new").unwrap();
    desk.until_failed().await;
    // It is not tried by itself soon.
    time_goes_on(Duration::from_secs(90)).await;

    server.come_back();
    fs::write(&copy, "newer").unwrap();

    until(|| server.read("/srv/config.yml") == b"newer").await;
    desk.until_uploaded().await;
}

#[tokio::test]
async fn a_save_does_not_connect_a_server_that_somebody_has_disconnected() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let web = name("web");
    desk.app.hub.disconnect(&web);
    let visits = server.visits();

    fs::write(&copy, "new").unwrap();
    desk.until_failed().await;
    time_goes_by(Duration::from_secs(60)).await;
    assert_eq!(server.visits(), visits);

    // They want it again.
    let hub = &desk.app.hub;
    hub.connect(&web, ConnectHow::Ask).await.unwrap();
    until(|| server.read("/srv/config.yml") == b"new").await;
    desk.until_uploaded().await;
}

/// Writes into the files that are there.
fn that_writes_in_place() -> TestServer {
    TestServer::start(TestServerOptions {
        no_posix_rename: true,
        ..TestServerOptions::default()
    })
}

#[tokio::test]
async fn a_partial_write_is_finished_without_a_conflict() {
    // Nothing is in it yet, and some of it. Before that it was as long as the new
    // one, or not.
    let as_long: Vec<u8> = large().iter().map(|byte| !byte).collect();
    for (before, number) in [(&b"old"[..], 1), (b"old", 3), (&as_long, 3)] {
        let server = that_writes_in_place();
        write(&server, "/srv/data.bin", before);
        let desk = Desk::at(&server);
        let copy = desk.open("web/srv/data.bin").await;
        server.when("write /srv/data.bin", number, cut);

        fs::write(&copy, large()).unwrap();
        let edit = desk.until_failed().await;
        let code = PartlyWritten;
        assert_eq!(edit.state, EditState::Failed { code });
        assert_ne!(server.read("/srv/data.bin"), large());
        // A folder of it is shown again.
        desk.app.hub.browse(&name("web")).await.unwrap();
        until(|| server.read("/srv/data.bin") == large()).await;
        desk.until_uploaded().await;
    }
}

/// Something can be reading it, and nobody is looking at the app.
#[tokio::test]
async fn a_partial_write_is_finished_by_itself_when_that_needs_nobody() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write /srv/data.bin", 2, cut);

    fs::write(&copy, large()).unwrap();
    let edit = desk.until_failed().await;
    assert!(edit.broken);

    until(|| server.read("/srv/data.bin") == large()).await;
    assert!(!desk.until_uploaded().await.broken);
}

/// On some servers nobody can write into a file while something reads it.
#[tokio::test]
async fn a_partial_write_is_finished_by_itself_also_after_a_refusal() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write /srv/data.bin", 2, cut);
    fs::write(&copy, large()).unwrap();
    let edit = desk.until_failed().await;

    server.change("/srv/data.bin", |file| file.mode = 0o100_444);
    let refused = desk.edits.upload_now(&edit.id).await;
    assert_eq!(code(refused), AccessDenied);
    assert!(desk.until_failed().await.broken);
    server.change("/srv/data.bin", |file| file.mode = 0o100_644);

    time_goes_by(Duration::from_secs(12)).await;
    until(|| server.read("/srv/data.bin") == large()).await;
    assert!(!desk.until_uploaded().await.broken);
}

/// Whatever goes wrong after that is less important.
#[tokio::test]
async fn a_partial_write_is_told_until_it_is_finished() {
    let server = TestServer::start(TestServerOptions {
        login: Login::Password("right"),
        no_posix_rename: true,
        ..TestServerOptions::default()
    });
    write(&server, "/srv/data.bin", "old");
    let mut desk = Desk::at(&server);
    desk.app.log_in("right").await;
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write /srv/data.bin", 2, cut);
    fs::write(&copy, large()).unwrap();
    let edit = desk.until_failed().await;

    assert_ne!(code(desk.edits.upload_now(&edit.id).await), PartlyWritten);
    let edit = desk.until_failed().await;
    assert_ne!(
        edit.state,
        EditState::Failed {
            code: PartlyWritten
        }
    );
    assert!(edit.broken);

    desk.start_again();
    let edit = desk.until(|edit| edit.state == EditState::Leftover).await;
    assert!(edit.broken);
    desk.app.log_in("right").await;
    desk.edits.upload_now(&edit.id).await.unwrap();
    assert_eq!(server.read("/srv/data.bin"), large());
}

/// Somebody else has found the half of it and has written their own.
#[tokio::test]
async fn a_partial_write_that_somebody_has_changed_is_a_conflict() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write /srv/data.bin", 1, cut);
    fs::write(&copy, large()).unwrap();
    desk.until_failed().await;

    write(&server, "/srv/data.bin", "theirs");
    desk.app.hub.browse(&name("web")).await.unwrap();
    desk.until_conflict().await;
    assert_eq!(server.read("/srv/data.bin"), b"theirs");
}

/// It looks a little like one that has not arrived yet.
#[tokio::test]
async fn a_file_of_zeros_that_somebody_has_put_there_is_a_conflict() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write /srv/data.bin", 1, cut);
    fs::write(&copy, large()).unwrap();
    desk.until_failed().await;

    write(&server, "/srv/data.bin", [0; 1_000]);
    desk.app.hub.browse(&name("web")).await.unwrap();
    desk.until_conflict().await;
    assert_eq!(server.read("/srv/data.bin"), [0; 1_000]);
}

/// The person takes the change back then. What is in the copy has been on the
/// server before, but is not any more.
#[tokio::test]
async fn a_partial_write_is_mended_with_the_old_content_as_well() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write /srv/data.bin", 1, cut);
    fs::write(&copy, large()).unwrap();
    desk.until_failed().await;

    fs::write(&copy, "old").unwrap();
    assert_eq!(desk.edits.unsent().await, 1);
    desk.app.hub.browse(&name("web")).await.unwrap();
    until(|| server.read("/srv/data.bin") == b"old").await;
    desk.until_uploaded().await;
}

/// The new file is there, and the line broke before the answer. By then there
/// is another save.
#[tokio::test]
async fn an_upload_that_nobody_has_heard_of_is_no_change_of_somebody_else() {
    let server = server(Login::Password("right"));
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    desk.app.log_in("right").await;
    let copy = desk.open("web/srv/config.yml").await;
    server.when("posix-rename ", 1, cut);

    fs::write(&copy, "first").unwrap();
    until(|| server.read("/srv/config.yml") == b"first").await;
    let code = OutcomeUnknown;
    let edit = desk.until_failed().await;
    assert_eq!(edit.state, EditState::Failed { code });
    fs::write(&copy, "second").unwrap();
    desk.app.log_in("right").await;

    until(|| server.read("/srv/config.yml") == b"second").await;
    desk.until_uploaded().await;
}

/// Nobody has to click for it, or to save once more.
#[tokio::test]
async fn an_upload_that_nobody_has_heard_of_is_looked_at_again_by_itself() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    server.when("posix-rename ", 1, |server| server.go_away());

    fs::write(&copy, "new").unwrap();
    let edit = desk.until_failed().await;
    let code = OutcomeUnknown;
    assert_eq!(edit.state, EditState::Failed { code });
    server.come_back();
    time_goes_on(Duration::from_secs(90)).await;

    desk.until_uploaded().await;
    assert_eq!(server.read("/srv/config.yml"), b"new");
    assert_eq!(uploads(&server), 1);
}

#[tokio::test]
async fn a_file_that_may_not_be_written_says_so() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    server.change("/srv/config.yml", |file| file.uid = OTHER);
    server.change("/srv", |folder| (folder.uid, folder.gid) = (OTHER, OTHER));
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;

    fs::write(&copy, "new").unwrap();
    let failed = EditState::Failed { code: AccessDenied };
    let edit = desk.until(|edit| edit.state == failed).await;
    assert_eq!(server.read("/srv/config.yml"), b"old");

    // Somebody has given the right to it.
    server.change("/srv/config.yml", |file| file.mode = 0o100_666);
    desk.edits.upload_now(&edit.id).await.unwrap();
    assert_eq!(server.read("/srv/config.yml"), b"new");
}

// ------------------------------------------------------------- opening a file

#[tokio::test]
async fn opening_the_same_file_twice_reuses_the_copy() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);

    let first = desk.open("web/srv/config.yml").await;
    let second = desk.open("web/srv/config.yml").await;

    assert_eq!(first, second);
    assert_eq!(desk.opened.lock().unwrap().len(), 2);
    assert_eq!(desk.list().await.len(), 1);
    assert_eq!(count(&server, "open /srv/config.yml"), 1);
}

/// It was opened yesterday, and the editor is closed long since.
#[tokio::test]
async fn a_file_that_has_changed_is_fetched_when_it_is_opened_again() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;

    write(&server, "/srv/config.yml", "theirs");
    assert_eq!(desk.open("web/srv/config.yml").await, copy);
    assert_eq!(fs::read(&copy).unwrap(), b"theirs");

    // That was no save.
    sleep(A_WHILE).await;
    assert_eq!(uploads(&server), 0);
    fs::write(&copy, "mine").unwrap();
    until(|| server.read("/srv/config.yml") == b"mine").await;
}

/// The editor has it open, and somebody saves at this very moment.
#[tokio::test]
async fn a_save_right_after_a_file_was_fetched_again_is_uploaded() {
    let server = server(Login::Open);
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    let theirs = vec![b'x'; 40 << 20];
    write(&server, "/srv/data.bin", &theirs);

    let (size, file) = (theirs.len() as u64, copy.clone());
    let editor = thread::spawn(move || {
        while fs::metadata(&file).map_or(0, |about| about.len()) != size {
            thread::sleep(Duration::from_millis(1));
        }
        while fs::write(&file, "mine").is_err() {
            thread::sleep(Duration::from_millis(1));
        }
    });
    desk.begin("web/srv/data.bin").await.unwrap();
    editor.join().unwrap();

    until(|| server.read("/srv/data.bin") == b"mine").await;
    assert_eq!(fs::read(&copy).unwrap(), b"mine");
}

/// One way is a link.
#[tokio::test]
async fn a_file_that_is_opened_by_two_ways_at_once_is_edited_once() {
    let server = slow();
    write(&server, "/etc/available/site", "old");
    server.link("/etc/enabled/site", "../available/site");
    let desk = Desk::at(&server);
    desk.app.hub.browse(&name("web")).await.unwrap();

    let (first, second) = tokio::join!(
        desk.begin("web/etc/enabled/site"),
        desk.begin("web/etc/available/site")
    );

    assert_eq!(first.unwrap().id, second.unwrap().id);
    assert_eq!(desk.list().await.len(), 1);
}

/// The person has to say first which one should stay.
#[tokio::test]
async fn a_file_with_a_question_is_not_opened_over_that() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    write(&server, "/srv/config.yml", "theirs");
    fs::write(&copy, "mine").unwrap();
    desk.until_conflict().await;
    desk.opened.lock().unwrap().clear();

    let edit = desk.begin("web/srv/config.yml").await.unwrap();

    assert!(matches!(edit.state, EditState::Conflict { .. }));
    assert!(desk.opened.lock().unwrap().is_empty());
}

/// The list of the folder has not told how large it is.
#[tokio::test]
async fn a_file_over_100_mb_is_refused_as_soon_as_somebody_knows_it() {
    let server = TestServer::start(TestServerOptions {
        hides: &["size by path"],
        ..TestServerOptions::default()
    });
    write(&server, "/srv/large.iso", vec![b'x'; 100 * 1024 * 1024 + 1]);
    let desk = Desk::at(&server);

    assert_eq!(code(desk.begin("web/srv/large.iso").await), TooLargeToEdit);

    assert!(count(&server, "read /srv/large.iso") <= 1);
    assert!(desk.list().await.is_empty());
    assert_eq!(desk.all_files(), Vec::<PathBuf>::new());
}

/// The person has clicked on a file of the first one.
#[tokio::test]
async fn no_file_is_opened_from_another_server_that_has_just_got_the_name() {
    let (first, second) = (server(Login::Open), server(Login::Open));
    write(&first, "/srv/a.txt", "of the first");
    write(&second, "/srv/a.txt", "of the second");
    let app = App::new([]);
    let save = app.hub.save_server(saved("web", &first), false);
    save.await.unwrap();
    let desk = Desk::with(app);
    first.stall();

    let change = async {
        until(|| first.connections() > 0).await;
        let save = desk.app.hub.save_server(saved("web", &second), true);
        save.await.unwrap();
        first.go_on();
    };
    let (opened, ()) = tokio::join!(desk.begin("web/srv/a.txt"), change);

    for edit in desk.list().await {
        let copy = desk.opened.lock().unwrap().last().unwrap().0.clone();
        assert_eq!(fs::read(copy).unwrap(), b"of the first", "{edit:?}");
    }
    assert_eq!(count(&second, "open /srv/a.txt"), 0, "{opened:?}");
}

/// Somebody has cleaned up, and wants to edit it all the same.
#[tokio::test]
async fn a_copy_that_is_gone_is_fetched_when_the_file_is_opened_again() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;

    fs::remove_dir_all(copy.parent().unwrap()).unwrap();
    assert_eq!(desk.open("web/srv/config.yml").await, copy);
    assert_eq!(fs::read(&copy).unwrap(), b"old");
    fs::write(&copy, "new").unwrap();
    until(|| server.read("/srv/config.yml") == b"new").await;
}

#[tokio::test]
async fn a_file_that_is_opened_while_its_edit_ends_has_a_copy_that_stays() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let id = desk.list().await.remove(0).id;
    fs::write(&copy, "new").unwrap();
    server.when("posix-rename ", 1, hold);

    let again = async {
        until(|| count(&server, "posix-rename ") > 0).await;
        desk.open("web/srv/config.yml").await
    };
    let (ended, again) = tokio::join!(desk.edits.finish(&id), again);

    ended.unwrap();
    assert_eq!(fs::read(&again).unwrap(), b"new");
    assert!(!copy.exists());
    let edits = desk.list().await;
    assert_eq!(edits.len(), 1);
    assert_ne!(edits[0].id, id);
}

/// Somebody wants to read a log.
#[tokio::test]
async fn a_file_that_grows_all_the_time_is_opened_as_it_began() {
    fn keep_growing(server: &ssh_server::Shared) {
        server.when("read /srv/app.log", 1, |server| {
            server.change("/srv/app.log", |file| {
                file.data.extend_from_slice(b"more\n");
                file.time += 1;
            });
            keep_growing(server);
        });
    }
    let server = server(Login::Open);
    write(&server, "/srv/app.log", "first\n");
    let desk = Desk::at(&server);
    keep_growing(&server);

    let copy = desk.open("web/srv/app.log").await;
    let text = fs::read_to_string(&copy).unwrap();
    assert!(
        text.starts_with("first\n") && text.ends_with('\n'),
        "{text}"
    );
    assert!(server.read("/srv/app.log").starts_with(text.as_bytes()));

    // What has come since then does not go away for a save.
    fs::write(&copy, "mine").unwrap();
    desk.until_conflict().await;
    assert!(server.read("/srv/app.log").starts_with(text.as_bytes()));
}

#[tokio::test]
async fn a_save_that_is_not_uploaded_stays_when_the_file_is_opened_again() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;

    // Both in the same second.
    write(&server, "/srv/config.yml", "theirs");
    fs::write(&copy, "mine").unwrap();
    assert_eq!(desk.open("web/srv/config.yml").await, copy);

    desk.until_conflict().await;
    assert_eq!(fs::read(&copy).unwrap(), b"mine");
    assert_eq!(server.read("/srv/config.yml"), b"theirs");
}

#[tokio::test]
async fn files_over_100_mb_and_programs_are_refused() {
    let server = server(Login::Open);
    write(&server, "/srv/large.iso", vec![b'x'; 100 * 1024 * 1024 + 1]);
    for name in ["a.exe", "b.BAT", "c.ps1", "d.lnk"] {
        write(&server, &format!("/srv/{name}"), "x");
    }
    write(&server, "/srv/photo.jpg", b"MZ\x90\0 something");
    let desk = Desk::at(&server);

    let refused = desk.begin("web/srv/large.iso").await;
    assert_eq!(code(refused), TooLargeToEdit);
    for name in ["a.exe", "b.BAT", "c.ps1", "d.lnk", "photo.jpg"] {
        let refused = desk.begin(&format!("web/srv/{name}")).await;
        assert_eq!(code(refused), ProgramNotOpened, "{name}");
    }

    assert!(desk.list().await.is_empty());
    assert!(desk.opened.lock().unwrap().is_empty());
    // Nothing of them is on this PC.
    assert_eq!(count(&server, "read /srv/large.iso"), 0);
    assert_eq!(desk.all_files(), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn more_than_100_files_are_not_edited_at_once() {
    let server = server(Login::Open);
    for number in 0..=100 {
        write(&server, &format!("/srv/{number}.txt"), "x");
    }
    let desk = Desk::at(&server);
    for number in 0..100 {
        desk.open(&format!("web/srv/{number}.txt")).await;
    }

    assert_eq!(code(desk.begin("web/srv/100.txt").await), ResourceLimit);
    let id = desk.list().await.remove(0).id;
    desk.edits.finish(&id).await.unwrap();
    desk.open("web/srv/100.txt").await;
}

#[tokio::test]
async fn what_is_no_file_on_this_pc_is_not_opened() {
    let server = server(Login::Open);
    for name in ["a:b", "con", "end."] {
        write(&server, &format!("/srv/{name}"), "x");
    }
    server.make_folder("/srv/folder");
    server.link("/srv/nowhere", "gone");
    let desk = Desk::at(&server);

    for (name, why) in [
        ("a:b", NameNotAllowed),
        ("con", NameNotAllowed),
        ("end.", NameNotAllowed),
        ("folder", InvalidRequest),
        ("nowhere", NotFound),
        ("gone", NotFound),
    ] {
        let refused = desk.begin(&format!("web/srv/{name}")).await;
        assert_eq!(code(refused), why, "{name}");
    }
    assert!(desk.list().await.is_empty());
}

/// The editor has it by then, and somebody can have saved it.
#[tokio::test]
async fn an_open_file_is_not_ended_by_somebody_who_gives_up_to_open_it() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let edit = desk.list().await.remove(0);
    fs::write(&copy, "new").unwrap();

    assert_eq!(code(desk.edits.cancel_opening(&edit.id)), StaleRequest);

    until(|| server.read("/srv/config.yml") == b"new").await;
    desk.until_uploaded().await;
}

/// It is large, or the line is slow.
#[tokio::test]
async fn a_file_that_is_being_opened_can_be_given_up() {
    let server = server(Login::Open);
    write(&server, "/srv/data.bin", large());
    let desk = Desk::at(&server);
    desk.app.hub.browse(&name("web")).await.unwrap();
    server.when("read /srv/data.bin", 2, |server| server.stall());

    let give_up = async {
        let edit = desk.until(|edit| edit.state == EditState::Opening).await;
        until(|| count(&server, "read /srv/data.bin") > 1).await;
        // There is nothing yet that somebody could throw away.
        assert_eq!(code(desk.discard(&edit).await), StaleRequest);
        desk.edits.cancel_opening(&edit.id).unwrap();
    };
    let (opened, ()) = tokio::join!(desk.begin("web/srv/data.bin"), give_up);

    assert_eq!(code(opened), Cancelled);
    server.go_on();
    assert!(desk.list().await.is_empty());
    assert_eq!(desk.all_files(), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn nothing_stays_of_a_file_that_could_not_be_opened() {
    let server = server(Login::Open);
    write(&server, "/srv/data.bin", large());
    let desk = Desk::at(&server);
    server.when("read /srv/data.bin", 2, cut);

    let broken = desk.begin("web/srv/data.bin").await;
    assert_eq!(code(broken), RemoteDisconnected);
    assert!(desk.list().await.is_empty());

    write(&server, "/srv/config.yml", "old");
    let launch = |_, _| ready(Err(Fault::new(LaunchFailed)));
    let path = on("web/srv/config.yml");
    let begin = desk.edits.begin(path, EditorChoice::Notepad, launch);
    assert_eq!(code(begin.await), LaunchFailed);
    assert!(desk.list().await.is_empty());
    assert_eq!(desk.all_files(), Vec::<PathBuf>::new());
}

/// Its server is gone for good, and somebody wants to keep the text.
#[tokio::test]
async fn a_copy_can_be_opened_once_more_without_its_server() {
    let server = server(Login::Password("right"));
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    desk.app.log_in("right").await;
    let copy = desk.open("web/srv/config.yml").await;
    server.drop_connections();
    fs::write(&copy, "mine").unwrap();
    let edit = desk.until_failed().await;
    desk.opened.lock().unwrap().clear();

    desk.reopen(&edit.id).await.unwrap();

    let opened = desk.opened.lock().unwrap().clone();
    assert_eq!(opened, [(copy.clone(), Editor::Notepad)]);
    assert_eq!(fs::read(&copy).unwrap(), b"mine");
}

#[tokio::test]
async fn a_copy_of_the_last_run_that_is_opened_again_is_edited_on() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let mut desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    desk.start_again();
    fs::write(&copy, "mine").unwrap();
    let edit = desk.until(|edit| edit.state == EditState::Leftover).await;

    desk.reopen(&edit.id).await.unwrap();
    // It still waits for the person.
    sleep(A_WHILE).await;
    assert_eq!(server.read("/srv/config.yml"), b"old");
    // The app asks about it when it closes.
    assert_eq!(desk.edits.unsent().await, 1);
    desk.edits.upload_now(&edit.id).await.unwrap();
    assert_eq!(server.read("/srv/config.yml"), b"mine");
    fs::write(&copy, "more").unwrap();
    until(|| server.read("/srv/config.yml") == b"more").await;
    desk.until_uploaded().await;
}

/// All of its tabs are closed, and the editor is still there.
#[tokio::test]
async fn a_server_stays_connected_as_long_as_a_file_of_it_is_edited() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    desk.app.hub.set_tabs(vec![], vec![]);

    time_goes_by(Duration::from_secs(31 * 60)).await;

    assert!(server.connections() > 0);
    let visits = server.visits();
    fs::write(&copy, "new").unwrap();
    until(|| server.read("/srv/config.yml") == b"new").await;
    // The one for transfers can have been closed.
    assert!(server.visits() <= visits + 1);
}

// ---------------------------------------------------------------- the end

#[tokio::test]
async fn an_end_uploads_what_is_not_there_yet_and_removes_the_copy() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let id = desk.list().await.remove(0).id;

    // Nobody has had the time to look at it.
    fs::write(&copy, "new").unwrap();
    desk.edits.finish(&id).await.unwrap();

    assert_eq!(server.read("/srv/config.yml"), b"new");
    assert!(desk.list().await.is_empty());
    assert!(!copy.parent().unwrap().exists());
}

#[tokio::test]
async fn an_end_that_cannot_upload_keeps_the_copy() {
    let server = server(Login::Password("right"));
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    desk.app.log_in("right").await;
    let copy = desk.open("web/srv/config.yml").await;
    let id = desk.list().await.remove(0).id;
    server.drop_connections();
    fs::write(&copy, "new").unwrap();

    desk.edits.finish(&id).await.unwrap_err();
    assert_eq!(desk.list().await.len(), 1);
    assert_eq!(fs::read(&copy).unwrap(), b"new");
    assert_eq!(desk.edits.unsent().await, 1);

    let edit = desk.list().await.remove(0);
    desk.discard(&edit).await.unwrap();
    assert!(desk.list().await.is_empty());
    assert!(!copy.parent().unwrap().exists());
    assert_eq!(server.read("/srv/config.yml"), b"old");
}

/// Somebody was asked whether they want to lose what they saw there.
#[tokio::test]
async fn a_save_after_the_question_is_uploaded_and_not_thrown_away() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let edit = desk.list().await.remove(0);
    fs::write(&copy, "new").unwrap();

    assert_eq!(code(desk.discard(&edit).await), StaleRequest);

    until(|| server.read("/srv/config.yml") == b"new").await;
    desk.until_uploaded().await;
}

/// What was there before is gone by then. Without its end nobody would have any
/// of both.
#[tokio::test]
async fn what_goes_into_a_file_that_is_there_is_ended_before_its_copy_goes() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write /srv/data.bin", 1, hold);
    fs::write(&copy, large()).unwrap();
    until(|| count(&server, "write /srv/data.bin") > 0).await;

    let edit = desk.list().await.remove(0);
    desk.discard(&edit).await.unwrap();

    assert_eq!(server.read("/srv/data.bin"), large());
    assert!(!copy.exists());
}

#[tokio::test]
async fn a_copy_that_can_mend_the_file_on_the_server_does_not_go_unasked() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    let hold_and_cut = |server: &ssh_server::Shared| {
        hold(server);
        cut(server);
    };
    server.when("write /srv/data.bin", 1, hold_and_cut);
    fs::write(&copy, large()).unwrap();
    until(|| count(&server, "write /srv/data.bin") > 0).await;

    let edit = desk.list().await.remove(0);
    assert_eq!(code(desk.discard(&edit).await), PartlyWritten);
    assert_eq!(fs::read(&copy).unwrap(), large());
    // By now the person has seen it.
    let edit = desk.list().await.remove(0);
    assert!(edit.broken);
    desk.discard(&edit).await.unwrap();
    assert!(!copy.exists());
}

/// That can take a minute, and there is nothing that the person would wait for.
#[tokio::test]
async fn an_edit_can_be_discarded_while_its_server_gives_no_answer() {
    // It says nothing from the beginning, and when it is asked about the file.
    for is_late in [false, true] {
        let server = server(Login::Open);
        write(&server, "/srv/config.yml", "old");
        let desk = Desk::at(&server);
        let copy = desk.open("web/srv/config.yml").await;
        match is_late {
            true => server.when("realpath /srv", 1, |server| server.stall()),
            false => server.stall(),
        }
        fs::write(&copy, "new").unwrap();
        let edit = desk.until(|edit| edit.state == EditState::Uploading).await;
        sleep(Duration::from_millis(500)).await;

        let discard = timeout(SOON / 3, desk.discard(&edit));
        discard.await.expect("it waits for nobody").unwrap();

        assert!(!copy.exists());
        server.go_on();
        until_quiet(&server).await;
        assert_eq!(server.read("/srv/config.yml"), b"old");
    }
}

/// A desk beside which a job can write into files of the same server. It has a
/// connection of its own.
fn beside_a_job(server: &TestServer) -> Desk {
    write(server, "/srv/large.bin", "old");
    Desk::with(App::new([("web", server), ("jobs", server)]))
}

/// Writes into a file that is there until somebody uses what this tells or drops
/// it.
fn held_job(server: &TestServer, app: &App) -> (mpsc::Sender<()>, impl Future<Output = Done>) {
    let (go_on, wait) = mpsc::channel();
    let hold = move |_: &ssh_server::Shared| {
        let _ = wait.recv_timeout(SOON);
    };
    server.when("write /srv/large.bin", 1, hold);
    let source = app.file("large.bin", large());
    (go_on, app.run(up_to("jobs/srv", [source]), Overwrite))
}

/// Only one at a time writes into the files that are there, and another one can
/// take long.
#[tokio::test]
async fn an_upload_that_waits_for_a_job_can_be_given_up() {
    let server = that_writes_in_place();
    write(&server, "/srv/config.yml", "old");
    let desk = beside_a_job(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let (go_on, job) = held_job(&server, &desk.app);

    let give_up = async {
        until(|| count(&server, "write /srv/large.bin") > 0).await;
        fs::write(&copy, "mine").unwrap();
        let edit = desk.until(|edit| edit.state == EditState::Uploading).await;
        until_quiet(&server).await;
        assert!(!desk.edits.is_writing());
        let discard = timeout(SOON / 3, desk.discard(&edit));
        discard.await.expect("it waits for nobody").unwrap();
        go_on.send(()).unwrap();
    };
    let (job, ()) = tokio::join!(job, give_up);

    assert_eq!(job.problems(), []);
    assert_eq!(server.read("/srv/large.bin"), large());
    assert_eq!(server.read("/srv/config.yml"), b"old");
}

/// The list only says that it is uploaded, and not what it is for.
#[tokio::test]
async fn a_copy_that_was_not_discarded_mends_the_file_after_that() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let desk = beside_a_job(&server);
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write /srv/data.bin", 2, cut);
    fs::write(&copy, large()).unwrap();
    let id = desk.until_failed().await.id;
    let (go_on, job) = held_job(&server, &desk.app);

    let discard = async {
        until(|| count(&server, "write /srv/large.bin") > 0).await;
        let mend = async { code(desk.edits.upload_now(&id).await) };
        let discard = async {
            let edit = desk.until(|edit| edit.state == EditState::Uploading).await;
            until_quiet(&server).await;
            let discard = timeout(SOON / 3, desk.discard(&edit));
            code(discard.await.expect("it waits for nobody"))
        };
        let ended = tokio::join!(mend, discard);
        go_on.send(()).unwrap();
        ended
    };
    let (job, ended) = tokio::join!(job, discard);

    assert_eq!(job.problems(), []);
    assert_eq!(ended, (Cancelled, PartlyWritten));
    time_goes_by(Duration::from_secs(12)).await;
    until(|| server.read("/srv/data.bin") == large()).await;
    desk.until_uploaded().await;
}

/// Nothing goes into the file as long as the app only looks at what is in it.
#[tokio::test]
async fn a_look_at_a_broken_file_can_be_given_up() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write /srv/data.bin", 2, cut);
    fs::write(&copy, large()).unwrap();
    let id = desk.until_failed().await.id;
    let written = count(&server, "write /srv/data.bin");

    server.when("read /srv/data.bin", 1, hold);
    let mend = async { code(desk.edits.upload_now(&id).await) };
    let discard = async {
        let edit = desk.until(|edit| edit.state == EditState::Uploading).await;
        assert!(!desk.edits.is_writing());
        code(desk.discard(&edit).await)
    };
    let ended = tokio::join!(mend, discard);

    assert_eq!(ended, (Cancelled, PartlyWritten));
    assert_eq!(count(&server, "write /srv/data.bin"), written);
}

/// Lets the app close, and calls `then` once the window has shown something.
/// Tells whether the app may end, and what the window has shown until then.
async fn close(
    desk: &Desk,
    then: impl AsyncFnOnce(&AtomicBool),
) -> (bool, Vec<OperationCloseState>) {
    let (is_closing, told) = (AtomicBool::new(true), Mutex::new(Vec::new()));
    let (asked, is_asked) = tokio::sync::oneshot::channel();
    let asked = Mutex::new(Some(asked));
    let tell = |state| {
        told.lock().unwrap().push(state);
        asked.lock().unwrap().take().map(|asked| asked.send(()));
    };
    let settle = async {
        let is_closing = || is_closing.load(Ordering::Relaxed);
        let settle = timeout(SOON, desk.edits.settle(is_closing, tell));
        let closes = settle.await.expect("it ends soon");
        // Nobody is asked any more.
        asked.lock().unwrap().take();
        closes
    };
    let answer = async {
        if is_asked.await.is_ok() {
            then(&is_closing).await;
        }
    };
    let (closes, ()) = tokio::join!(settle, answer);
    (closes, told.into_inner().unwrap())
}

/// Lets everybody write into the file and beside it, or nobody.
fn is_writable(server: &ssh_server::Shared, path: &str, is: bool) {
    let (file, folder) = match is {
        true => (0o100_644, 0o040_755),
        false => (0o100_444, 0o040_555),
    };
    server.change(path, |inode| inode.mode = file);
    server.change("/srv", |inode| inode.mode = folder);
}

#[tokio::test]
async fn an_app_without_unsent_edits_closes_at_once_and_asks_nothing() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let nobody = async |_: &AtomicBool| panic!("nobody is asked");
    assert_eq!(close(&desk, nobody).await, (true, Vec::new()));

    desk.open("web/srv/config.yml").await;
    let asked = until_quiet(&server).await;
    assert_eq!(close(&desk, nobody).await, (true, Vec::new()));
    assert_eq!(server.requests().len(), asked);
}

/// Somebody saves and closes the app at once.
#[tokio::test]
async fn the_app_closes_by_itself_when_everything_is_uploaded() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    fs::write(&copy, "new").unwrap();

    let closed = close(&desk, async |_| {}).await;

    // It is told only once, as the window follows the edits by itself.
    assert_eq!(closed, (true, vec![EditsUnsent]));
    assert_eq!(server.read("/srv/config.yml"), b"new");
}

#[tokio::test]
async fn the_app_stays_open_when_somebody_wants_to_see_the_edits() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    is_writable(&server, "/srv/config.yml", false);
    fs::write(&copy, "new").unwrap();

    let stay = async |is_closing: &AtomicBool| is_closing.store(false, Ordering::Relaxed);
    assert_eq!(close(&desk, stay).await, (false, vec![EditsUnsent]));

    is_writable(&server, "/srv/config.yml", true);
    desk.edits.upload_all();
    until(|| server.read("/srv/config.yml") == b"new").await;
}

/// They were told that the other one stays here. The app still waits for the
/// first one, and saves its projects after that.
#[tokio::test]
async fn no_upload_begins_when_somebody_leaves_the_rest_here() {
    let server = that_writes_in_place();
    for name in ["first.bin", "second.txt"] {
        write(&server, &format!("/srv/{name}"), "old");
    }
    let desk = Desk::at(&server);
    let first = desk.open("web/srv/first.bin").await;
    let second = desk.open("web/srv/second.txt").await;
    let (go_on, wait) = mpsc::channel();
    let hold = move |_: &ssh_server::Shared| {
        let _ = wait.recv_timeout(SOON);
    };
    server.when("write /srv/first.bin", 1, hold);
    fs::write(&first, large()).unwrap();
    until(|| count(&server, "write /srv/first.bin") > 0).await;
    fs::write(&second, "mine").unwrap();

    let leave = async |_: &AtomicBool| {
        desk.edits.leave_unsent();
        sleep(A_WHILE).await;
        go_on.send(()).unwrap();
    };
    assert_eq!(
        close(&desk, leave).await,
        (true, vec![EditsUnsent, Stopping])
    );
    assert_eq!(server.read("/srv/first.bin"), large());
    sleep(A_WHILE).await;
    assert_eq!(server.read("/srv/second.txt"), b"old");
    assert_eq!(fs::read(&second).unwrap(), b"mine");

    // The app stays open after all.
    desk.edits.go_on();
    until(|| server.read("/srv/second.txt") == b"mine").await;
}

/// An earlier run has left it, and somebody has just clicked.
#[tokio::test]
async fn the_app_waits_for_a_leftover_that_goes_into_a_file_that_is_there() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let mut desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    desk.edits.shutdown().await;
    fs::write(&copy, large()).unwrap();
    desk.start_again();
    let edit = desk.until(|edit| edit.state == EditState::Leftover).await;
    // Nobody is asked about it as long as it only waits.
    let nobody = async |_: &AtomicBool| panic!("nobody is asked");
    assert_eq!(close(&desk, nobody).await, (true, Vec::new()));

    server.when("write /srv/data.bin", 1, hold);
    let end = async {
        until(|| count(&server, "write /srv/data.bin") > 0).await;
        let closed = close(&desk, async |_| {}).await;
        assert_eq!(closed, (true, vec![Stopping]));
        assert_eq!(server.read("/srv/data.bin"), large());
    };
    let (uploaded, ()) = tokio::join!(desk.edits.upload_now(&edit.id), end);
    uploaded.unwrap();
}

/// It has asked already, and only saves its projects now.
#[tokio::test]
async fn what_is_saved_while_the_app_closes_holds_it_up() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let nobody = async |_: &AtomicBool| panic!("nobody is asked");
    assert_eq!(close(&desk, nobody).await, (true, Vec::new()));

    fs::write(&copy, "new").unwrap();
    assert_eq!(desk.edits.obstacle().await, Some(EditsUnsent));

    // Somebody who leaves everything here has said so about this as well.
    desk.edits.leave_unsent();
    fs::write(&copy, "newer").unwrap();
    assert_eq!(desk.edits.obstacle().await, None);
}

/// An update has ended all that reaches servers, and could not be installed
/// then. The app is still there.
#[tokio::test]
async fn an_edit_tells_when_nothing_can_go_to_its_server_any_more() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    desk.edits.shutdown().await;
    desk.app.hub.shutdown().await;

    desk.edits.go_on();
    fs::write(&copy, "new").unwrap();

    let code_of = |code| EditState::Failed { code };
    let edit = desk.until(|edit| edit.unsent).await;
    assert_eq!(edit.state, code_of(WorkerUnavailable));
    let upload = timeout(SOON, desk.edits.upload_now(&edit.id)).await;
    assert_eq!(code(upload.unwrap()), WorkerUnavailable);
    assert_eq!(server.read("/srv/config.yml"), b"old");
    // It is not lost, and nobody closes the app without knowing that.
    assert_eq!(fs::read(&copy).unwrap(), b"new");
    assert_eq!(desk.edits.obstacle().await, Some(EditsUnsent));
}

#[tokio::test]
async fn an_upload_ends_with_the_app_and_leaves_nothing_on_the_server() {
    let server = server(Login::Open);
    write(&server, "/srv/data.bin", "old");
    let mut desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write ", 1, hold);
    fs::write(&copy, large()).unwrap();
    until(|| count(&server, "write ") > 0).await;

    timeout(SOON, desk.edits.shutdown()).await.unwrap();

    assert_eq!(server.read("/srv/data.bin"), b"old");
    assert_eq!(server.names("/srv"), ["data.bin"]);
    desk.start_again();
    desk.until(|edit| edit.state == EditState::Leftover).await;
    assert_eq!(fs::read(&copy).unwrap(), large());
}

#[tokio::test]
async fn the_app_waits_for_what_goes_into_a_file_that_is_there() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write /srv/data.bin", 1, hold);
    fs::write(&copy, large()).unwrap();
    until(|| count(&server, "write /srv/data.bin") > 0).await;

    timeout(SOON, desk.edits.shutdown()).await.unwrap();

    assert_eq!(server.read("/srv/data.bin"), large());
}

/// It is large, or the line is slow.
#[tokio::test]
async fn a_long_write_into_a_file_that_is_there_is_not_cut_off_by_the_end() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    let hold = |_: &ssh_server::Shared| thread::sleep(Duration::from_secs(4));
    server.when("write /srv/data.bin", 1, hold);
    fs::write(&copy, large()).unwrap();
    until(|| count(&server, "write /srv/data.bin") > 0).await;

    timeout(SOON, desk.edits.shutdown()).await.unwrap();

    assert_eq!(server.read("/srv/data.bin"), large());
}

/// What was there is there still, and the copy as well.
#[tokio::test]
async fn a_silent_server_does_not_hold_up_the_end_of_the_app() {
    let server = server(Login::Open);
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write ", 1, |server| server.stall());
    fs::write(&copy, large()).unwrap();
    until(|| count(&server, "write ") > 0).await;

    let end = Instant::now();
    timeout(SOON, desk.edits.shutdown()).await.unwrap();

    let took = end.elapsed();
    assert!(took < Duration::from_secs(6), "{took:?}");
    assert_eq!(server.read("/srv/data.bin"), b"old");
    server.go_on();
}

/// Somebody can go on saving.
#[tokio::test]
async fn nothing_goes_to_a_server_after_the_end_of_the_app() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    let again = copy.clone();
    let save = move |server: &ssh_server::Shared| {
        fs::write(&again, "once more").unwrap();
        hold(server);
    };
    server.when("write /srv/data.bin", 1, save);
    fs::write(&copy, large()).unwrap();
    until(|| count(&server, "write /srv/data.bin") > 0).await;

    timeout(SOON, desk.edits.shutdown()).await.unwrap();

    sleep(A_WHILE).await;
    assert_eq!(server.read("/srv/data.bin"), large());
}

/// Somebody has asked for it before the end, and the one before was under way.
#[tokio::test]
async fn an_upload_that_waits_for_another_one_does_not_begin_after_the_end_of_the_app() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    let again = copy.clone();
    let save = move |server: &ssh_server::Shared| {
        fs::write(&again, "once more").unwrap();
        hold(server);
    };
    server.when("write /srv/data.bin", 1, save);
    fs::write(&copy, large()).unwrap();
    until(|| count(&server, "write /srv/data.bin") > 0).await;
    let id = desk.list().await[0].id.clone();

    let (next, ()) = tokio::join!(biased; desk.edits.upload_now(&id), desk.edits.shutdown());

    assert_eq!(code(next), Cancelled);
    assert_eq!(server.read("/srv/data.bin"), large());
    assert_eq!(fs::read(&copy).unwrap(), b"once more");
}

/// Whoever closes the app leaves no broken file there.
#[tokio::test]
async fn the_app_knows_whether_something_goes_into_a_file_that_is_there() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write /srv/data.bin", 1, hold);
    fs::write(&copy, large()).unwrap();
    assert!(!desk.edits.is_writing());
    until(|| count(&server, "write /srv/data.bin") > 0).await;
    assert!(desk.edits.is_writing());

    desk.until_uploaded().await;
    assert!(!desk.edits.is_writing());
    assert_eq!(server.read("/srv/data.bin"), large());
}

#[tokio::test]
async fn what_was_not_uploaded_can_be_when_the_app_closes() {
    let server = server(Login::Open);
    for name in ["left.txt", "failed.txt", "other.txt", "new.txt"] {
        write(&server, &format!("/srv/{name}"), "old");
    }
    let mut desk = Desk::at(&server);
    let left = desk.open("web/srv/left.txt").await;
    desk.start_again();
    fs::write(&left, "mine").unwrap();
    let mut copies = Vec::new();
    for name in ["failed.txt", "other.txt", "new.txt"] {
        copies.push(desk.open(&format!("web/srv/{name}")).await);
    }
    // Nobody may write this one, and the next one is another by now.
    server.change("/srv/failed.txt", |file| file.mode = 0o100_444);
    server.change("/srv", |folder| folder.mode = 0o040_555);
    write(&server, "/srv/other.txt", "theirs");
    for copy in &copies[..2] {
        fs::write(copy, "mine").unwrap();
    }
    let state = async |name: &str| {
        let path = on(&format!("web/srv/{name}"));
        let edits = desk.list().await;
        let edit = edits.into_iter().find(|edit| edit.path == path);
        edit.unwrap().state
    };
    while !matches!(state("failed.txt").await, EditState::Failed { .. })
        || !matches!(state("other.txt").await, EditState::Conflict { .. })
    {
        sleep(Duration::from_millis(20)).await;
    }
    server.change("/srv/failed.txt", |file| file.mode = 0o100_644);
    server.change("/srv", |folder| folder.mode = 0o040_755);
    fs::write(&copies[2], "mine").unwrap();
    assert_eq!(desk.edits.unsent().await, 3);

    desk.edits.upload_all();

    until(|| server.read("/srv/failed.txt") == b"mine").await;
    until(|| server.read("/srv/new.txt") == b"mine").await;
    while desk.edits.unsent().await > 1 {
        sleep(Duration::from_millis(20)).await;
    }
    sleep(A_WHILE).await;
    // These two still wait for the person.
    assert!(matches!(
        state("other.txt").await,
        EditState::Conflict { .. }
    ));
    assert_eq!(server.read("/srv/other.txt"), b"theirs");
    assert_eq!(state("left.txt").await, EditState::Leftover);
    assert_eq!(server.read("/srv/left.txt"), b"old");
}

#[tokio::test]
async fn a_server_that_does_not_answer_holds_up_no_upload_to_another_one() {
    let (silent, server) = (server(Login::Open), server(Login::Open));
    let desk = Desk::with(App::new([("silent", &silent), ("web", &server)]));
    for server in [&silent, &server] {
        write(server, "/srv/a.txt", "old");
    }
    let first = desk.open("silent/srv/a.txt").await;
    let second = desk.open("web/srv/a.txt").await;
    // This one does not go there by itself any more.
    server.change("/srv/a.txt", |file| file.mode = 0o100_444);
    server.change("/srv", |folder| folder.mode = 0o040_555);
    fs::write(&second, "mine").unwrap();
    while !matches!(desk.list().await[1].state, EditState::Failed { .. }) {
        sleep(Duration::from_millis(20)).await;
    }
    server.change("/srv/a.txt", |file| file.mode = 0o100_644);
    server.change("/srv", |folder| folder.mode = 0o040_755);
    silent.stall();
    fs::write(&first, "mine").unwrap();

    desk.edits.upload_all();

    until(|| server.read("/srv/a.txt") == b"mine").await;
    assert_eq!(silent.read("/srv/a.txt"), b"old");
    silent.go_on();
    until(|| silent.read("/srv/a.txt") == b"mine").await;
}

/// The editor still has it open, and makes the folder again when it saves.
#[tokio::test]
async fn a_save_after_the_end_is_shown_and_not_lost() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let id = desk.list().await.remove(0).id;
    desk.edits.finish(&id).await.unwrap();

    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::write(&copy, "late").unwrap();
    let edit = desk.until(|edit| edit.state == EditState::Leftover).await;
    sleep(A_WHILE).await;
    assert_eq!(server.read("/srv/config.yml"), b"old");

    desk.edits.upload_now(&edit.id).await.unwrap();
    assert_eq!(server.read("/srv/config.yml"), b"late");
    assert!(desk.list().await.is_empty());
}

#[tokio::test]
async fn after_a_crash_unsent_copies_are_listed_and_sent_ones_removed() {
    let server = server(Login::Open);
    for name in ["sent.txt", "unsent.txt", "same.txt"] {
        write(&server, &format!("/srv/{name}"), "old");
    }
    let mut desk = Desk::at(&server);
    let sent = desk.open("web/srv/sent.txt").await;
    let unsent = desk.open("web/srv/unsent.txt").await;
    let same = desk.open("web/srv/same.txt").await;
    fs::write(&sent, "new").unwrap();
    until(|| server.read("/srv/sent.txt") == b"new").await;
    // By then it is written down as well.
    let is_done = |edit: &EditView| edit.state == EditState::Watching && !edit.unsent;
    let all_done = async {
        while !desk.list().await.iter().all(is_done) {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(SOON, all_done)
        .await
        .expect("it is written down soon");

    desk.start_again();
    fs::write(&unsent, "mine").unwrap();
    // The same content, with another time.
    fs::write(&same, "old").unwrap();
    let edit = desk.until(|edit| edit.state == EditState::Leftover).await;
    assert_eq!(edit.path, on("web/srv/unsent.txt"));
    assert!(!sent.parent().unwrap().exists());
    assert!(!same.parent().unwrap().exists());

    // It waits for the person.
    sleep(A_WHILE).await;
    assert_eq!(server.read("/srv/unsent.txt"), b"old");
    desk.edits.upload_now(&edit.id).await.unwrap();
    assert_eq!(server.read("/srv/unsent.txt"), b"mine");
    assert!(desk.list().await.is_empty());
    assert!(!unsent.parent().unwrap().exists());
}

/// A folder with all that is in this one now.
fn copied(folder: &Path) -> io::Result<TempDir> {
    let copied = tempfile::tempdir()?;
    for path in all_files(folder) {
        let to = copied.path().join(path.strip_prefix(folder).unwrap());
        if path.is_dir() {
            fs::create_dir_all(to)?;
            continue;
        }
        fs::write(&to, fs::read(&path)?)?;
        // It would look like something that somebody has saved otherwise.
        let time = fs::metadata(&path)?.modified()?;
        OpenOptions::new()
            .write(true)
            .open(to)?
            .set_modified(time)?;
    }
    Ok(copied)
}

/// The app opens a file and is gone when there `is` such a file on this PC. The
/// next one starts with all that is there at this moment.
async fn crash(desk: &mut Desk, path: &str, is: impl Fn(&Path) -> bool) {
    let moment = async {
        loop {
            if let Ok(data) = copied(desk.data.path())
                && all_files(data.path()).iter().any(|path| is(path))
            {
                return data;
            }
            sleep(Duration::from_millis(10)).await;
        }
    };
    let data = tokio::select! {
        opened = desk.begin(path) => panic!("{opened:?}"),
        data = moment => data,
    };
    desk.data = data;
    desk.start_again();
}

fn is_part(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "part")
}

fn slow() -> TestServer {
    TestServer::start(TestServerOptions {
        latency: Duration::from_millis(100),
        ..TestServerOptions::default()
    })
}

/// Nobody has seen anything of it.
#[tokio::test]
async fn after_a_crash_nothing_stays_of_a_file_that_was_just_being_opened() {
    let is_whole = |path: &Path| path.is_file() && path.ends_with("data.bin");
    for is in [is_part, is_whole] {
        let server = slow();
        write(&server, "/srv/data.bin", large());
        let mut desk = Desk::at(&server);
        desk.app.hub.browse(&name("web")).await.unwrap();

        crash(&mut desk, "web/srv/data.bin", is).await;

        assert!(desk.list().await.is_empty());
        assert_eq!(desk.all_files(), Vec::<PathBuf>::new());
        let copy = desk.open("web/srv/data.bin").await;
        assert_eq!(fs::read(&copy).unwrap(), large());
    }
}

/// Somebody else has changed it meanwhile.
#[tokio::test]
async fn after_a_crash_nothing_stays_of_a_file_that_was_being_fetched_again() {
    let server = slow();
    write(&server, "/srv/data.bin", "old");
    let mut desk = Desk::at(&server);
    desk.open("web/srv/data.bin").await;
    write(&server, "/srv/data.bin", large());

    crash(&mut desk, "web/srv/data.bin", is_part).await;

    assert!(desk.list().await.is_empty());
    assert_eq!(desk.all_files(), Vec::<PathBuf>::new());
}

/// It was written down before whose the half of it is.
#[tokio::test]
async fn after_a_crash_in_the_middle_of_a_write_the_file_is_mended_without_a_conflict() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let mut desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    let (tell, at_that_moment) = mpsc::channel();
    let folder = desk.data.path().to_owned();
    server.when("write /srv/data.bin", 2, move |server| {
        tell.send(copied(&folder).unwrap()).unwrap();
        cut(server);
    });
    fs::write(&copy, large()).unwrap();
    desk.until_failed().await;
    desk.data = at_that_moment.recv().unwrap();

    desk.start_again();

    let edit = desk.until(|edit| edit.state == EditState::Leftover).await;
    assert!(edit.broken);
    assert_ne!(server.read("/srv/data.bin"), large());
    desk.edits.upload_now(&edit.id).await.unwrap();
    assert_eq!(server.read("/srv/data.bin"), large());
}

/// Both versions are worth something.
#[tokio::test]
async fn a_file_with_a_copy_of_the_last_run_is_not_opened_over_it() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let mut desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    desk.start_again();
    fs::write(&copy, "mine").unwrap();
    desk.opened.lock().unwrap().clear();

    let edit = desk.begin("web/srv/config.yml").await.unwrap();

    assert_eq!(edit.state, EditState::Leftover);
    assert!(desk.opened.lock().unwrap().is_empty());
    assert_eq!(fs::read(&copy).unwrap(), b"mine");
}

/// The app has removed the copy, as it was on the server. An editor that still
/// has it open makes it again, and its person takes that for an upload.
#[tokio::test]
async fn a_save_into_a_copy_of_the_last_run_is_noticed_by_itself() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let mut desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    fs::write(&copy, "sent").unwrap();
    until(|| server.read("/srv/config.yml") == b"sent").await;
    desk.until_uploaded().await;
    desk.edits.shutdown().await;
    desk.start_again();
    assert!(desk.list().await.is_empty());
    assert!(!copy.exists());
    while timeout(Duration::from_millis(300), desk.edits.changed())
        .await
        .is_ok()
    {}

    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::write(&copy, "late").unwrap();

    let told = timeout(SOON, desk.edits.changed()).await;
    told.expect("nobody asks for the list any more");
    desk.until(|edit| edit.state == EditState::Leftover).await;
    assert_eq!(server.read("/srv/config.yml"), b"sent");
}

/// Something has removed the copy, and the app was gone in the middle of a write.
/// What was on its way is the only whole version of both then.
#[tokio::test]
async fn a_partial_write_is_finished_although_its_copy_is_gone() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let mut desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write /srv/data.bin", 2, |server| server.go_away());
    fs::write(&copy, large()).unwrap();
    desk.until_failed().await;
    desk.edits.shutdown().await;
    fs::remove_file(&copy).unwrap();
    server.come_back();

    desk.start_again();

    let edit = desk.until(|edit| edit.state == EditState::Leftover).await;
    assert!(edit.broken && edit.unsent);
    assert_eq!(fs::read(&copy).unwrap(), large());
    desk.edits.upload_now(&edit.id).await.unwrap();
    assert_eq!(server.read("/srv/data.bin"), large());
}

/// Somebody takes a change back when half of it is on the server already. What was
/// there before it is only in the copy then.
#[tokio::test]
async fn a_change_that_was_taken_back_in_the_middle_of_a_write_is_not_lost() {
    let server = that_writes_in_place();
    write(&server, "/srv/data.bin", "old");
    let mut desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    server.when("write /srv/data.bin", 2, |server| server.go_away());
    fs::write(&copy, large()).unwrap();
    desk.until_failed().await;
    desk.edits.shutdown().await;
    fs::write(&copy, "old").unwrap();
    server.come_back();

    desk.start_again();

    let edit = desk.until(|edit| edit.state == EditState::Leftover).await;
    assert!(edit.broken && edit.unsent);
    assert_eq!(fs::read(&copy).unwrap(), b"old");
    desk.edits.upload_now(&edit.id).await.unwrap();
    assert_eq!(server.read("/srv/data.bin"), b"old");
}

/// Some programs keep the time of a file when they save it.
#[tokio::test]
async fn a_copy_that_only_looks_like_the_last_upload_is_shown_at_the_next_start() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let mut desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    desk.edits.shutdown().await;
    let time = fs::metadata(&copy).unwrap().modified().unwrap();
    fs::write(&copy, "new").unwrap();
    let file = OpenOptions::new().write(true).open(&copy).unwrap();
    file.set_modified(time).unwrap();
    drop(file);

    desk.start_again();

    let edit = desk.until(|edit| edit.state == EditState::Leftover).await;
    assert!(edit.unsent);
    assert_eq!(fs::read(&copy).unwrap(), b"new");
}

/// Nobody can know what it is called, and what an editor puts beside it.
#[tokio::test]
async fn files_that_are_called_like_ours_stay() {
    let ours = ".projectpane-0123456789abcdef.part";
    let server = server(Login::Open);
    write(&server, &format!("/srv/{ours}"), "old");
    write(&server, "/srv/a.txt", "old");
    let mut desk = Desk::at(&server);
    let first = desk.open(&format!("web/srv/{ours}")).await;
    let second = desk.open("web/srv/a.txt").await;
    desk.edits.shutdown().await;
    fs::write(&first, "mine").unwrap();
    let beside = second.with_file_name(ours);
    fs::write(&beside, "of the editor").unwrap();

    desk.start_again();

    let edit = desk.until(|edit| edit.state == EditState::Leftover).await;
    assert_eq!(edit.path, on(&format!("web/srv/{ours}")));
    assert_eq!(fs::read(&first).unwrap(), b"mine");
    assert_eq!(fs::read(&beside).unwrap(), b"of the editor");
}

/// Both of these files, the newest one first.
fn lists(desk: &Desk) -> [PathBuf; 2] {
    let folder = desk.data.path().join("remote-edits");
    [folder.join("index.json"), folder.join("index.json.bak")]
}

/// Nobody knows any more where it has come from, but it is there.
#[tokio::test]
async fn a_copy_of_which_nothing_is_written_down_is_shown() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let mut desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    desk.edits.shutdown().await;
    fs::write(&copy, "mine").unwrap();
    for list in lists(&desk) {
        fs::write(list, "{").unwrap();
    }

    desk.start_again();

    let list = desk.edits.list().await.unwrap();
    assert!(list.edits.is_empty(), "{list:?}");
    let [lost] = &list.lost[..] else {
        panic!("{list:?}");
    };
    assert_eq!((&*lost.name, lost.mine.size), ("config.yml", 4));
    desk.reopen(&lost.id).await.unwrap();
    assert_eq!(desk.opened.lock().unwrap().last().unwrap().0, copy);

    // Only what the person has seen is thrown away.
    fs::write(&copy, "mine again").unwrap();
    let discard = desk.edits.discard(&lost.id, &lost.version).await;
    assert_eq!(code(discard), StaleRequest);
    assert_eq!(fs::read(&copy).unwrap(), b"mine again");
    let lost = desk.edits.list().await.unwrap().lost.remove(0);
    desk.edits.discard(&lost.id, &lost.version).await.unwrap();
    assert!(!copy.parent().unwrap().exists());
    assert!(desk.edits.list().await.unwrap().lost.is_empty());

    // It can be edited again.
    desk.begin("web/srv/config.yml").await.unwrap();
}

/// The same was on its way to the server when that went away.
#[tokio::test]
async fn a_discarded_file_does_not_come_back_as_what_was_on_its_way() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let mut desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    server.go_away();
    fs::write(&copy, "mine").unwrap();
    desk.until_failed().await;
    desk.edits.shutdown().await;
    let on_its_way = copy.parent().unwrap().with_extension("sending");
    assert_eq!(fs::read(&on_its_way).unwrap(), b"mine");
    for list in lists(&desk) {
        fs::write(list, "{").unwrap();
    }
    desk.start_again();
    let list = desk.edits.list().await.unwrap();
    let [lost] = &list.lost[..] else {
        panic!("{list:?}");
    };
    assert_eq!(lost.name, "config.yml");

    desk.edits.discard(&lost.id, &lost.version).await.unwrap();

    for _ in 0..2 {
        let list = desk.edits.list().await.unwrap();
        assert!(list.lost.is_empty(), "{list:?}");
        desk.start_again();
    }
    assert!(!on_its_way.exists());
}

/// This app cannot read it, and must not throw away anything that is in it.
#[tokio::test]
async fn a_list_of_a_newer_app_is_told_and_stays() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let mut desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    desk.edits.shutdown().await;
    let newer = r#"{"schemaVersion":2,"edits":[],"more":1}"#;
    for list in lists(&desk) {
        fs::write(list, newer).unwrap();
    }

    desk.start_again();

    assert_eq!(code(desk.edits.list().await), NewerData);
    assert_eq!(code(desk.begin("web/srv/config.yml").await), NewerData);
    assert_eq!(desk.edits.obstacle().await, None);
    assert_eq!(fs::read(&copy).unwrap(), b"old");
    for list in lists(&desk) {
        assert_eq!(fs::read_to_string(list).unwrap(), newer);
    }
}

/// By then another content was there, and the person has taken that back while
/// the app was closed.
#[tokio::test]
async fn no_copy_goes_on_the_word_of_an_older_list() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let mut desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    let [list, before] = lists(&desk);
    let older = fs::read(&list).unwrap();
    fs::write(&copy, "new").unwrap();
    until(|| server.read("/srv/config.yml") == b"new").await;
    desk.until_uploaded().await;
    desk.edits.shutdown().await;
    fs::write(&copy, "old").unwrap();
    fs::write(&before, older).unwrap();

    for is_gone in [false, true] {
        match is_gone {
            true => fs::remove_file(&list).unwrap(),
            false => fs::write(&list, "damaged").unwrap(),
        }
        desk.start_again();
        let edit = desk.until(|edit| edit.state == EditState::Leftover).await;
        assert!(edit.unsent);
        assert_eq!(fs::read(&copy).unwrap(), b"old");
        fs::write(&list, "damaged").unwrap();
    }
    let edit = desk.until(|edit| edit.state == EditState::Leftover).await;
    let answer = desk.edits.upload_now(&edit.id).await;
    assert_eq!(code(answer), RemoteChanged);
    assert_eq!(server.read("/srv/config.yml"), b"new");
}

/// It was written when the file was just being opened.
#[tokio::test]
async fn no_copy_goes_because_a_list_does_not_know_it_yet() {
    let server = server(Login::Open);
    write(&server, "/srv/config.yml", "old");
    let mut desk = Desk::at(&server);
    let copy = desk.open("web/srv/config.yml").await;
    desk.edits.shutdown().await;
    fs::write(&copy, "mine").unwrap();
    fs::write(&lists(&desk)[0], "damaged").unwrap();

    desk.start_again();
    desk.list().await;

    assert_eq!(fs::read(&copy).unwrap(), b"mine");
}

/// Somebody without servers gets no folder for this either.
#[tokio::test]
async fn nothing_is_made_before_the_first_file_is_opened() {
    let server = server(Login::Open);
    let desk = Desk::at(&server);

    assert!(desk.list().await.is_empty());
    assert_eq!(desk.edits.unsent().await, 0);

    assert_eq!(all_files(desk.data.path()), [desk.data.path()]);
    assert_eq!(server.requests(), [""; 0]);
}

/// More than one request can hold.
#[tokio::test]
async fn a_large_file_is_edited_like_a_small_one() {
    let server = server(Login::Open);
    write(&server, "/srv/data.bin", large());
    let desk = Desk::at(&server);
    let copy = desk.open("web/srv/data.bin").await;
    assert_eq!(fs::read(&copy).unwrap(), large());

    let mut new = large();
    new[LARGE / 2] ^= 1;
    fs::write(&copy, &new).unwrap();
    until(|| server.read("/srv/data.bin") == new).await;
    desk.until_uploaded().await;
}

// ---------------------------------------------------------- for the window

/// `remote-edit-ipc.test.ts` reads the same file.
#[test]
fn the_window_reads_what_it_gets() {
    let replies = include_str!("../../tests/fixtures/remote-replies.json");
    let replies: serde_json::Value = serde_json::from_str(replies).unwrap();
    let edit = |number: u8, state| EditView {
        id: format!("edit-{number}"),
        path: on(&format!(
            "test-server/srv/{}.txt",
            char::from(b'a' - 1 + number)
        )),
        to: None,
        state,
        uploaded_at_ms: None,
        opened: RemoteStamp::default(),
        mine: None,
        unsent: false,
        held: false,
        broken: false,
        leftover: false,
        version: "none".into(),
    };
    let there = |size, mtime| RemoteStamp {
        size: Some(size),
        mtime,
    };
    let mine = |size, modified_ms| Mine { size, modified_ms };
    let conflict = |server, blocked| EditState::Conflict { server, blocked };
    let broken = EditState::Failed {
        code: RemoteDisconnected,
    };

    let edits = vec![
        EditView {
            uploaded_at_ms: Some(1_798_700_000_000),
            opened: there(12, Some(1_798_700_000)),
            mine: Some(mine(12, 1_798_700_000_123)),
            unsent: true,
            held: true,
            version: "12 134431736001230000".into(),
            ..edit(1, EditState::Watching)
        },
        EditView {
            unsent: true,
            ..edit(2, conflict(Some(there(9, None)), false))
        },
        EditView {
            opened: there(3, Some(1_798_700_000)),
            unsent: true,
            ..edit(3, conflict(None, true))
        },
        EditView {
            to: Some(on("test-server/srv/d (내 수정본).txt")),
            opened: there(3, Some(1_798_700_000)),
            unsent: true,
            broken: true,
            leftover: true,
            version: "none broken".into(),
            ..edit(4, broken)
        },
        edit(5, EditState::Opening),
        edit(6, EditState::Uploading),
        EditView {
            unsent: true,
            leftover: true,
            ..edit(7, EditState::Leftover)
        },
    ];
    let lost = vec![LostView {
        id: "00000000-0000-4000-8000-000000000001/notes.txt".into(),
        name: "notes.txt".into(),
        mine: mine(4, 1_798_700_000_000),
        version: "4 134431736000000000".into(),
    }];
    let list = EditList { edits, lost };
    assert_eq!(serde_json::to_value(list).unwrap(), replies["edits"]);
}
