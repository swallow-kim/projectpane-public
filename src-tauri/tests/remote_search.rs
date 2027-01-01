#![cfg(windows)]
//! File name search on servers. With the ssh.exe of Windows and real servers,
//! and without anything of the user's own.

#[path = "support/credentials.rs"]
mod credentials;
#[path = "support/ssh_client.rs"]
mod ssh_client;
#[path = "support/ssh_server.rs"]
mod ssh_server;

use std::{
    collections::HashSet,
    fs,
    sync::Arc,
    time::{Duration, Instant},
};

use credentials::MemoryCredentials;
use projectpane_core::{
    domain::{
        remote::{RemotePath, ServerName},
        *,
    },
    persistence::servers::ServerStore,
    services::{
        NameSearch, Searches,
        remote::{RemoteHub, listing::RemoteListings, search::RemoteSearch},
    },
};
use ssh_client::{HELPER, SOON, home, host, server, until};
use ssh_server::{Login, Shown, TestServer, TestServerOptions};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const FILE: u32 = 0o100_644;
const FOLDER: u32 = 0o040_755;

// ------------------------------------------------------------ what it finds

#[tokio::test]
async fn the_same_names_match_as_on_the_pc() {
    let (folder, server) = (tempfile::tempdir().unwrap(), server(Login::Open));
    for file in [
        "보고서.txt",
        "src/최종 보고서.MD",
        "src/Report-1.log",
        "src/deep/er/REPORT 2.LOG",
        "src/main.rs",
        "node_modules/pkg/report.js",
        "src/Target/report.o",
        "dist/report.css",
        "docs/target",
        "ΟΔΟΣ.txt",
        "İstanbul.txt",
    ] {
        let here = folder.path().join(file);
        fs::create_dir_all(here.parent().unwrap()).unwrap();
        fs::write(here, "abc").unwrap();
        server.write(&format!("/srv/{file}"), "abc");
    }
    let here = NameSearch::new(HELPER.into(), Duration::from_secs(8));
    let app = App::new(&server);
    let exclude = ["node_modules", "target", ".git"];

    let queries = [
        "보고서",
        "REPORT",
        "report*",
        "*.log",
        "*",
        "r?port*",
        "οδος",
        "ΟΔΟΣ",
        "i",
        "dist",
        "없음",
    ];
    for (generation, query) in (1..).zip(queries) {
        let of = |root: &str| request(generation, root, query, &exclude);
        let started = here
            .start(of(folder.path().to_str().unwrap()))
            .await
            .unwrap();
        let on_this_pc = all_here(&here, started).await;
        let there = app.search(of("sftp://web/srv")).await;

        assert_eq!(there.batch.status, SearchStatus::Complete);
        let shown = |items: &[SearchItem], between: char| {
            let items = items.iter();
            let mut shown: Vec<_> = items
                .map(|item| {
                    (
                        item.path.replace(between, "/"),
                        item.kind,
                        item.size_bytes.filter(|_| item.kind == EntryKind::File),
                    )
                })
                .collect();
            shown.sort_by(|one, other| one.0.cmp(&other.0));
            shown
        };
        assert_eq!(
            shown(&there.items, '/'),
            shown(&on_this_pc, '\\'),
            "{query}"
        );
        if query == "*" {
            // Nothing of the two folders, but the file with such a name.
            assert_eq!(there.items.len(), 14);
            assert!(paths(&there.items).contains(&"docs/target"));
        }
    }
    here.shutdown().await.unwrap();
}

/// The server tells them in the order of their bytes.
#[tokio::test]
async fn what_is_in_a_folder_comes_in_the_order_of_names() {
    let server = server(Login::Open);
    for file in ["Note 9", "Part 10/note", "a note", "note 10", "part 9/note"] {
        server.write(&format!("/srv/{file}"), "");
    }
    let app = App::new(&server);

    let found = app.search(request(1, "sftp://web/srv", "note", &[])).await;

    let shown: Vec<_> = found.items.iter().map(|item| &*item.path).collect();
    assert_eq!(
        shown,
        ["a note", "Note 9", "note 10", "part 9/note", "Part 10/note"]
    );
}

