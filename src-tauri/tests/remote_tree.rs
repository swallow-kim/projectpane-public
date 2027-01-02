#![cfg(windows)]
//! Folders of servers in a folder tree. With the ssh.exe of Windows and real
//! servers, and without anything of the user's own.

#[path = "support/credentials.rs"]
mod credentials;
#[path = "support/ssh_client.rs"]
mod ssh_client;
#[path = "support/ssh_server.rs"]
mod ssh_server;

use std::{fs, sync::Arc, time::Duration};

use credentials::MemoryCredentials;
use projectpane_core::{
    domain::*,
    persistence::servers::ServerStore,
    services::{
        FolderTrees, Trees,
        remote::{RemoteHub, trees::RemoteTrees},
    },
};
use ssh_client::{HELPER, SOON, home, host, server, time_goes_by, until};
use ssh_server::{Login, Shown, TestServer, TestServerOptions};
use tempfile::TempDir;
use tokio::{
    join,
    task::JoinHandle,
    time::{Instant, sleep, timeout},
};

const FILE: u32 = 0o100_644;
const FOLDER: u32 = 0o040_755;

// ------------------------------------------------------- what is in a folder

#[tokio::test]
async fn folders_and_links_to_folders_are_listed() {
    let server = server(Login::Open);
    server.show(
        "/srv",
        vec![
            Shown::new("notes.txt", FILE),
            Shown::new("web", FOLDER),
            Shown::new(".git", FOLDER),
            Shown::link("current", Some(FOLDER)),
            Shown::link("readme", Some(FILE)),
            Shown::link("gone", None),
            Shown::new("socket", 0o140_755),
        ],
    );
    server.show("/srv/current", vec![Shown::new("index.html", FILE)]);
    let app = App::new(&server);

    let read = app.read(1, "sftp://web/srv").await.unwrap();

    assert_eq!(read, (names(&[".git", "current", "web"]), false));
    // No folder is in that one, which is a link itself.
    assert_eq!(
        app.read(2, "sftp://web/srv/current").await.unwrap(),
        (Vec::new(), false)
    );
}

#[tokio::test]
async fn folders_have_the_same_order_as_on_this_pc() {
    let (folder, server) = (tempfile::tempdir().unwrap(), server(Login::Open));
    for name in [
        "part10",
        "Part2",
        "가",
        "_x",
        "src",
        "SRC2",
        "사진 1",
        "사진 01",
    ] {
        fs::create_dir(folder.path().join(name)).unwrap();
        server.make_folder(&format!("/{name}"));
    }
    let here = FolderTrees::new(HELPER.into(), Duration::from_secs(8));
    let here_read = here.read(ReadTreeFolder {
        identity: identity(1),
        path: folder.path().to_str().unwrap().into(),
    });

    let there = App::new(&server).read(1, "sftp://web/").await.unwrap().0;

    assert_eq!(there, here_read.await.unwrap().folders);
    here.shutdown().await.unwrap();
}

/// Nobody could open them by their path.
#[tokio::test]
async fn names_that_no_path_can_hold_are_left_out() {
    let server = server(Login::Open);
    server.show(
        "/",
        vec![
            Shown::new("plain", FOLDER),
            Shown::new(r"with\backslash", FOLDER),
            Shown::new("line\nbreak", FOLDER),
            Shown::new(b"euc \xB0\xA1".as_slice(), FOLDER),
        ],
    );
    let app = App::new(&server);

    let (folders, is_capped) = app.read(1, "sftp://web/").await.unwrap();

    assert_eq!(folders, names(&["plain", r"with\backslash"]));
    assert!(!is_capped);
}

#[tokio::test]
async fn more_than_10000_folders_are_capped() {
    let server = server(Login::Open);
    let some = |count: usize| (0..count).map(|n| Shown::new(format!("folder {n}"), FOLDER));
    server.show("/many", some(MAX_TREE_FOLDERS + 500).collect());
    server.show("/just", some(MAX_TREE_FOLDERS).collect());
    let app = App::new(&server);

    let (folders, is_capped) = app.read(1, "sftp://web/many").await.unwrap();
    assert!(is_capped);
    assert_eq!(folders.len(), MAX_TREE_FOLDERS);

    let (folders, is_capped) = app.read(2, "sftp://web/just").await.unwrap();
    assert!(!is_capped);
    assert_eq!(folders.len(), MAX_TREE_FOLDERS);
}

