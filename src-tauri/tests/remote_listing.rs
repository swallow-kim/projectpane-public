#![cfg(windows)]
//! Folders on servers in the same list as folders on this PC. With the ssh.exe
//! of Windows and real servers, and without anything of the user's own.

#[path = "support/credentials.rs"]
mod credentials;
#[path = "support/ssh_client.rs"]
mod ssh_client;
#[path = "support/ssh_server.rs"]
mod ssh_server;

use std::{collections::HashSet, fs, path::Path, sync::Arc, time::Duration};

use credentials::MemoryCredentials;
use projectpane_core::{
    domain::{remote::RemotePath, *},
    persistence::servers::ServerStore,
    platform::worker::Listing,
    services::{
        Broker, Listings,
        remote::{RemoteHub, listing::RemoteListings},
    },
};
use ssh_client::{HELPER, SOON, home, host, server, time_goes_by, until};
use ssh_server::{Login, Shown, TestServer, TestServerOptions};
use tempfile::TempDir;
use tokio::{
    task::JoinHandle,
    time::{sleep, timeout},
};

const FILE: u32 = 0o100_644;
const FOLDER: u32 = 0o040_755;

// ------------------------------------------------------------ the same list

#[tokio::test]
async fn ten_thousand_entries_sort_like_local_ones() {
    let (folder, server) = (tempfile::tempdir().unwrap(), server(Login::Open));
    for n in 0..10_000_usize {
        let name = match n % 5 {
            0 => format!("file {n}.txt"),
            1 => format!("File-{n}.LOG"),
            2 => format!("가나다 {n}"),
            3 => format!("{n:06}"),
            _ => format!("사진 {n}.jpg"),
        };
        let (here, there) = (folder.path().join(&name), format!("/{name}"));
        if n % 50 == 0 {
            fs::create_dir(here).unwrap();
            server.make_folder(&there);
        } else {
            let data = &[b'x'; 40][..n % 40];
            fs::write(here, data).unwrap();
            server.write(&there, data);
        }
    }
    let app = App::new(&server);

    let views = [
        view(SortColumn::Name, SortDirection::Asc, true, ""),
        view(SortColumn::Name, SortDirection::Desc, false, ""),
        view(SortColumn::Size, SortDirection::Asc, true, ""),
        view(SortColumn::Name, SortDirection::Asc, true, "LOG"),
        view(SortColumn::Size, SortDirection::Desc, false, "사진"),
    ];
    for (generation, view) in (1..).zip(views) {
        let there = app.list(generation, "sftp://web/", view.clone()).await;
        let here = list_on_this_pc(folder.path(), view.clone());
        let compared = |rows: Vec<Entry>| -> Vec<_> {
            let rows = rows.into_iter();
            rows.map(|row| (row.name, row.kind, row.size_bytes))
                .collect()
        };
        assert!(!here.is_empty());
        assert!(compared(there) == compared(here), "{view:?}");
    }
}

#[tokio::test]
async fn an_entry_has_its_permissions_time_and_size() {
    let server = server(Login::Open);
    server.write("/notes.txt", "hello");
    server.change("/notes.txt", |file| file.time = 1_700_000_001);
    server.show("/", vec![Shown::new("run.sh", 0o104_750)]);
    let app = App::new(&server);

    let rows = app.list(1, "sftp://web/", ListingView::default()).await;

    let [notes, run] = &rows[..] else {
        panic!("{rows:?}")
    };
    assert_eq!((&*notes.name, notes.size_bytes), ("notes.txt", Some(5)));
    assert_eq!(notes.modified_at_ms, Some(1_700_000_001_000));
    let remote = run.remote.unwrap();
    assert_eq!(
        (remote.mode, remote.link, remote.locked),
        (0o4750, false, false)
    );
}

#[tokio::test]
async fn the_type_column_sorts_by_permissions() {
    let server = server(Login::Open);
    server.show(
        "/",
        vec![
            Shown::new("b 10", 0o100_644),
            Shown::new("b 9", 0o100_644),
            Shown::new("a", 0o100_755),
            Shown::new("c", 0o100_600),
        ],
    );
    let app = App::new(&server);

    let by_type = view(SortColumn::Type, SortDirection::Asc, true, "");
    let rows = app.list(1, "sftp://web/", by_type).await;

    assert_eq!(names(&rows), ["c", "b 9", "b 10", "a"]);
}

