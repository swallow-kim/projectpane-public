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
    platform::credentials::Secret,
    services::{
        NameSearch, Searches,
        remote::{
            ConnectHow, RemoteHub, listing::RemoteListings, logins::LoginAnswer,
            search::RemoteSearch,
        },
    },
};
use ssh_client::{HELPER, SOON, home, host, server, time_goes_by, until};
use ssh_server::{Login, Shown, TestServer, TestServerOptions};
use tempfile::TempDir;
use tokio::{
    join,
    time::{sleep, timeout},
};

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

/// Many folders are read at once, and nobody knows how many names are in one of
/// them until all are told.
#[tokio::test]
async fn a_folder_that_had_no_room_is_read_again_when_fewer_names_are_before_it_in_the_end() {
    let server = server(Login::Open);
    fill(&server, "/many/a", files(30_000));
    let mut names = files(40_000);
    names.push(Shown::new("the last one", FILE));
    fill(&server, "/many/b", names);
    // Somebody removes most of it, and then something goes wrong.
    server.leave_out_names_in("/many/a", 295, false);
    server.when("close /many/a", 1, |server| {
        server.show("/many/a", files(10))
    });
    let app = App::new(&server);

    let found = app
        .search(request(1, "sftp://web/many", "the last one", &[]))
        .await;

    assert_eq!(paths(&found.items), ["b/the last one"]);
    assert_eq!(found.batch.status, SearchStatus::Complete);
    assert_eq!(found.batch.visited, 2 + 10 + 40_001);
    assert_eq!(found.batch.skipped_directories, 0);
}

#[tokio::test]
async fn what_was_told_of_a_folder_stays_when_the_rest_cannot_be_read() {
    for folder in ["/srv", "/srv/a"] {
        let server = server(Login::Open);
        server.write(&format!("{folder}/deep/note"), "");
        server.write("/srv/b/note", "");
        let notes = (0..250).map(|n| Shown::new(format!("note {n}"), FILE));
        server.show(folder, notes.collect());
        // Those that come after them are told at first.
        server.leave_out_names_in(folder, 2, true);
        let app = App::new(&server);

        let found = app.search(request(1, "sftp://web/srv", "note", &[])).await;

        assert_eq!(found.batch.status, SearchStatus::Complete, "{folder}");
        assert_eq!(found.batch.skipped_directories, 1, "{folder}");
        let all = paths(&found.items);
        let each: HashSet<_> = all.iter().collect();
        assert_eq!(each.len(), all.len(), "{folder}");
        let inside = all.iter().filter(|path| path.contains("note ")).count();
        assert!((140..160).contains(&inside), "{folder} {inside}");
        let shown = folder.strip_prefix("/srv").unwrap().trim_start_matches('/');
        let deep = [shown, "deep/note"].join("/");
        let deep = deep.trim_start_matches('/');
        assert!(all.contains(&deep) && all.contains(&"b/note"), "{folder}");
    }
}