/// The tree opens only what somebody opens in it.
#[tokio::test]
async fn a_link_loop_opens_one_level_at_a_time() {
    let server = server(Login::Open);
    server.make_folder("/srv/site");
    server.link("/srv/site/up", "/srv");
    let app = App::new(&server);

    let mut path = String::from("sftp://web/srv");
    for generation in [1, 3, 5] {
        let site = app.read(generation, &path).await.unwrap();
        assert_eq!(site, (names(&["site"]), false), "{path}");
        path += "/site";
        let up = app.read(generation + 1, &path).await.unwrap();
        assert_eq!(up, (names(&["up"]), false), "{path}");
        path += "/up";
    }
    let opened = server
        .requests()
        .iter()
        .filter(|asked| asked.starts_with("opendir "))
        .count();
    assert_eq!(opened, 6);
}

#[tokio::test]
async fn a_folder_that_cannot_be_read_says_why() {
    let server = server(Login::Open);
    server.write("/notes.txt", "hello");
    let app = App::new(&server);

    for (generation, (path, code)) in (1..).zip([
        ("sftp://web/gone", FaultCode::NotFound),
        ("sftp://web/notes.txt", FaultCode::NotFound),
        ("sftp:///etc", FaultCode::InvalidPath),
        ("sftp://other/etc", FaultCode::NotFound),
    ]) {
        assert_eq!(
            app.read(generation, path).await.unwrap_err().code,
            code,
            "{path}"
        );
    }
}

// ------------------------------------------------------------ the connection

#[tokio::test]
async fn a_disconnected_server_answers_login_needed_without_a_prompt() {
    let server = server(Login::Password("right"));
    let app = App::new(&server);

    let read = app.read(1, "sftp://web/").await;

    assert_eq!(read.unwrap_err().code, FaultCode::LoginNeeded);
    assert!(app.hub.prompts().is_empty());
    assert_eq!(server.passwords(), 0);
}

#[tokio::test]
async fn a_link_that_gives_no_answer_does_not_hold_up_its_folder() {
    let server = server(Login::Open);
    let links = ["docs", "nas"].map(|name| Shown::link(name, Some(FOLDER)));
    server.show("/", [&links[..], &[Shown::new("web", FOLDER)]].concat());
    server.hang_at("/nas");
    let app = App::new(&server);

    let read = app.read_apart(1, "sftp://web/");
    until(|| count(&server, "stat /nas") == 1).await;
    time_goes_by(Duration::from_secs(5)).await;

    // There may be one more.
    let read = timeout(SOON, read).await.expect("soon").unwrap();
    assert_eq!(read.unwrap(), (names(&["docs", "web"]), true));
}

/// What the panes ask goes over the same connection.
#[tokio::test]
async fn a_tree_asks_about_sixteen_links_at_once() {
    let server = distant_server();
    let links = (0..400).map(|n| Shown::link(&format!("link {n}"), Some(FOLDER)));
    server.show("/srv", links.collect());
    let app = App::new(&server);
    app.read(1, "sftp://web/").await.unwrap();
    let began = Instant::now();

    let (folders, is_capped) = app.read(2, "sftp://web/srv").await.unwrap();

    assert_eq!((folders.len(), is_capped), (400, false));
    // So many each time, and the answers take 100 ms.
    let took = began.elapsed();
    assert!(took >= Duration::from_millis(400 / 16 * 100), "{took:?}");
}

#[tokio::test]
async fn a_folder_that_gives_no_answer_is_given_up() {
    let server = server(Login::Open);
    server.make_folder("/mnt/nas");
    server.make_folder("/srv/site");
    server.hang_at("/mnt/nas");
    let app = App::new(&server);

    let read = app.read_apart(1, "sftp://web/mnt/nas");
    until(|| count(&server, "opendir /mnt/nas") == 1).await;
    time_goes_by(Duration::from_secs(9)).await;
    // That is soon enough, without the 30 seconds that a folder can take.
    let read = timeout(Duration::from_secs(10), read).await;
    let read = read.expect("at once").unwrap();
    assert_eq!(read.unwrap_err().code, FaultCode::Timeout);

    // The server is stuck with it, so the next one is asked for another way.
    let next = app.read_apart(2, "sftp://web/srv");
    time_goes_by(Duration::from_secs(10)).await;
    let next = timeout(SOON, next).await.expect("soon").unwrap();
    assert_eq!(next.unwrap(), (names(&["site"]), false));
    assert_eq!(server.visits(), 2);
}