#[tokio::test]
async fn near_folders_come_first() {
    let server = TestServer::start(TestServerOptions {
        latency: Duration::from_millis(20),
        ..Default::default()
    });
    for file in [
        "z/note",
        "b/note",
        "b/a/note",
        "a/c/note",
        "a/c/d/note",
        "note",
    ] {
        server.write(&format!("/srv/{file}"), "");
    }
    // Its names come last.
    fill(
        &server,
        "/srv/slow",
        (0..1_000)
            .map(|n| Shown::new(format!("note {n}"), FILE))
            .collect(),
    );
    server.write("/srv/slow/in/note", "");
    let app = App::new(&server);

    let found = app.search(request(1, "sftp://web/srv", "note", &[])).await;

    let depths: Vec<_> = found
        .items
        .iter()
        .map(|item| item.path.matches('/').count())
        .collect();
    assert!(depths.is_sorted(), "{depths:?}");
    assert_eq!(found.items.len(), 1_007);
    let first: Vec<_> = found.items[..3].iter().map(|item| &*item.path).collect();
    assert_eq!(first, ["note", "b/note", "slow/note 0"]);
}

#[tokio::test]
async fn limits_are_50000_entries_and_2000_results() {
    let server = server(Login::Open);
    for folder in 0..60 {
        fill(&server, &format!("/many/{folder:02}"), files(1_000));
    }
    fill(&server, "/just", files(MAX_SEARCH_VISITED));
    let app = App::new(&server);

    let all = app
        .search(request(1, "sftp://web/many", "file 950", &[]))
        .await;
    assert_eq!(all.batch.status, SearchStatus::Capped);
    assert_eq!(all.batch.cap_reason, Some(SearchCapReason::VisitedLimit));
    assert_eq!(all.batch.visited, MAX_SEARCH_VISITED);
    // 60 folders, and then the files of 49 and 940 of one more.
    assert_eq!(all.items.len(), 49);

    let some = app.search(request(2, "sftp://web/many", "file", &[])).await;
    assert_eq!(some.batch.cap_reason, Some(SearchCapReason::ResultLimit));
    assert_eq!(
        (some.items.len(), some.batch.total),
        (MAX_SEARCH_RESULTS, MAX_SEARCH_RESULTS)
    );

    let just = app
        .search(request(3, "sftp://web/just", "nothing", &[]))
        .await;
    assert_eq!(just.batch.status, SearchStatus::Complete);
    assert_eq!(just.batch.visited, MAX_SEARCH_VISITED);
}

/// Nobody would look at the rest.
#[tokio::test]
async fn a_folder_with_more_names_than_are_looked_at_is_not_read_to_its_end() {
    let server = server(Login::Open);
    fill(&server, "/many", files(MAX_SEARCH_VISITED + 20_000));
    let app = App::new(&server);

    let found = app
        .search(request(1, "sftp://web/many", "nothing", &[]))
        .await;

    assert_eq!(found.batch.cap_reason, Some(SearchCapReason::VisitedLimit));
    assert_eq!(found.batch.visited, MAX_SEARCH_VISITED);
    let requests = server.requests();
    let asked = requests.iter().filter(|asked| *asked == "readdir /many");
    // Each answer has 100 names.
    let asked = asked.count();
    assert!(asked < MAX_SEARCH_VISITED / 100 + 20, "{asked}");
}

#[tokio::test]
async fn links_to_folders_are_reported_but_not_entered() {
    let server = server(Login::Open);
    server.write("/srv/real/notes.txt", "");
    server.link("/srv/notes-link", "/srv/real");
    server.link("/srv/real/notes-up", "/srv");
    let app = App::new(&server);

    let found = app.search(request(1, "sftp://web/srv", "notes", &[])).await;

    let mut shown: Vec<_> = found
        .items
        .iter()
        .map(|item| (&*item.path, item.kind))
        .collect();
    shown.sort_by_key(|(path, _)| *path);
    assert_eq!(
        shown,
        [
            ("notes-link", EntryKind::Link),
            ("real/notes-up", EntryKind::Link),
            ("real/notes.txt", EntryKind::File),
        ]
    );
    assert_eq!(found.batch.skipped_directories, 0);
}