#[tokio::test]
async fn an_entry_is_found_by_its_first_letters_and_by_its_id() {
    let server = server(Login::Open);
    server.show("/", files(200));
    let app = App::new(&server);
    let id = identity(0, 1);
    app.start(&id, "sftp://web/").await.unwrap();
    app.rows(&id).await;

    let found = app.listings.find(id.clone(), "FILE 15".into(), None).await;
    let found = found.unwrap();
    assert_eq!(found.index, Some(15));
    let after = app
        .listings
        .find(id.clone(), "file 15".into(), Some(15))
        .await;
    assert_eq!(after.unwrap().index, Some(150));

    let located = app.listings.locate(id, found.entry_id.unwrap()).await;
    assert_eq!(located.unwrap().index, Some(15));
}

#[test]
fn a_local_listing_has_no_remote_field() {
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("a.txt"), "abc").unwrap();

    let rows = list_on_this_pc(folder.path(), ListingView::default());

    let json = serde_json::to_value(&rows[0]).unwrap();
    let mut keys: Vec<_> = json.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["id", "kind", "modifiedAtMs", "name", "sizeBytes"]);
}

#[tokio::test]
async fn a_small_folder_takes_one_question_for_its_names() {
    let server = distant_server();
    server.show("/", files(50));
    let app = App::new(&server);
    let id = identity(0, 1);

    app.start(&id, "sftp://web/").await.unwrap();

    // They are asked for eight times at once, and nothing is asked after that.
    app.end(&id).await.unwrap();
    assert_eq!(count(&server, "readdir /"), 8);
}

// ------------------------------------------------------- while it is read

#[tokio::test]
async fn first_rows_arrive_before_the_end() {
    let server = distant_server();
    server.show("/", files(3_000));
    let app = App::new(&server);
    let id = identity(0, 1);

    let first = app.start(&id, "sftp://web/").await.unwrap().batch;

    assert!(!first.complete && first.total < 3_000);
    assert_eq!(first.entries.len(), DISPLAY_PAGE_SIZE);
    let rows = app.rows(&id).await;
    assert_eq!(rows.len(), 3_000);
    assert_eq!(names(&rows[..3]), ["file 0", "file 1", "file 2"]);
}

#[tokio::test]
async fn the_view_can_change_while_rows_arrive() {
    let server = distant_server();
    server.show("/", files(3_000));
    let app = App::new(&server);
    let id = identity(0, 1);
    assert!(!app.start(&id, "sftp://web/").await.unwrap().batch.complete);

    let nines = view(SortColumn::Name, SortDirection::Desc, true, "99");
    let changed = app.listings.set_view(id.clone(), nines).await.unwrap();

    assert!(!changed.batch.complete);
    let rows = app.rows(&id).await;
    // 99, 199 … 2999 and 990 … 999, 1990 … 1999, 2990 … 2999, each once.
    assert_eq!(rows.len(), 30 + 3 * 9);
    assert_eq!(names(&rows[..2]), ["file 2999", "file 2998"]);
}

#[tokio::test]
async fn more_than_100000_entries_are_capped() {
    let server = server(Login::Open);
    server.show("/", files(MAX_ENTRIES + 5_000));
    let app = App::new(&server);
    let id = identity(0, 1);
    app.start(&id, "sftp://web/").await.unwrap();

    let batch = app.end(&id).await.unwrap();

    assert_eq!((batch.total, batch.capped), (MAX_ENTRIES, true));
    assert_eq!(batch.cap_reason.as_deref(), Some("entry_limit"));
    until(|| is_closed(&server)).await;
    let asked = count(&server, "readdir /");
    assert!(asked < 1_050, "{asked}");
}

#[tokio::test]
async fn closing_the_tab_stops_the_requests() {
    let server = distant_server();
    server.show("/", files(50_000));
    let app = App::new(&server);
    let id = identity(0, 1);
    assert!(!app.start(&id, "sftp://web/").await.unwrap().batch.complete);

    app.listings.cancel(&id);

    until(|| is_closed(&server)).await;
    let asked = server.requests().len();
    sleep(Duration::from_millis(500)).await;
    assert_eq!(server.requests().len(), asked);
    let late = app.listings.read(id, Some(0)).await;
    assert_eq!(late.unwrap_err().code, FaultCode::StaleRequest);
}

#[tokio::test]
async fn closing_the_tab_ends_a_start_that_waits_for_the_server() {
    let server = server(Login::Open);
    let app = App::new(&server);
    let id = identity(0, 1);
    app.start(&id, "sftp://web/").await.unwrap();
    server.stall();

    let next = identity(0, 2);
    let waiting = app.start_apart(&next, "sftp://web/");
    until(|| count(&server, "opendir /") == 2).await;
    app.listings.cancel(&next);

    let ended = timeout(Duration::from_secs(5), waiting).await;
    let ended = ended.expect("at once").unwrap();
    assert_eq!(ended.unwrap_err().code, FaultCode::Cancelled);
}