// ------------------------------------------------------------------ the tree

#[tokio::test]
async fn a_newer_read_ends_the_one_before_it() {
    let server = distant_server();
    server.show("/many", folders(5_000));
    server.show("/few", folders(3));
    let app = App::new(&server);
    app.read(1, "sftp://web/few").await.unwrap();

    let first = app.read_apart(2, "sftp://web/many");
    until(|| count(&server, "readdir /many") > 0).await;
    let second = app.read(3, "sftp://web/few").await.unwrap();

    assert_eq!(second.0.len(), 3);
    let first = timeout(SOON, first).await.expect("soon").unwrap();
    assert_eq!(first.unwrap_err().code, FaultCode::StaleRequest);
    let asked = count(&server, "readdir /many");
    sleep(Duration::from_millis(500)).await;
    assert!(count(&server, "readdir /many") <= asked + 8);
    // One that comes late has lost its turn.
    let late = app.read(3, "sftp://web/few").await;
    assert_eq!(late.unwrap_err().code, FaultCode::StaleRequest);
}

#[tokio::test]
async fn a_read_ends_at_once_when_it_is_cancelled_or_its_tree_is_closed() {
    let server = distant_server();
    server.show("/many", folders(5_000));
    let app = App::new(&server);

    for generation in [1, 11] {
        let [asked, closed] = ["readdir /many", "close /many"].map(|what| count(&server, what));
        let read = app.read_apart(generation, "sftp://web/many");
        until(|| count(&server, "readdir /many") > asked).await;
        // That one is over already.
        app.trees.cancel(&identity(generation + 1)).unwrap();
        sleep(Duration::from_millis(50)).await;
        assert!(!read.is_finished());
        match generation {
            1 => app.trees.cancel(&identity(generation)).unwrap(),
            _ => app.trees.close(&identity(generation + 2)).unwrap(),
        }
        let read = timeout(Duration::from_secs(1), read)
            .await
            .expect("at once")
            .unwrap();
        let code = read.unwrap_err().code;
        assert!(
            matches!(code, FaultCode::Cancelled | FaultCode::StaleRequest),
            "{code:?}"
        );
        until(|| count(&server, "close /many") > closed).await;
    }
    // Sent before the tree was closed.
    let late = app.read(12, "sftp://web/many").await;
    assert_eq!(late.unwrap_err().code, FaultCode::StaleRequest);
    assert!(app.read(14, "sftp://web/many").await.is_ok());
}

/// The tree leaves this PC first, and that takes a moment.
#[tokio::test]
async fn a_read_that_is_cancelled_before_it_begins_does_not_begin() {
    let folder = tempfile::tempdir().unwrap();
    let server = server(Login::Open);
    server.make_folder("/srv/site");
    let app = App::new(&server);
    let local = FolderTrees::new(HELPER.into(), Duration::from_secs(8));
    let trees = Trees {
        local: &local,
        remote: Some(&app.trees),
    };
    let read = |generation, path: &str| {
        trees.read(ReadTreeFolder {
            identity: identity(generation),
            path: path.into(),
        })
    };
    read(1, folder.path().to_str().unwrap()).await.unwrap();

    let there = read(2, "sftp://web/srv");
    let (there, cancelled) = join!(biased; there, trees.cancel(identity(2)));

    cancelled.unwrap();
    assert_eq!(there.unwrap_err().code, FaultCode::Cancelled);
    assert_eq!(server.visits(), 0);
    // That was only about this one.
    let there = read(3, "sftp://web/srv").await.unwrap();
    assert_eq!(there.folders, ["site"]);
    local.shutdown().await.unwrap();
}