#[tokio::test]
async fn an_unreadable_folder_is_counted_and_skipped() {
    let server = server(Login::Open);
    server.write("/srv/a/note", "");
    server.write("/srv/closed/note", "");
    server.change("/srv/closed", |folder| {
        (folder.mode, folder.uid) = (0o040_700, 1_001)
    });
    server.write("/srv/d/note", "");
    // Nobody can tell where that is.
    let nowhere = Shown::new(b"\xFF".as_slice(), FOLDER);
    fill(&server, "/srv/e", vec![nowhere]);
    let app = App::new(&server);

    let found = app.search(request(1, "sftp://web/srv", "note", &[])).await;

    assert_eq!(paths(&found.items), ["a/note", "d/note"]);
    assert_eq!(found.batch.status, SearchStatus::Complete);
    assert_eq!(found.batch.skipped_directories, 2);
}

/// Nobody can open it by its path.
#[tokio::test]
async fn what_has_no_path_is_told_without_what_it_is() {
    let server = server(Login::Open);
    let names = [b"note \xB0\xA1".as_slice(), b"note".as_slice()];
    let names = names.map(|name| Shown::new(name, FILE));
    fill(&server, "/srv/a", names.into());
    let app = App::new(&server);

    let found = app.search(request(1, "sftp://web/srv", "note", &[])).await;

    let [plain, locked] = &found.items[..] else {
        panic!("{:?}", found.items);
    };
    assert_eq!((&*plain.path, plain.kind), ("a/note", EntryKind::File));
    assert_eq!((locked.kind, locked.size_bytes), (EntryKind::Unknown, None));
    // The folder that it is in can be told from that.
    assert_eq!(locked.path, format!("a/{}", locked.name));
}

/// What no path can hold is shown by other letters, and there can be a file that
/// has those in its name.
#[tokio::test]
async fn what_is_found_has_the_id_that_a_list_of_its_folder_gives_it() {
    let server = server(Login::Open);
    let files = [
        b"a\nb".as_slice(),
        br"a\x0Ab",
        b"\xB0\xA1 a",
        "가a".as_bytes(),
    ];
    let mut inside: Vec<_> = files.map(|name| Shown::new(name, FILE)).into();
    inside.push(Shown::new("a folder", FOLDER));
    inside.push(Shown::link("a link", None));
    fill(&server, "/srv/in", inside);
    let app = App::new(&server);

    let found = app.search(request(1, "sftp://web/srv", "a", &[])).await;

    let found = found.items.into_iter();
    let found: HashSet<_> = found.map(|item| (item.name, item.entry_id)).collect();
    let listed = app.list("sftp://web/srv/in").await.into_iter();
    let listed: HashSet<_> = listed.map(|entry| (entry.name, Some(entry.id))).collect();
    assert_eq!(found, listed);
    let look_alike = found.iter().filter(|(name, _)| name == r"a\x0Ab");
    assert_eq!((found.len(), look_alike.count()), (6, 2));
}

/// What Linux makes up there has no end, and some of it waits for something.
#[tokio::test]
async fn searching_the_server_root_skips_proc_sys_dev() {
    let server = server(Login::Open);
    server.link("/proc/self", "1");
    server.write("/proc/1/note", "");
    server.write("/sys/kernel/note", "");
    let devices = vec![Shown::new("null", 0o020_666), Shown::new("note", FILE)];
    fill(&server, "/dev", devices);
    server.write("/srv/proc/note", "");
    let app = App::new(&server);

    let found = app.search(request(1, "sftp://web/", "note", &[])).await;
    assert_eq!(paths(&found.items), ["srv/proc/note"]);
    assert_eq!(found.batch.skipped_directories, 0);
    // They are folders like any other when somebody searches one of them.
    let found = app.search(request(2, "sftp://web/proc", "note", &[])).await;
    assert_eq!(paths(&found.items), ["1/note"]);
    // And they are found by their names.
    let found = app.search(request(3, "sftp://web/", "sys", &[])).await;
    assert_eq!(paths(&found.items), ["sys"]);
}