#[tokio::test]
async fn a_folder_that_hangs_and_is_given_up_holds_up_nothing() {
    let server = server(Login::Open);
    server.show("/docs", files(3));
    server.hang_at("/nas");
    let app = App::new(&server);
    let hanging = identity(0, 1);
    let opening = app.start_apart(&hanging, "sftp://web/nas");
    until(|| count(&server, "opendir /nas") == 1).await;

    app.listings.cancel(&hanging);

    assert!(opening.await.unwrap().is_err());
    app.next_folder_opens_soon(&server).await;
}

#[tokio::test]
async fn a_folder_that_gets_stuck_and_is_given_up_holds_up_nothing() {
    let server = distant_server();
    server.show("/", files(50_000));
    server.show("/docs", files(3));
    let app = App::new(&server);
    let id = identity(0, 1);
    assert!(!app.start(&id, "sftp://web/").await.unwrap().batch.complete);
    server.stall();

    app.listings.cancel(&id);

    app.next_folder_opens_soon(&server).await;
}

#[tokio::test]
async fn a_folder_that_was_given_up_before_it_began_is_not_read() {
    let server = server(Login::Open);
    let app = App::new(&server);
    let (old, given_up, new) = (identity(0, 2), identity(0, 3), identity(0, 4));

    // Something else in the pane can still be ending, and the start waits for it.
    app.listings.cancel(&given_up);

    let late = app.start(&given_up, "sftp://web/").await;
    assert_eq!(late.unwrap_err().code, FaultCode::StaleRequest);
    assert_eq!(server.visits(), 0);
    app.start(&new, "sftp://web/").await.unwrap();
    app.listings.cancel(&old);
    app.listings.cancel(&given_up);
    app.listings.cancel(&identity(9, 9));
    assert!(!app.is_stale(&new).await);
}

// --------------------------------------------------- one listing per pane

#[tokio::test]
async fn a_newer_listing_replaces_the_one_before_it() {
    let server = distant_server();
    server.make_folder("/sub");
    server.show("/", files(50_000));
    let app = App::new(&server);
    let (old, new) = (identity(0, 5), identity(0, 6));
    app.start(&old, "sftp://web/").await.unwrap();

    assert!(app.start(&new, "sftp://web/sub").await.is_ok());

    until(|| is_closed(&server)).await;
    let stale = |reply: Result<Reply, Fault>| {
        assert_eq!(reply.unwrap_err().code, FaultCode::StaleRequest);
    };
    stale(app.listings.read(old.clone(), None).await);
    // A late cancel of the old one leaves the new one alone.
    app.listings.cancel(&old);
    assert!(app.listings.read(new, None).await.is_ok());
    stale(app.start(&identity(0, 6), "sftp://web/").await);
    // Every pane counts for itself.
    assert!(app.start(&identity(1, 1), "sftp://web/sub").await.is_ok());
}

#[tokio::test]
async fn switching_a_pane_between_local_and_server_ends_the_other_listing() {
    let (folder, server) = (tempfile::tempdir().unwrap(), distant_server());
    server.show("/", files(50_000));
    let app = App::new(&server);
    let broker = Broker::new(HELPER.into(), SOON);
    let panes = Listings {
        broker: &broker,
        remote: Some(&app.listings),
    };
    let here = folder.path().to_str().unwrap();
    let start = async |id: &Identity, path: &str| {
        let view = ListingView::default();
        let reply = panes.start(id.clone(), path.into(), view, false, false);
        let reply = reply.await;
        reply.unwrap();
    };
    let ended = async |id: &Identity| {
        let late = panes.read(id.clone(), Some(0)).await;
        late.is_err_and(|fault| fault.code == FaultCode::StaleRequest)
    };
    let (pc, web, pc_again) = (identity(0, 1), identity(0, 2), identity(0, 3));
    let beside = identity(1, 1);
    start(&beside, here).await;

    start(&pc, here).await;
    start(&web, "sftp://web/").await;
    assert!(ended(&pc).await && !ended(&web).await);

    start(&pc_again, here).await;
    assert!(ended(&web).await && !ended(&pc_again).await);
    until(|| is_closed(&server)).await;
    assert!(!ended(&beside).await);
}

// ------------------------------------------------- reading a folder again