/// A tree that follows a pane goes along with it.
#[tokio::test]
async fn a_tree_goes_from_this_pc_to_a_server_and_back() {
    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("here")).unwrap();
    let server = server(Login::Open);
    server.make_folder("/there");
    server.make_folder("/mnt/nas");
    server.hang_at("/mnt/nas");
    let app = App::new(&server);
    let local = FolderTrees::new(HELPER.into(), Duration::from_secs(8));
    let trees = Trees {
        local: &local,
        remote: Some(&app.trees),
    };
    let read = async |generation, path: &str| {
        let read = trees.read(ReadTreeFolder {
            identity: identity(generation),
            path: path.into(),
        });
        read.await.map(|reply| reply.folders)
    };
    let here = folder.path().to_str().unwrap();

    assert_eq!(read(1, here).await.unwrap(), ["here"]);
    assert!(local.worker_pid("tree").is_some());
    assert_eq!(
        read(2, "sftp://web/").await.unwrap(),
        names(&["mnt", "there"])
    );
    // Nobody needs that program for a folder on a server.
    assert_eq!(local.worker_pid("tree"), None);
    let waits = read(3, "sftp://web/mnt/nas");
    let back = async {
        until(|| count(&server, "opendir /mnt/nas") == 1).await;
        read(4, here).await
    };
    let (waits, back) = join!(waits, back);
    assert_eq!(waits.unwrap_err().code, FaultCode::StaleRequest);
    assert_eq!(back.unwrap(), ["here"]);
    // Nobody waits there any more, so the server is asked another way.
    time_goes_by(Duration::from_secs(6)).await;
    until(|| server.visits() == 2 && server.connections() == 1).await;
    for path in [here, "sftp://web/"] {
        assert_eq!(
            read(4, path).await.unwrap_err().code,
            FaultCode::StaleRequest,
            "{path}"
        );
    }
    trees.close(identity(5)).await.unwrap();
    assert_eq!(local.worker_pid("tree"), None);
    let without = Trees {
        local: &local,
        remote: None,
    };
    let refused = without.read(ReadTreeFolder {
        identity: identity(6),
        path: "sftp://web/".into(),
    });
    assert_eq!(
        refused.await.unwrap_err().code,
        FaultCode::UnsupportedProvider
    );
    local.shutdown().await.unwrap();
}

// ------------------------------------------------------------------- the app

struct App {
    hub: RemoteHub,
    trees: Arc<RemoteTrees>,
    _home: TempDir,
    _data: TempDir,
}

type Read = Result<(Vec<String>, bool), Fault>;

impl App {
    fn new(server: &TestServer) -> Self {
        let home = home(&host("web", server));
        let data = tempfile::tempdir().unwrap();
        let ssh = {
            let home = home.path().to_owned();
            move || Ok(ssh_client::client(&home, HELPER.into()))
        };
        let hub = RemoteHub::new(
            ssh,
            home.path().to_owned(),
            ServerStore::open(data.path()),
            Arc::<MemoryCredentials>::default(),
        );
        Self {
            trees: Arc::new(RemoteTrees::new(hub.clone())),
            hub,
            _home: home,
            _data: data,
        }
    }

    async fn read(&self, generation: u64, path: &str) -> Read {
        let read = self.read_apart(generation, path);
        timeout(SOON, read).await.expect("it ends soon").unwrap()
    }

    /// Without waiting for it.
    fn read_apart(&self, generation: u64, path: &str) -> JoinHandle<Read> {
        let (trees, path) = (self.trees.clone(), path.to_owned());
        tokio::spawn(async move {
            let reply = trees
                .read(ReadTreeFolder {
                    identity: identity(generation),
                    path,
                })
                .await?;
            assert_eq!(reply.identity, identity(generation));
            Ok((reply.folders, reply.capped))
        })
    }
}

fn identity(generation: u64) -> TreeIdentity {
    TreeIdentity {
        tree_id: "tree".into(),
        generation,
    }
}

/// Far enough away that a folder of a few thousand entries takes a while.
fn distant_server() -> TestServer {
    TestServer::start(TestServerOptions {
        latency: Duration::from_millis(100),
        ..Default::default()
    })
}

fn folders(count: usize) -> Vec<Shown> {
    (0..count)
        .map(|n| Shown::new(format!("folder {n}"), FOLDER))
        .collect()
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn count(server: &TestServer, request: &str) -> usize {
    let requests = server.requests();
    requests.iter().filter(|asked| *asked == request).count()
}