#[tokio::test]
async fn folders_that_are_only_called_like_those_are_searched() {
    let server = server(Login::Open);
    for folder in ["proc", "sys", "dev"] {
        server.write(&format!("/{folder}/note"), "");
    }
    let app = App::new(&server);

    let found = app.search(request(1, "sftp://web/", "note", &[])).await;

    assert_eq!(paths(&found.items), ["dev/note", "proc/note", "sys/note"]);
}

// ---------------------------------------------------------------- how it ends

#[tokio::test]
async fn a_new_query_stops_the_old_requests() {
    let server = distant_server();
    show_many(&server);
    server.write("/few/note", "");
    let app = App::new(&server);

    let first = app
        .start(request(1, "sftp://web/many", "file", &[]))
        .await
        .unwrap();
    assert_eq!(first.batch.status, SearchStatus::Running);
    until(|| opened(&server, "/many/") > 0).await;
    let second = app.search(request(2, "sftp://web/few", "note", &[])).await;

    assert_eq!(paths(&second.items), ["note"]);
    let asked = opened(&server, "/many/");
    assert!(asked < 200, "{asked}");
    sleep(Duration::from_millis(500)).await;
    assert!(opened(&server, "/many/") <= asked + 32);
    assert_eq!(app.read(1, 0).unwrap_err().code, FaultCode::StaleRequest);
    // Sent before the second one.
    let late = app.start(request(2, "sftp://web/few", "note", &[])).await;
    assert_eq!(late.unwrap_err().code, FaultCode::StaleRequest);
    assert!(app.read(2, 0).is_ok());
}

#[tokio::test]
async fn a_search_that_is_given_up_keeps_what_it_has_found() {
    let server = distant_server();
    show_many(&server);
    let app = App::new(&server);
    app.start(request(1, "sftp://web/many", "file", &[]))
        .await
        .unwrap();
    let counts = loop {
        let batch = app.read(1, 0).unwrap();
        if batch.visited > 500 {
            break batch;
        }
        sleep(Duration::from_millis(5)).await;
    };

    app.remote.cancel(&identity(1));

    let asked = opened(&server, "/many/");
    let batch = app.read(1, 0).unwrap();
    assert_eq!(batch.status, SearchStatus::Cancelled);
    assert!(batch.visited >= counts.visited && batch.total >= counts.total);
    sleep(Duration::from_millis(500)).await;
    assert!(opened(&server, "/many/") <= asked + 32);
}

#[tokio::test]
async fn a_root_that_cannot_be_read_fails_the_start() {
    let server = server(Login::Password("right"));
    server.write("/srv/notes.txt", "");
    let app = App::new(&server);

    let start = app.start(request(1, "sftp://web/srv", "note", &[])).await;
    assert_eq!(start.unwrap_err().code, FaultCode::LoginNeeded);
    assert!(app.hub.prompts().is_empty());

    for (generation, (root, code)) in (2..).zip([
        ("sftp:///srv", FaultCode::InvalidPath),
        ("sftp://other/srv", FaultCode::NotFound),
    ]) {
        let start = app.start(request(generation, root, "note", &[])).await;
        assert_eq!(start.unwrap_err().code, code, "{root}");
    }
    let refused = app.start(request(9, "sftp://web/srv", "", &[])).await;
    assert_eq!(refused.unwrap_err().code, FaultCode::InvalidRequest);
}

/// It would seem as if nothing was there.
#[tokio::test]
async fn a_root_whose_names_are_not_told_is_no_empty_folder() {
    let server = server(Login::Open);
    server.write("/srv/note", "");
    server.leave_out_names(1, true);
    let app = App::new(&server);

    let found = app.search(request(1, "sftp://web/srv", "note", &[])).await;

    assert_eq!(found.batch.status, SearchStatus::Error);
    assert_eq!(found.batch.fault, Some(FaultCode::IoError));
}