/// Some servers fail when they are asked for more names than there are.
#[tokio::test]
async fn what_is_told_a_second_time_is_found_once() {
    let server = server(Login::Open);
    let notes = (0..250).map(|n| Shown::new(format!("note {n}"), FILE));
    fill(&server, "/srv/a", notes.collect());
    server.leave_out_names_in("/srv/a", 2, false);
    let app = App::new(&server);

    let found = app.search(request(1, "sftp://web/srv", "note", &[])).await;

    let all: HashSet<_> = found.items.iter().map(|item| &*item.path).collect();
    assert_eq!((all.len(), found.items.len()), (250, 250));
    assert_eq!(count(&server, "opendir /srv/a"), 2);
    assert_eq!(found.batch.skipped_directories, 0);
    assert_eq!(found.batch.visited, 251);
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

/// A server with Windows tells them like folders, and one can lead back to where
/// it is.
#[tokio::test]
async fn junctions_are_reported_but_not_entered() {
    let server = windows(TestServerOptions::default());
    server.write("/C:/srv/real/note", "");
    server.junction("/C:/srv/note-junction", "/C:/srv/real");
    server.junction("/C:/srv/real/note-up", "/C:/srv");
    let app = App::new(&server);

    let found = app
        .search(request(1, "sftp://web/C:/srv", "note", &[]))
        .await;
    assert_eq!(
        paths(&found.items),
        ["note-junction", "real/note", "real/note-up"]
    );
    assert_eq!(found.batch.status, SearchStatus::Complete);
    assert_eq!(found.batch.skipped_directories, 0);

    // Somebody has chosen this one.
    let chosen = "sftp://web/C:/srv/note-junction";
    let found = app.search(request(2, chosen, "note", &[])).await;
    assert_eq!(paths(&found.items), ["note", "note-up"]);
}

#[tokio::test]
async fn a_folder_that_can_be_a_junction_is_not_entered_but_counted() {
    let server = windows(TestServerOptions {
        no_readlink: true,
        ..Default::default()
    });
    server.write("/C:/srv/note", "");
    server.write("/C:/srv/in/note", "");
    let app = App::new(&server);

    let found = app
        .search(request(1, "sftp://web/C:/srv", "note", &[]))
        .await;

    assert_eq!(paths(&found.items), ["note"]);
    assert_eq!(found.batch.status, SearchStatus::Complete);
    assert_eq!(found.batch.skipped_directories, 1);
    assert_eq!(count(&server, "opendir /C:/srv/in"), 0);
}

/// It would take longer.
#[tokio::test]
async fn nobody_asks_for_junctions_where_there_are_none() {
    let server = server(Login::Open);
    for folder in 0..40 {
        server.write(&format!("/srv/{folder}/in/note"), "");
    }
    let app = App::new(&server);

    let found = app.search(request(1, "sftp://web/srv", "note", &[])).await;

    assert_eq!(found.items.len(), 40);
    let asked = server.requests().into_iter();
    let asked = asked.filter(|asked| {
        let asked = asked.split(' ').next().unwrap();
        !["opendir", "readdir", "close", "realpath"].contains(&asked)
    });
    assert_eq!(asked.collect::<Vec<_>>(), [""; 0]);
    assert_eq!(count(&server, "opendir "), 81);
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
    let listed = app.list("sftp://web/srv/in").await.unwrap().into_iter();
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

/// Then it can have no end.
#[tokio::test]
async fn a_folder_that_linux_may_have_made_up_is_not_entered_but_counted() {
    let server = server(Login::Open);
    for folder in ["proc", "sys", "dev", "srv"] {
        server.write(&format!("/{folder}/note"), "");
    }
    server.fail_to_tell("/proc/self");
    let app = App::new(&server);

    let found = app.search(request(1, "sftp://web/", "note", &[])).await;

    assert_eq!(paths(&found.items), ["dev/note", "srv/note", "sys/note"]);
    assert_eq!(found.batch.skipped_directories, 1);
    assert_eq!(count(&server, "opendir /proc"), 0);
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
    // All that it finds is in the first folder, so no match can end it.
    let notes = (0..10).map(|n| Shown::new(format!("note {n}"), FILE));
    server.show("/many", notes.collect());
    let app = App::new(&server);
    app.start(request(1, "sftp://web/many", "note", &[]))
        .await
        .unwrap();
    let before = app.has_found(1, 10).await;

    app.remote.cancel(&identity(1));

    let asked = opened(&server, "/many/");
    let end = app.read(1, 0).unwrap();
    assert_eq!(end.status, SearchStatus::Cancelled);
    assert!(end.visited >= before.visited);
    assert_eq!(end.items, before.items);
    sleep(Duration::from_secs(1)).await;
    assert!(opened(&server, "/many/") <= asked + 32);
    assert_eq!(app.read(1, 0).unwrap(), end);
}

/// Nobody waits for the folder any more, whether it opens or not.
#[tokio::test]
async fn a_search_that_is_given_up_while_its_folder_opens_is_over() {
    let server = server(Login::Open);
    server.make_folder("/mnt/nas");
    server.hang_at("/mnt/nas");
    let app = App::new(&server);

    let start = app.start(request(1, "sftp://web/mnt/nas", "note", &[]));
    let give_up = async {
        until(|| count(&server, "opendir /mnt/nas") == 1).await;
        app.remote.cancel(&identity(1));
        app.read(1, 0)
    };
    let (start, read) = join!(start, give_up);

    assert_eq!(start.unwrap_err().code, FaultCode::Cancelled);
    assert_eq!(read.unwrap().status, SearchStatus::Cancelled);
}

/// The one before it has to end on this PC first.
#[tokio::test]
async fn a_search_that_is_given_up_before_it_begins_does_not_begin() {
    let folder = tempfile::tempdir().unwrap();
    let server = server(Login::Open);
    server.write("/srv/note", "");
    let app = App::new(&server);
    let local = NameSearch::new(HELPER.into(), Duration::from_secs(8));
    let searches = Searches {
        local: &local,
        remote: Some(&app.remote),
    };
    let here = folder.path().to_str().unwrap();
    let there = |generation| request(generation, "sftp://web/srv", "note", &[]);
    searches.start(request(1, here, "note", &[])).await.unwrap();

    let give_up = searches.cancel(CancelNameSearch {
        identity: identity(2),
    });
    let (start, given_up) = join!(biased; searches.start(there(2)), give_up);

    given_up.unwrap();
    assert_eq!(start.unwrap_err().code, FaultCode::Cancelled);
    assert_eq!(server.visits(), 0);
    // That was only about this one.
    searches.start(there(3)).await.unwrap();
    assert_eq!(paths(&app.end(3).await.items), ["note"]);
    local.shutdown().await.unwrap();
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
    let before = app.has_found(1, 10).await;

    server.go_away();

    let end = app.end(1).await;
    assert_eq!(end.batch.status, SearchStatus::Error);
    assert_eq!(end.batch.fault, Some(FaultCode::RemoteDisconnected));
    // What it had found by then stays.
    assert_eq!(end.items[..10], before.items[..10]);
    sleep(Duration::from_millis(200)).await;
    let again = app.read(1, end.items.len()).unwrap();
    assert_eq!(
        (again.total, again.visited),
        (end.batch.total, end.batch.visited)
    );
}

// ---------------------------------------------------- beside everything else

#[tokio::test]
async fn fifty_thousand_entries_take_under_ten_seconds_at_30ms() {
    let server = TestServer::start(TestServerOptions {
        latency: Duration::from_millis(30),
        ..Default::default()
    });
    for folder in 0..1_000 {
        let path = format!("/deep/{:02}/{:02}", folder / 20, folder % 20);
        fill(&server, &path, files(if folder < 50 { 48 } else { 49 }));
    }
    for folder in 0..2_500 {
        fill(&server, &format!("/wide/{folder:04}"), files(19));
    }
    // The others wait for their turn until all of it is told.
    fill(&server, "/first/0000", files(25_000));
    for folder in 1..1_000 {
        fill(&server, &format!("/first/{folder:04}"), files(24));
    }
    fill(&server, "/one", files(MAX_SEARCH_VISITED));
    let app = App::new(&server);
    app.connect().await;

    for (generation, (root, visited, matches)) in (1..).zip([
        ("deep", MAX_SEARCH_VISITED, 1_000),
        ("wide", MAX_SEARCH_VISITED, 0),
        ("first", 1_000 + 25_000 + 999 * 24, 1),
        ("one", MAX_SEARCH_VISITED, 1),
    ]) {
        let began = Instant::now();
        let root = format!("sftp://web/{root}");
        let found = app.search(request(generation, &root, "file 47", &[])).await;
        let took = began.elapsed();

        assert_eq!(found.batch.status, SearchStatus::Complete, "{root}");
        assert_eq!(found.batch.visited, visited, "{root}");
        let found = found.items.iter().filter(|item| item.name == "file 47");
        assert_eq!(found.count(), matches, "{root}");
        assert!(took < Duration::from_secs(10), "{root} {took:?}");
    }
}

/// Panes go on over their own connection meanwhile.
#[tokio::test]
async fn nobody_waits_for_a_search_that_is_stuck_when_it_has_its_own_connection() {
    let server = server(Login::Open);
    server.write("/srv/a", "");
    server.make_folder("/srv/nas");
    server.write("/few/note", "");
    server.hang_at("/srv/nas");
    let app = App::new(&server);
    app.connect().await;
    app.start(request(1, "sftp://web/srv", "a", &[]))
        .await
        .unwrap();
    until(|| count(&server, "opendir /srv/nas") == 1).await;

    let listed = timeout(Duration::from_secs(5), app.list("sftp://web/few"));

    assert_eq!(listed.await.expect("at once").unwrap()[0].name, "note");
    // A large folder can take a while, and it bothers nobody.
    time_goes_by(Duration::from_secs(30)).await;
    let batch = app.read(1, 0).unwrap();
    assert_eq!(batch.status, SearchStatus::Running);
    assert_eq!(batch.items[0].name, "a");
}

/// Somebody has typed the password, so there is no second connection.
#[tokio::test]
async fn a_search_that_is_stuck_gives_the_connection_back_soon_when_panes_need_it() {
    let server = server(Login::Password("right"));
    server.write("/srv/a", "");
    server.make_folder("/srv/nas");
    server.write("/few/note", "");
    server.hang_at("/srv/nas");
    let app = App::new(&server);
    app.log_in("right").await;
    app.start(request(1, "sftp://web/srv", "a", &[]))
        .await
        .unwrap();
    until(|| count(&server, "opendir /srv/nas") == 1).await;

    let time = async {
        time_goes_by(Duration::from_secs(9)).await;
        let batch = app.read(1, 0).unwrap();
        assert_eq!(batch.status, SearchStatus::Error);
        assert_eq!(batch.fault, Some(FaultCode::Timeout));
        assert_eq!(batch.items[0].name, "a");
        time_goes_by(Duration::from_secs(11)).await;
    };
    let (listed, ()) = join!(timeout(SOON, app.list("sftp://web/few")), time);

    // Somebody can log in again now.
    let listed = listed.expect("it has ended");
    assert_eq!(listed.unwrap_err().code, FaultCode::LoginNeeded);
    until(|| server.connections() == 0).await;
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
    // The first one still goes on here.
    show_many(&server);
    server.hang_at("/many/100");
    searches
        .start(request(4, "sftp://web/many", "file", &[]))
        .await
        .unwrap();
    assert_eq!(local.worker_pid(), None);
    until(|| count(&server, "opendir /many/100") == 1).await;
    let running = app.read(4, 0).unwrap();
    assert_eq!(running.status, SearchStatus::Running);

    searches.start(request(5, here, "note", &[])).await.unwrap();

    assert!(!app.remote.has(&identity(4)));
    // Somebody looks at the connection that nobody waits for any more.
    time_goes_by(Duration::from_secs(6)).await;
    until(|| server.connections() == 1).await;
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

    /// As when somebody types the password. Nothing connects again without them.
    async fn log_in(&self, password: &str) {
        let name = ServerName::parse("web").unwrap();
        let answer = async {
            until(|| !self.hub.prompts().is_empty()).await;
            let answer = LoginAnswer {
                secret: Secret::new(password),
                save: false,
            };
            let id = self.hub.prompts().remove(0).id;
            self.hub.answer(&id, Some(answer)).unwrap();
        };
        let (connected, ()) = join!(self.hub.connect(&name, ConnectHow::Ask), answer);
        connected.unwrap();
    }

    async fn start(&self, request: StartNameSearch) -> Result<SearchReply, Fault> {
        let identity = request.identity.clone();
        let reply = timeout(SOON, self.remote.start(request))
            .await
            .expect("it starts soon")?;
        assert_eq!(reply.identity, identity);
        Ok(reply)
    }

    /// Waits until it has found so many.
    async fn has_found(&self, generation: u64, count: usize) -> SearchBatch {
        let began = Instant::now();
        loop {
            let batch = self.read(generation, 0).unwrap();
            if batch.total >= count {
                assert_eq!(batch.status, SearchStatus::Running);
                return batch;
            }
            assert!(began.elapsed() < SOON, "{batch:?}");
            sleep(Duration::from_millis(5)).await;
        }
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
    async fn list(&self, folder: &str) -> Result<Vec<Entry>, Fault> {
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
        let mut batch = start.await?.batch;
        while !batch.complete {
            batch = listings.read(identity.clone(), None).await?.batch;
        }
        let page = listings.read(identity, Some(0)).await?.batch;
        assert_eq!(page.entries.len(), page.total);
        Ok(page.entries)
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

/// A server with Windows. Its drives are folders at the top.
fn windows(options: TestServerOptions) -> TestServer {
    let server = TestServer::start(TestServerOptions {
        home: b"/C:/Users/tester",
        ..options
    });
    server.disk().has_windows = true;
    server.make_folder("/C:/Users/tester");
    server
}

/// How many requests like this have come.
fn count(server: &TestServer, request: &str) -> usize {
    let requests = server.requests();
    requests
        .iter()
        .filter(|asked| asked.starts_with(request))
        .count()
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