#[tokio::test]
async fn a_folder_that_cannot_be_read_again_stays_as_it_was() {
    let server = server(Login::Open);
    server.show("/", files(200));
    let app = App::new(&server);
    let (old, new) = (identity(0, 1), identity(0, 2));
    app.start(&old, "sftp://web/").await.unwrap();
    assert_eq!(app.rows(&old).await.len(), 200);
    server.rotate_host_key();
    server.drop_connections();

    let again = app.start(&new, "sftp://web/").await;

    assert_eq!(again.unwrap_err().code, FaultCode::HostKeyChanged);
    assert!(app.is_stale(&new).await);
    assert_eq!(app.rows(&old).await.len(), 200);
    let downwards = view(SortColumn::Name, SortDirection::Desc, true, "9");
    let sorted = app.listings.set_view(old.clone(), downwards).await;
    assert_eq!(sorted.unwrap().batch.entries[0].name, "file 199");

    // A pane that goes somewhere else does not come back to it.
    let other = app.start(&identity(0, 3), "sftp://web/other").await;
    assert_eq!(other.unwrap_err().code, FaultCode::HostKeyChanged);
    assert!(app.is_stale(&old).await);
}

#[tokio::test]
async fn the_list_before_stays_until_the_new_one_is_complete() {
    let server = distant_server();
    let app = App::new(&server);
    server.show("/", files(500));
    app.list(1, "sftp://web/", ListingView::default()).await;
    server.show("/", files(20_000));

    let (old, new) = (identity(0, 1), identity(0, 2));
    assert!(!app.start(&new, "sftp://web/").await.unwrap().batch.complete);
    assert_eq!(app.rows(&old).await.len(), 500);
    assert!(!app.is_stale(&new).await);

    assert_eq!(app.end(&new).await.unwrap().total, 20_000);
    assert!(app.is_stale(&old).await);
    assert!(!app.is_stale(&new).await);
}

#[tokio::test]
async fn a_reading_that_breaks_off_leaves_the_list_before() {
    let server = distant_server();
    let app = App::new(&server);
    server.show("/", files(500));
    app.list(1, "sftp://web/", ListingView::default()).await;
    server.show("/", files(50_000));
    let (old, new) = (identity(0, 1), identity(0, 2));
    app.start(&new, "sftp://web/").await.unwrap();

    server.drop_connections();

    let fault = app.end(&new).await.unwrap_err();
    assert_eq!(fault.code, FaultCode::RemoteDisconnected);
    assert_eq!(app.rows(&old).await.len(), 500);
}

#[tokio::test]
async fn a_reading_that_is_given_up_leaves_the_list_before() {
    let server = distant_server();
    let app = App::new(&server);
    server.show("/", files(500));
    app.list(1, "sftp://web/", ListingView::default()).await;
    server.show("/", files(50_000));
    let old = identity(0, 1);
    for generation in 2..4 {
        let new = identity(0, generation);
        app.start(&new, "sftp://web/").await.unwrap();
        app.listings.cancel(&new);
        assert!(app.is_stale(&new).await);
        assert_eq!(app.rows(&old).await.len(), 500);
    }
    // Also when nobody says that the one between was given up.
    app.start(&identity(0, 4), "sftp://web/").await.unwrap();
    app.start(&identity(0, 5), "sftp://web/").await.unwrap();
    assert_eq!(app.rows(&old).await.len(), 500);

    app.listings.cancel(&old);
    assert!(app.is_stale(&old).await);
}

#[tokio::test]
async fn a_connection_that_failed_is_tried_again_only_for_the_person() {
    let server = server(Login::Password("right"));
    let app = App::new(&server);
    let folder = path("sftp://web/");
    // The first time somebody has to find out.
    for (generation, again, visits) in [(1, false, 1), (2, false, 1), (3, true, 2), (4, false, 2)] {
        let (id, view) = (identity(0, generation), ListingView::default());
        let refused = app.listings.start(id, folder.clone(), view, again).await;
        assert_eq!(refused.unwrap_err().code, FaultCode::LoginNeeded);
        assert_eq!(server.visits(), visits);
    }
}

// ------------------------------------------------------- links to somewhere

#[tokio::test]
async fn a_link_to_a_folder_is_enterable() {
    let server = server(Login::Open);
    server.show(
        "/",
        vec![
            Shown::link("docs", Some(0o040_750)),
            Shown::link("notes", Some(0o100_640)),
            Shown::link("gone", None),
        ],
    );
    server.show("/docs", vec![Shown::new("inside.txt", FILE)]);
    let app = App::new(&server);
    let id = identity(0, 1);
    app.start(&id, "sftp://web/").await.unwrap();

    let rows = app.rows(&id).await;

    let shown: Vec<_> = rows
        .iter()
        .map(|row| (&*row.name, row.kind, row.remote.unwrap().link))
        .collect();
    assert_eq!(
        shown,
        [
            ("docs", EntryKind::Folder, true),
            ("gone", EntryKind::Link, true),
            ("notes", EntryKind::File, true),
        ]
    );
    // What it leads to, as with the permissions of a change.
    assert_eq!(rows[0].remote.unwrap().mode, 0o750);
    let target = app.listings.target(&id, &rows[0].id).await.unwrap();
    assert_eq!(
        (target.path, target.kind),
        (path("sftp://web/docs"), EntryKind::Folder)
    );
    let entered = app.listings.activate(id, rows[0].id.clone()).await.unwrap();
    assert_eq!(entered.path.as_deref(), Some("sftp://web/docs"));
    let inside = app.list(2, "sftp://web/docs", ListingView::default()).await;
    assert_eq!(names(&inside), ["inside.txt"]);
}