#[tokio::test]
async fn a_search_whose_server_goes_away_says_so() {
    let server = distant_server();
    show_many(&server);
    let app = App::new(&server);
    app.start(request(1, "sftp://web/many", "file", &[]))
        .await
        .unwrap();
    until(|| opened(&server, "/many/") > 0).await;

    server.go_away();

    let end = app.end(1).await;
    assert_eq!(end.batch.status, SearchStatus::Error);
    assert_eq!(end.batch.fault, Some(FaultCode::RemoteDisconnected));
    // What it had found by then stays.
    assert_eq!(end.items.len(), end.batch.total);
}

// ---------------------------------------------------- beside everything else

#[tokio::test]
async fn fifty_thousand_entries_take_under_ten_seconds_at_30ms() {
    let server = TestServer::start(TestServerOptions {
        latency: Duration::from_millis(30),
        ..Default::default()
    });
    for top in 0..50 {
        for folder in 0..20 {
            fill(&server, &format!("/many/{top:02}/{folder:02}"), files(48));
        }
    }
    let app = App::new(&server);
    app.connect().await;
    let began = Instant::now();

    let found = app
        .search(request(1, "sftp://web/many", "file 47", &[]))
        .await;

    assert_eq!(found.batch.status, SearchStatus::Complete);
    assert_eq!(found.batch.visited, 50 + 50 * 20 + 50 * 20 * 48);
    assert_eq!(found.items.len(), 1_000);
    let took = began.elapsed();
    assert!(took < Duration::from_secs(10), "{took:?}");
}

/// Panes go on over their own connection meanwhile.
#[tokio::test]
async fn a_search_has_another_connection_than_the_panes() {
    let server = distant_server();
    show_many(&server);
    let app = App::new(&server);
    app.connect().await;

    app.start(request(1, "sftp://web/many", "file", &[]))
        .await
        .unwrap();

    assert_eq!(server.visits(), 2);
}

#[tokio::test]
async fn a_search_on_this_pc_ends_the_one_on_a_server_and_the_other_way_round() {
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("note"), "").unwrap();
    let server = server(Login::Open);
    server.write("/srv/note", "");
    let app = App::new(&server);
    let local = NameSearch::new(HELPER.into(), Duration::from_secs(8));
    let searches = Searches {
        local: &local,
        remote: Some(&app.remote),
    };
    let here = folder.path().to_str().unwrap();

    for (generation, root) in (1..).zip([here, "sftp://web/srv", here]) {
        searches
            .start(request(generation, root, "note", &[]))
            .await
            .unwrap();
        for before in 1..generation {
            let late = searches
                .read(ReadNameSearch {
                    identity: identity(before),
                    offset: 0,
                })
                .await;
            assert_eq!(
                late.unwrap_err().code,
                FaultCode::StaleRequest,
                "{before} {generation}"
            );
        }
        assert!(
            searches
                .read(ReadNameSearch {
                    identity: identity(generation),
                    offset: 0
                })
                .await
                .is_ok()
        );
    }
    local.shutdown().await.unwrap();
}

// ------------------------------------------------------------------- the app

struct App {
    hub: RemoteHub,
    remote: RemoteSearch,
    _home: TempDir,
    _data: TempDir,
}