/// The window lets it be edited then. Nothing is opened before that.
#[tokio::test]
async fn a_file_on_a_server_is_told_with_its_path_when_it_is_opened() {
    let server = server(Login::Open);
    server.show(
        "/srv",
        vec![
            Shown::new("a.txt", FILE),
            Shown::link("b", Some(0o100_640)),
            Shown::link("c", None),
            Shown::new("d", 0o010_644),
            Shown::link("e", Some(0o020_666)),
        ],
    );
    let app = App::new(&server);
    let id = identity(0, 1);
    app.start(&id, "sftp://web/srv").await.unwrap();
    let rows = app.rows(&id).await;
    let open = async |row: usize| {
        let opened = app.listings.activate(id.clone(), rows[row].id.clone());
        opened
            .await
            .map(|it| (it.kind, it.path.unwrap_or_default()))
    };

    for (row, path) in ["sftp://web/srv/a.txt", "sftp://web/srv/b"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(open(row).await, Ok((ActivationKind::File, path.into())));
    }
    for (row, code) in [
        (2, FaultCode::NotFound),
        (3, FaultCode::SpecialFile),
        (4, FaultCode::SpecialFile),
    ] {
        assert_eq!(open(row).await.unwrap_err().code, code, "{row}");
    }
}

#[tokio::test]
async fn every_link_of_very_many_shows_what_it_leads_to() {
    let server = server(Login::Open);
    let links = (0..1_000).map(|n| Shown::link(&format!("link {n}"), Some(FOLDER)));
    server.show("/", links.collect());
    let app = App::new(&server);

    let rows = app.list(1, "sftp://web/", ListingView::default()).await;

    assert_eq!(rows.len(), 1_000);
    assert!(rows.iter().all(|row| row.kind == EntryKind::Folder));
}

/// A folder with a link to a place that gives no answer, as a mount whose own
/// server is gone.
fn server_with_a_dead_link() -> TestServer {
    let server = server(Login::Open);
    let links = ["docs", "nas", "tmp"].map(|name| Shown::link(name, Some(FOLDER)));
    server.show("/", [&links[..], &files(200)].concat());
    server.show("/docs", vec![Shown::new("inside.txt", FILE)]);
    server.hang_at("/nas");
    server
}

#[tokio::test]
async fn a_link_that_gives_no_answer_does_not_hold_up_its_folder() {
    let server = server_with_a_dead_link();
    let app = App::new(&server);
    let id = identity(0, 1);

    let first = app.start(&id, "sftp://web/").await.unwrap().batch;

    assert!(!first.complete);
    assert_eq!(names(&first.entries[..2]), ["docs", "nas"]);
    let rows = app.rows(&id).await;
    assert_eq!(rows.len(), 203);
    let kinds = |name| {
        let row = rows.iter().find(|row| row.name == name).unwrap();
        (row.kind, row.remote.unwrap().link)
    };
    assert_eq!(kinds("docs"), (EntryKind::Folder, true));
    assert_eq!(kinds("nas"), (EntryKind::Link, true));
    assert_eq!(server.visits(), 1);
}

#[tokio::test]
async fn what_is_asked_after_a_dead_link_gets_a_connection_of_its_own() {
    let server = server_with_a_dead_link();
    let app = App::new(&server);
    app.start(&identity(0, 1), "sftp://web/").await.unwrap();
    until(|| count(&server, "stat /nas") == 1).await;

    // The person does not wait for the rest.
    let next = app.start_apart(&identity(0, 2), "sftp://web/docs");
    sleep(Duration::from_millis(100)).await;
    assert_eq!(count(&server, "opendir /docs"), 0);
    time_goes_by(Duration::from_secs(10)).await;

    let entered = timeout(SOON, next).await.expect("soon").unwrap();
    assert_eq!(names(&entered.unwrap().batch.entries), ["inside.txt"]);
    assert_eq!(server.visits(), 2);
}

#[tokio::test]
async fn a_link_is_followed_again_when_it_is_opened() {
    let server = server_with_a_dead_link();
    let app = App::new(&server);
    let id = identity(0, 1);
    app.start(&id, "sftp://web/").await.unwrap();
    let rows = app.rows(&id).await;
    let nas = &rows.iter().find(|row| row.name == "nas").unwrap().id;
    let open = async || app.listings.activate(id.clone(), nas.clone()).await;

    // Not so long that ssh.exe would be late with the connection that follows.
    let (dead, ()) = tokio::join!(open(), time_goes_by(Duration::from_secs(10)));
    assert_eq!(dead.unwrap_err().code, FaultCode::Timeout);

    // Its server is back.
    server.hang_at("");
    let entered = open().await.unwrap();
    assert_eq!(entered.path.as_deref(), Some("sftp://web/nas"));
    server.drop_connections();
    assert!(open().await.is_ok());
}

// --------------------------------------------------------------- odd names

#[tokio::test]
async fn a_name_that_comes_twice_is_shown_once() {
    let server = server(Login::Open);
    // A file can be replaced while the folder is read. The one whose bytes look
    // like the locked one is another file.
    let mut shown = files(150);
    let odd = [&b"a\xFFb"[..], br"a\xFFb", b"a\xFFb", b"file 7"];
    shown.extend(odd.map(|name| Shown::new(name, FILE)));
    server.show("/", shown);
    let app = App::new(&server);

    let rows = app.list(1, "sftp://web/", ListingView::default()).await;

    let mut ids: Vec<_> = rows.iter().map(|row| &row.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!((rows.len(), ids.len()), (152, 152));
}

#[tokio::test]
async fn a_name_that_is_not_utf8_is_shown_and_locked() {
    let server = server(Login::Open);
    // The second one really has a backslash in its name.
    let odd = [&b"a\xFFb"[..], br"a\xFFb", b"back\\slash\xFF"];
    server.show("/", odd.map(|name| Shown::new(name, FILE)).into());
    let app = App::new(&server);
    let id = identity(0, 1);
    app.start(&id, "sftp://web/").await.unwrap();

    let rows = app.rows(&id).await;

    let shown = |entry_id: &str| {
        let row = rows.iter().find(|row| row.id == entry_id);
        let row = row.unwrap_or_else(|| panic!("{entry_id} in {rows:?}"));
        (&*row.name, row.remote.unwrap().locked)
    };
    let (broken, plain) = ("r-61ff62", "r-615c78464662");
    assert_eq!(shown(broken), (r"a\xFFb", true));
    assert_eq!(shown(plain), (r"a\xFFb", false));
    assert_eq!(
        shown("r-6261636b5c736c617368ff"),
        (r"back\\slash\xFF", true)
    );
    let refused = app.listings.target(&id, broken).await.unwrap_err();
    assert_eq!(refused.code, FaultCode::InvalidPath);
    let free = app.listings.target(&id, plain).await.unwrap();
    assert_eq!(free.path, path(r"sftp://web/a\xFFb"));
}

#[tokio::test]
async fn control_characters_are_locked() {
    let server = server(Login::Open);
    let odd = ["line\nbreak", "\u{1b}[31mred", "next\u{85}line"];
    server.show("/", odd.map(|name| Shown::new(name, FILE)).into());
    let app = App::new(&server);

    let rows = app.list(1, "sftp://web/", ListingView::default()).await;

    assert!(rows.iter().all(|row| row.remote.unwrap().locked));
    let mut shown = names(&rows);
    shown.sort_unstable();
    assert_eq!(
        shown,
        [r"\x1B[31mred", r"line\x0Abreak", r"next\xC2\x85line"]
    );
}

#[tokio::test]
async fn a_server_cannot_name_a_place_outside_the_folder() {
    let server = server(Login::Open);
    let bad = ["", ".", "..", "../up", "a/b", "nul\0"];
    server.show("/", bad.map(|name| Shown::new(name, FOLDER)).into());
    let app = App::new(&server);
    let id = identity(0, 1);
    app.start(&id, "sftp://web/").await.unwrap();

    let rows = app.rows(&id).await;

    let mut shown = names(&rows);
    shown.sort_unstable();
    assert_eq!(shown, ["../up", "a/b", r"nul\x00"]);
    for row in &rows {
        let refused = app.listings.target(&id, &row.id).await.unwrap_err();
        assert_eq!(refused.code, FaultCode::InvalidPath);
    }
}

// ------------------------------------------------------- what can go wrong

#[tokio::test]
async fn a_folder_that_cannot_be_read_says_why() {
    let server = server(Login::Open);
    server.write("/file.txt", "");
    let app = App::new(&server);

    let missing = app.start(&identity(0, 1), "sftp://web/missing").await;
    let file = app.start(&identity(0, 2), "sftp://web/file.txt").await;
    let nowhere = app.start(&identity(0, 3), "sftp://other/").await;

    assert_eq!(missing.unwrap_err().code, FaultCode::NotFound);
    assert_eq!(file.unwrap_err().code, FaultCode::NotFound);
    assert_eq!(nowhere.unwrap_err().code, FaultCode::NotFound);
}

/// Such a server only leaves out what nobody may know. An empty folder has at
/// least itself in it.
#[tokio::test]
async fn a_folder_that_cannot_be_entered_is_not_shown_as_empty() {
    let server = server(Login::Open);
    server.write("/closed/a.txt", "x");
    server.change("/closed", |folder| folder.mode = 0o040_600);
    server.make_folder("/empty");
    let app = App::new(&server);

    let closed = app.start(&identity(0, 1), "sftp://web/closed").await;
    assert_eq!(closed.unwrap_err().code, FaultCode::AccessDenied);
    let rows = app
        .list(2, "sftp://web/empty", ListingView::default())
        .await;
    assert_eq!(rows.len(), 0);
}

#[tokio::test]
async fn a_server_that_fails_after_the_last_name_has_said_it_all() {
    let server = server(Login::Open);
    server.show("/", files(250));
    server.fail_after_the_end();
    let app = App::new(&server);

    let rows = app.list(1, "sftp://web/", ListingView::default()).await;

    assert_eq!(rows.len(), 250);
}

/// The rows that are there already stay, and there is none twice.
#[tokio::test]
async fn names_that_a_server_has_failed_to_tell_are_asked_for_again() {
    for always in [false, true] {
        let server = server(Login::Open);
        server.show("/", files(5_000));
        server.leave_out_names(2, always);
        let app = App::new(&server);

        if always {
            let id = identity(0, 1);
            let end = match app.start(&id, "sftp://web/").await {
                Ok(_) => app.end(&id).await,
                Err(fault) => Err(fault),
            };
            assert_eq!(end.unwrap_err().code, FaultCode::IoError);
            continue;
        }
        let rows = app.list(1, "sftp://web/", ListingView::default()).await;
        let names: HashSet<_> = rows.iter().map(|row| &row.name).collect();
        assert_eq!((rows.len(), names.len()), (5_000, 5_000));
        assert_eq!(count(&server, "opendir /"), 2);
    }
}

#[tokio::test]
async fn a_server_that_has_nothing_new_to_say_is_given_up() {
    let server = server(Login::Open);
    server.show("/", vec![Shown::new(".", FOLDER); 10_000]);
    let app = App::new(&server);

    let folder = app.start(&identity(0, 1), "sftp://web/").await;

    assert_eq!(folder.unwrap_err().code, FaultCode::ProtocolError);
}

#[tokio::test]
async fn a_connection_that_gives_no_answer_is_not_used_again() {
    let server = server(Login::Open);
    let app = App::new(&server);
    app.list(1, "sftp://web/", ListingView::default()).await;
    server.stall();

    let next = identity(0, 2);
    let start = app.start(&next, "sftp://web/");
    let (silent, ()) = tokio::join!(start, async {
        until(|| count(&server, "opendir /") == 2).await;
        time_goes_by(Duration::from_secs(60)).await;
    });

    assert_eq!(silent.unwrap_err().code, FaultCode::Timeout);
    let again = identity(0, 3);
    let again = timeout(SOON, app.start(&again, "sftp://web/")).await;
    assert!(again.expect("it does not wait for that one").is_ok());
    assert_eq!(server.visits(), 2);
}

#[tokio::test]
async fn a_folder_never_asks_for_a_password() {
    let server = server(Login::Password("right"));
    let app = App::new(&server);

    let refused = app.start(&identity(0, 1), "sftp://web/").await;

    assert_eq!(refused.unwrap_err().code, FaultCode::LoginNeeded);
    assert!(app.hub.prompts().is_empty());
}

#[tokio::test]
async fn a_lost_connection_is_made_again_for_the_next_folder() {
    let server = server(Login::Open);
    server.show("/", files(200));
    let app = App::new(&server);
    let old = identity(0, 1);
    app.start(&old, "sftp://web/").await.unwrap();
    assert_eq!(app.rows(&old).await.len(), 200);

    server.drop_connections();

    // What has been read stays.
    assert_eq!(app.rows(&old).await.len(), 200);
    // The app may not have noticed yet that the connection is gone.
    let reply = app.start(&identity(0, 2), "sftp://web/").await;
    assert!(reply.is_ok(), "{reply:?}");
}

#[tokio::test]
async fn a_connection_lost_on_the_way_ends_the_reading() {
    let server = distant_server();
    server.show("/", files(50_000));
    let app = App::new(&server);
    let id = identity(0, 1);
    app.start(&id, "sftp://web/").await.unwrap();

    server.drop_connections();

    let fault = app.end(&id).await.unwrap_err();
    assert_eq!(fault.code, FaultCode::RemoteDisconnected);
}

// ----------------------------------------------------------------- helpers

struct App {
    hub: RemoteHub,
    listings: Arc<RemoteListings>,
    _home: TempDir,
    _data: TempDir,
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
            listings: Arc::new(RemoteListings::new(hub.clone())),
            hub,
            _home: home,
            _data: data,
        }
    }

    async fn start(&self, id: &Identity, folder: &str) -> Result<Reply, Fault> {
        let view = ListingView::default();
        let start = self.listings.start(id.clone(), path(folder), view, false);
        start.await
    }

    /// Without waiting for it.
    fn start_apart(&self, id: &Identity, folder: &str) -> JoinHandle<Result<Reply, Fault>> {
        let (listings, id, folder) = (self.listings.clone(), id.clone(), path(folder));
        tokio::spawn(async move {
            listings
                .start(id, folder, ListingView::default(), false)
                .await
        })
    }

    /// The connection there was gives no answer any more.
    async fn next_folder_opens_soon(&self, server: &TestServer) {
        assert_eq!(server.visits(), 1);
        let next = self.start_apart(&identity(0, 100), "sftp://web/docs");
        time_goes_by(Duration::from_secs(5)).await;
        let next = timeout(SOON, next).await.expect("soon").unwrap();
        assert_eq!(next.unwrap().batch.total, 3);
        assert_eq!(server.visits(), 2);
    }

    async fn is_stale(&self, id: &Identity) -> bool {
        let late = self.listings.read(id.clone(), Some(0)).await;
        late.is_err_and(|fault| fault.code == FaultCode::StaleRequest)
    }

    /// Reads to the end as the window does.
    async fn end(&self, id: &Identity) -> Result<Batch, Fault> {
        let reading = async {
            loop {
                let batch = self.listings.read(id.clone(), None).await?.batch;
                assert!(batch.entries.is_empty());
                if batch.complete {
                    return Ok(batch);
                }
            }
        };
        timeout(SOON, reading).await.expect("it ends soon")
    }

    async fn rows(&self, id: &Identity) -> Vec<Entry> {
        let total = self.end(id).await.unwrap().total;
        let mut rows = Vec::new();
        while rows.len() < total {
            let page = self.listings.read(id.clone(), Some(rows.len())).await;
            let page = page.unwrap().batch.entries;
            assert!(!page.is_empty() && page.len() <= DISPLAY_PAGE_SIZE);
            rows.extend(page);
        }
        rows
    }

    async fn list(&self, generation: u64, folder: &str, view: ListingView) -> Vec<Entry> {
        let id = identity(0, generation);
        let start = self.listings.start(id.clone(), path(folder), view, false);
        start.await.unwrap();
        self.rows(&id).await
    }
}