/// A search that has ended: its last reply, and everything that it has found.
struct Ended {
    batch: SearchBatch,
    items: Vec<SearchItem>,
}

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
            remote: RemoteSearch::new(hub.clone()),
            hub,
            _home: home,
            _data: data,
        }
    }

    /// As when a pane shows one of its folders.
    async fn connect(&self) {
        let name = ServerName::parse("web").unwrap();
        self.hub.browse(&name).await.unwrap();
    }

    async fn start(&self, request: StartNameSearch) -> Result<SearchReply, Fault> {
        let identity = request.identity.clone();
        let reply = timeout(SOON, self.remote.start(request))
            .await
            .expect("it starts soon")?;
        assert_eq!(reply.identity, identity);
        Ok(reply)
    }

    async fn search(&self, request: StartNameSearch) -> Ended {
        let generation = request.identity.generation;
        self.start(request).await.unwrap();
        self.end(generation).await
    }

    fn read(&self, generation: u64, offset: usize) -> Result<SearchBatch, Fault> {
        let request = ReadNameSearch {
            identity: identity(generation),
            offset,
        };
        self.remote.read(request).map(|reply| reply.batch)
    }

    /// A folder as a pane shows it.
    async fn list(&self, folder: &str) -> Vec<Entry> {
        let listings = RemoteListings::new(self.hub.clone());
        let identity = Identity {
            pane: 0,
            tab_id: "tab".into(),
            request_id: "request".into(),
            generation: 1,
        };
        let folder = RemotePath::parse(folder).unwrap().unwrap();
        let view = ListingView::default();
        let start = listings.start(identity.clone(), folder, view, false);
        let mut batch = start.await.unwrap().batch;
        while !batch.complete {
            batch = listings.read(identity.clone(), None).await.unwrap().batch;
        }
        let page = listings.read(identity, Some(0)).await.unwrap().batch;
        assert_eq!(page.entries.len(), page.total);
        page.entries
    }

    /// Reads what is found until nothing more comes.
    async fn end(&self, generation: u64) -> Ended {
        let began = Instant::now();
        let mut items = Vec::new();
        loop {
            let batch = self.read(generation, items.len()).unwrap();
            assert_eq!(batch.offset, items.len());
            items.extend(batch.items.iter().cloned());
            if batch.status != SearchStatus::Running && items.len() == batch.total {
                return Ended { batch, items };
            }
            assert!(began.elapsed() < SOON, "{batch:?}");
            sleep(Duration::from_millis(5)).await;
        }
    }
}

/// The same for one on this PC.
async fn all_here(search: &NameSearch, started: SearchReply) -> Vec<SearchItem> {
    let SearchReply {
        identity,
        mut batch,
    } = started;
    let mut items = Vec::new();
    loop {
        items.append(&mut batch.items);
        if batch.status != SearchStatus::Running && items.len() == batch.total {
            return items;
        }
        sleep(Duration::from_millis(5)).await;
        let request = ReadNameSearch {
            identity: identity.clone(),
            offset: items.len(),
        };
        batch = search.read(request).await.unwrap().batch;
    }
}

fn identity(generation: u64) -> SearchIdentity {
    SearchIdentity {
        search_id: "search".into(),
        generation,
    }
}

fn request(generation: u64, root: &str, query: &str, exclude: &[&str]) -> StartNameSearch {
    StartNameSearch {
        identity: identity(generation),
        root: root.into(),
        query: query.into(),
        exclude: exclude.iter().map(|name| (*name).to_owned()).collect(),
    }
}

/// Far enough away that many folders take a while.
fn distant_server() -> TestServer {
    TestServer::start(TestServerOptions {
        latency: Duration::from_millis(100),
        ..Default::default()
    })
}

fn files(count: usize) -> Vec<Shown> {
    (0..count)
        .map(|n| Shown::new(format!("file {n}"), FILE))
        .collect()
}

/// Makes a folder that tells these names.
fn fill(server: &TestServer, folder: &str, names: Vec<Shown>) {
    server.make_folder(folder);
    server.show(folder, names);
}

/// A tree that takes a while to search.
fn show_many(server: &TestServer) {
    for folder in 0..500 {
        fill(server, &format!("/many/{folder}"), files(10));
    }
}

fn paths(items: &[SearchItem]) -> Vec<&str> {
    let mut paths: Vec<_> = items.iter().map(|item| &*item.path).collect();
    paths.sort();
    paths
}

/// How many folders whose paths begin like this were opened.
fn opened(server: &TestServer, prefix: &str) -> usize {
    let asked = format!("opendir {prefix}");
    let requests = server.requests();
    requests
        .iter()
        .filter(|request| request.starts_with(&asked))
        .count()
}