fn list_on_this_pc(folder: &Path, view: ListingView) -> Vec<Entry> {
    let mut listing = Listing::default();
    let open = Request::Open {
        path: folder.to_str().unwrap().into(),
        view,
        track_changes: false,
    };
    let mut batch = listing.handle(open).unwrap();
    while !batch.complete {
        batch = listing.handle(Request::Progress).unwrap();
    }
    let mut rows = Vec::new();
    while rows.len() < batch.total {
        let page = Request::Window {
            offset: rows.len(),
            limit: BATCH_SIZE,
        };
        rows.extend(listing.handle(page).unwrap().entries);
    }
    rows
}

/// Far enough away that a folder of a few thousand entries takes a while.
fn distant_server() -> TestServer {
    TestServer::start(TestServerOptions {
        latency: Duration::from_millis(100),
        ..Default::default()
    })
}

fn identity(pane: usize, generation: u64) -> Identity {
    Identity {
        pane,
        tab_id: "tab".into(),
        request_id: format!("request-{generation}"),
        generation,
    }
}

fn path(text: &str) -> RemotePath {
    RemotePath::parse(text).unwrap().unwrap()
}

fn view(
    sort: SortColumn,
    direction: SortDirection,
    folders_first: bool,
    filter: &str,
) -> ListingView {
    ListingView {
        sort,
        direction,
        folders_first,
        filter: filter.into(),
    }
}

fn files(count: usize) -> Vec<Shown> {
    let names = (0..count).map(|n| format!("file {n}"));
    names.map(|name| Shown::new(name, FILE)).collect()
}

fn names(rows: &[Entry]) -> Vec<&str> {
    rows.iter().map(|row| &*row.name).collect()
}

fn count(server: &TestServer, request: &str) -> usize {
    let requests = server.requests();
    requests.iter().filter(|asked| *asked == request).count()
}

/// Whether the folder at the top is closed again on the server.
fn is_closed(server: &TestServer) -> bool {
    count(server, "close /") > 0
}
