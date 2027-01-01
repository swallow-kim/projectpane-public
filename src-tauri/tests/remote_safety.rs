#![cfg(windows)]
//! No file is lost, whatever else happens to it at the same time, and however
//! little a server tells about it. With the ssh.exe of Windows and test servers,
//! and without anything of the user's own.

#[path = "support/credentials.rs"]
mod credentials;
#[path = "support/remote_app.rs"]
mod remote_app;
#[path = "support/ssh_client.rs"]
mod ssh_client;
#[path = "support/ssh_server.rs"]
mod ssh_server;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    future::ready,
    io::Write as _,
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    pin::pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use FaultCode::*;
use projectpane_core::{
    domain::{Fault, FaultCode, operations::ItemStatus},
    services::{
        copy_jobs::CopyStatus,
        remote::{
            manage::ModeChange,
            transfer::{
                Choice::{NewName, Overwrite, Skip},
                TransferPlan, TransferRequest,
            },
        },
    },
};
use remote_app::{
    App, Done, LARGE, code, count, delete, junction, large, move_into, name, names, on, saved,
    set_mode, set_time, swap_for_junction, up_to,
};
use ssh_client::{both_that_rename, server, until};
use ssh_server::{
    Changes, Login, TestServer, TestServerOptions,
    disk::{Inode, OTHER},
};
use tokio::{join, select, time::sleep};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::Memory::{
        CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
        PAGE_READONLY, UnmapViewOfFile,
    },
};

/// Long ago, so that everything that is written now has another time.
const BEFORE: u32 = 1_600_000_000;

/// A file that looks like every other one with a content of the same size.
fn write(server: &ssh_server::Shared, path: &str, content: impl AsRef<[u8]>) {
    server.write(path, content);
    server.change(path, |file| file.time = BEFORE);
}

fn that_writes_in_place() -> TestServer {
    TestServer::start(TestServerOptions {
        no_posix_rename: true,
        ..Default::default()
    })
}

fn is_whole(done: &Done) -> bool {
    done.job.status == CopyStatus::Succeeded
}

// ------------------------------------------------------- two at the same place

/// Holds back the first request like this until there is a second one, or for a
/// while when none comes.
fn hold_for_another(server: &TestServer, request: &'static str) {
    server.when(request, 1, move |server| {
        let start = Instant::now();
        while count(server, request) < 2 && start.elapsed() < Duration::from_millis(1_500) {
            thread::sleep(Duration::from_millis(5));
        }
    });
}

#[tokio::test]
async fn of_two_that_move_to_a_name_that_was_free_for_both_only_one_goes_there() {
    for server in both_that_rename() {
        server.write("/one/report", "one");
        server.write("/two/report", "two");
        server.make_folder("/backup");
        // Two names for one server.
        let app = App::new([("web", &server), ("web2", &server)]);
        hold_for_another(&server, "lstat /backup/report");

        let (one, two) = join!(
            move_into(&app, ["web/one/report"], "web/backup"),
            move_into(&app, ["web2/two/report"], "web2/backup"),
        );

        let both = [one.unwrap(), two.unwrap()];
        let (moved, stays) = match is_whole(&both[0]) {
            true => ("one", "two"),
            false => ("two", "one"),
        };
        assert_eq!(server.read("/backup/report"), moved.as_bytes());
        assert_eq!(server.read(&format!("/{stays}/report")), stays.as_bytes());
        let problems: Vec<_> = both.iter().flat_map(Done::problems).collect();
        assert_eq!(problems, [("report", DestinationExists)]);
    }
}

/// Each of them would write some of the pieces last.
#[tokio::test]
async fn of_two_that_write_into_a_file_which_was_right_for_both_only_one_does_it() {
    let server = that_writes_in_place();
    server.write("/srv/a.bin", vec![0; LARGE]);
    server.change("/srv/a.bin", |file| file.time = BEFORE);
    let app = App::new([("web", &server), ("web2", &server)]);
    let mut plans = Vec::new();
    for (name, content) in [("web", 1), ("web2", 2)] {
        let source = app.file(&format!("{name}/a.bin"), vec![content; LARGE]);
        let request = up_to(&format!("{name}/srv"), [source]);
        plans.push(app.plan(request).await.unwrap());
    }
    hold_for_another(&server, "open /srv/a.bin");

    for plan in &plans {
        app.begin(plan, Overwrite).unwrap();
    }
    let both = [app.end(&plans[0].id).await, app.end(&plans[1].id).await];

    let problems: Vec<_> = both.iter().flat_map(Done::problems).collect();
    assert_eq!(problems, [("a.bin", RemoteChanged)]);
    let content = if is_whole(&both[0]) { 1 } else { 2 };
    assert!(server.read("/srv/a.bin") == vec![content; LARGE]);
}

/// Some servers would let the second one replace the first.
#[tokio::test]
async fn of_two_uploads_to_a_name_that_was_free_for_both_only_one_gets_it() {
    for (rename_replaces, no_hardlink) in [(false, false), (true, false), (true, true)] {
        let server = TestServer::start(TestServerOptions {
            rename_replaces,
            no_hardlink,
            ..Default::default()
        });
        server.make_folder("/srv");
        let app = App::new([("web", &server), ("web2", &server)]);
        let mut plans = Vec::new();
        for name in ["web", "web2"] {
            let source = app.file(&format!("{name}/a.txt"), name);
            let request = up_to(&format!("{name}/srv"), [source]);
            plans.push(app.plan(request).await.unwrap());
        }
        let request = match rename_replaces && !no_hardlink {
            true => "hardlink /srv/.projectpane-",
            false => "rename /srv/.projectpane-",
        };
        hold_for_another(&server, request);

        for plan in &plans {
            app.begin(plan, Overwrite).unwrap();
        }
        let both = [app.end(&plans[0].id).await, app.end(&plans[1].id).await];

        let problems: Vec<_> = both.iter().flat_map(Done::problems).collect();
        assert_eq!(problems, [("a.txt", DestinationExists)], "{request}");
        let content = if is_whole(&both[0]) { "web" } else { "web2" };
        assert_eq!(server.read("/srv/a.txt"), content.as_bytes());
        assert_eq!(server.names("/srv"), ["a.txt"]);
    }
}

/// The list does not show that one of them is a link to the other.
#[tokio::test]
async fn of_two_names_that_lead_to_one_file_only_one_changes_it() {
    for server in [server(Login::Open), that_writes_in_place()] {
        write(&server, "/srv/a.txt", "old");
        server.link("/srv/b.txt", "a.txt");
        let app = App::new([("web", &server)]);
        let files = [app.file("a.txt", "a.txt"), app.file("b.txt", "b.txt")];

        let done = app.upload(files, "/srv", Overwrite).await;

        let content = String::from_utf8(server.read("/srv/a.txt")).unwrap();
        let changed = done.of(ItemStatus::Changed);
        assert_eq!(changed, [format!("sftp://web/srv/{content}")]);
        let other = ["b.txt", "a.txt"][usize::from(content == "b.txt")];
        assert_eq!(done.problems(), [(other, RemoteChanged)]);
        assert_eq!(server.names("/srv"), ["a.txt", "b.txt"]);
    }
}

/// Nobody tells that they are names of one file. Its old content was right for
/// both of them.
#[tokio::test]
async fn of_two_names_of_one_file_only_one_is_written_into() {
    for (in_one_job, hides) in [
        (false, &[][..]),
        (true, &[]),
        (false, &["time"]),
        (true, &["time"]),
    ] {
        let server = TestServer::start(TestServerOptions {
            no_posix_rename: true,
            // So both begin before one of them is done.
            latency: Duration::from_millis(40),
            hides,
            ..Default::default()
        });
        write(&server, "/srv/a.txt", "old");
        let another = server
            .disk()
            .give_another_name(b"/srv/a.txt", b"/srv/b.txt");
        another.unwrap();
        let app = App::new([("web", &server)]);
        let files = [
            app.file("a.txt", "a.txt"),
            app.file("b.txt", "a longer b.txt"),
        ];
        let jobs = if in_one_job {
            vec![files.to_vec()]
        } else {
            files.map(|file| vec![file]).to_vec()
        };
        let mut plans = Vec::new();
        for sources in jobs {
            let request = up_to("web/srv", sources);
            plans.push(app.plan(request).await.unwrap());
        }

        for plan in &plans {
            app.begin(plan, Overwrite).unwrap();
        }
        let mut done = Vec::new();
        for plan in &plans {
            done.push(app.end(&plan.id).await);
        }

        let content = String::from_utf8(server.read("/srv/a.txt")).unwrap();
        let other = match &*content {
            "a.txt" => "b.txt",
            "a longer b.txt" => "a.txt",
            _ => panic!("{content}: {in_one_job} {hides:?}"),
        };
        let problems: Vec<_> = done.iter().flat_map(Done::problems).collect();
        assert_eq!(problems, [(other, RemoteChanged)], "{in_one_job} {hides:?}");
    }
}

/// That can take long. What is new on the server does not wait for it.
#[tokio::test]
async fn a_job_tells_that_it_waits_for_another_one_that_writes_in_place() {
    for is_cancelled in [false, true] {
        let server = that_writes_in_place();
        for name in ["a.txt", "b.txt"] {
            write(&server, &format!("/srv/{name}"), "old");
        }
        // Each has a connection of its own.
        let app = App::new([("web", &server), ("web2", &server)]);
        let first = app.up([app.file("a.txt", "first")], "/srv");
        let files = [app.file("b.txt", "second"), app.file("new.txt", "new")];
        let second = up_to("web2/srv", files);
        let first = app.plan(first).await.unwrap();
        let second = app.plan(second).await.unwrap();
        let (go_on, held) = mpsc::channel();
        server.when("write /srv/a.txt", 1, move |_| {
            let _ = held.recv_timeout(Duration::from_secs(20));
        });
        let waits = |plan: &TransferPlan| app.jobs.get(&plan.id).unwrap().waits;

        app.begin(&first, Overwrite).unwrap();
        until(|| count(&server, "write /srv/a.txt") > 0).await;
        app.begin(&second, Overwrite).unwrap();
        until(|| waits(&second)).await;

        assert_eq!(server.read("/srv/new.txt"), b"new");
        assert_eq!(server.read("/srv/b.txt"), b"old");
        assert!(!waits(&first));
        if is_cancelled {
            app.transfers.cancel(&second.id);
        } else {
            go_on.send(()).unwrap();
        }
        let done = app.end(&second.id).await;
        assert!(!waits(&second));
        match is_cancelled {
            true => assert_eq!(done.job.status, CopyStatus::Cancelled),
            false => assert_eq!(done.problems(), []),
        }
        drop(go_on);
        assert_eq!(app.end(&first.id).await.problems(), []);
        let now = if is_cancelled { "old" } else { "second" };
        assert_eq!(server.read("/srv/b.txt"), now.as_bytes());
    }
}

/// So do some servers move a file: it gets its new name, and then it loses the
/// old one.
fn that_moves_by_two_names() -> TestServer {
    TestServer::start(TestServerOptions {
        rename_replaces: true,
        ..Default::default()
    })
}

/// Holds back an answer until something has happened, or for a while.
fn hold_until(has_happened: impl Fn() -> bool) {
    let start = Instant::now();
    while !has_happened() && start.elapsed() < Duration::from_millis(1_500) {
        thread::sleep(Duration::from_millis(5));
    }
    thread::sleep(Duration::from_millis(50));
}

#[tokio::test]
async fn a_move_does_not_take_away_what_another_job_puts_at_its_old_place() {
    let server = that_moves_by_two_names();
    write(&server, "/in/report", "old");
    server.make_folder("/backup");
    let app = App::new([("web", &server), ("web2", &server)]);
    let request = up_to("web2/in", [app.file("report", "a new one")]);
    let plan = app.plan(request).await.unwrap();
    server.when("hardlink /in/report", 1, |server| {
        hold_until(|| count(server, "write /in/.projectpane-") > 0);
    });
    server.when("remove /in/report", 1, |server| {
        hold_until(|| count(server, "posix-rename /in/") > 0);
    });

    let upload = async {
        until(|| count(&server, "hardlink /in/report") > 0).await;
        app.start(&plan, Overwrite).await
    };
    let (moved, done) = join!(move_into(&app, ["web/in/report"], "web/backup"), upload);

    assert!(is_whole(&moved.unwrap()));
    assert_eq!(server.read("/backup/report"), b"old");
    assert_eq!(done.problems(), [("report", RemoteChanged)]);
}

#[tokio::test]
async fn a_move_that_finds_something_else_at_its_old_place_leaves_both() {
    // Of the same size, or nobody tells it.
    for hides in [&[][..], &["size"], &["time"]] {
        let server = TestServer::start(TestServerOptions {
            rename_replaces: true,
            hides,
            ..Default::default()
        });
        write(&server, "/in/report", "old");
        server.make_folder("/backup");
        let app = App::new([("web", &server)]);
        server.when("lstat /in/report", 2, |server| {
            server.write("/in/report", "new");
        });

        let done = move_into(&app, ["web/in/report"], "web/backup").await;
        let done = done.unwrap();

        if hides.is_empty() {
            let unknown = done.sources(ItemStatus::Unknown);
            assert_eq!(unknown, ["sftp://web/in/report"]);
            assert_eq!(done.problems(), [("report", RemoteChanged)]);
            assert_eq!(server.read("/in/report"), b"new");
        } else {
            // It is not moved by two names then.
            assert_eq!(count(&server, "hardlink "), 0);
        }
        assert_eq!(server.read("/backup/report"), b"old");
    }
}

/// It has its second name by then, and the first one where its folder is now.
#[tokio::test]
async fn a_file_is_not_told_as_moved_when_its_old_name_is_missing_in_another_folder() {
    for request in ["lstat /in/box/report", "remove /in/box/report"] {
        let server = that_moves_by_two_names();
        write(&server, "/in/box/report", "old");
        server.make_folder("/backup");
        server.make_folder("/data");
        let app = App::new([("web", &server)]);
        server.when("hardlink /in/box/report", 1, move |server| {
            server.when(request, 1, |server| {
                server.put_a_link("/in/box", "/data");
            });
        });

        let done = move_into(&app, ["web/in/box/report"], "web/backup").await;
        let done = done.unwrap();

        let unknown = done.sources(ItemStatus::Unknown);
        assert_eq!(unknown, ["sftp://web/in/box/report"], "{request}");
        assert_eq!(done.problems(), [("report", RemoteChanged)], "{request}");
        for path in ["/in/box.old/report", "/backup/report"] {
            assert_eq!(server.read(path), b"old", "{request}");
        }
    }
}

/// Each answer comes soon enough, but not all of them together.
#[tokio::test]
async fn an_old_name_stays_when_its_folder_was_seen_too_long_ago() {
    let server = TestServer::start(TestServerOptions {
        rename_replaces: true,
        // A look holds longer when the server is slow.
        latency: Duration::from_millis(50),
        ..Default::default()
    });
    for folder in ["/in/box", "/data"] {
        write(&server, &format!("{folder}/report"), "old");
    }
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);
    let wait = || thread::sleep(Duration::from_millis(80));
    server.when("hardlink /in/box/report", 1, move |server| {
        wait();
        server.when("lstat /in/box/report", 1, move |server| {
            server.put_a_link("/in/box", "/data");
            wait();
        });
    });

    let done = move_into(&app, ["web/in/box/report"], "web/backup").await;
    let done = done.unwrap();

    assert_eq!(server.names("/data"), ["report"]);
    assert_eq!(done.problems(), [("report", RemoteChanged)]);
    assert_eq!(done.sources(ItemStatus::Unknown).len(), 1);
}

/// The folder that it is in takes no changes any more.
#[tokio::test]
async fn a_move_that_does_not_work_takes_away_only_its_own_new_name() {
    for is_theirs in [false, true] {
        let server = that_moves_by_two_names();
        write(&server, "/in/report", "old");
        server.make_folder("/backup");
        let app = App::new([("web", &server)]);
        server.when("remove /in/report", 1, move |server| {
            server.change("/in", |folder| folder.mode = 0o040_555);
            if is_theirs {
                server.write("/backup/report", "of somebody else");
            }
        });

        let done = move_into(&app, ["web/in/report"], "web/backup").await;
        let done = done.unwrap();

        assert_eq!(server.read("/in/report"), b"old");
        assert_eq!(done.problems(), [("report", AccessDenied)]);
        if is_theirs {
            assert_eq!(server.read("/backup/report"), b"of somebody else");
            assert_eq!(done.sources(ItemStatus::Unknown).len(), 1);
        } else {
            assert_eq!(server.names("/backup"), [""; 0]);
            assert_eq!(done.sources(ItemStatus::Failed).len(), 1);
        }
    }
}

/// What is there looks the same, so looking at the file does not tell it.
#[tokio::test]
async fn a_move_takes_no_name_away_where_a_folder_leads_by_then() {
    for is_back in [false, true] {
        let server = that_moves_by_two_names();
        write(&server, "/in/report", "like theirs");
        write(&server, "/data/report", "like theirs");
        server.make_folder("/out");
        let app = App::new([("web", &server)]);
        let theirs = all_in(&server, "/data");
        if is_back {
            // It cannot lose its old name, so it loses the new one again.
            server.when("remove /in/report", 1, |server| {
                server.change("/in", |folder| folder.mode = 0o040_555);
                becomes_a_link(server, "/out");
            });
        } else {
            server.when("lstat /in/report", 2, |server| {
                becomes_a_link(server, "/in");
            });
        }

        let done = move_into(&app, ["web/in/report"], "web/out").await;
        let done = done.unwrap();

        assert_eq!(all_in(&server, "/data"), theirs, "{is_back}");
        assert_eq!(done.sources(ItemStatus::Unknown).len(), 1, "{is_back}");
        let left = match is_back {
            true => ["/in/report", "/out.old/report"],
            false => ["/in.old/report", "/out/report"],
        };
        for path in left {
            assert_eq!(server.read(path), b"like theirs", "{path}");
        }
    }
}

// ------------------------------------------------------- a name that is taken

/// That nobody can tell what has a name does not make it free.
#[tokio::test]
async fn a_name_that_cannot_be_looked_up_at_last_is_not_taken_for_a_free_one() {
    for server in both_that_rename() {
        server.make_folder("/srv");
        let app = App::new([("web", &server)]);
        let file = app.file("a.txt", "new");
        server.when("lstat /srv/a.txt", 2, |server| {
            server.write("/srv/a.txt", "of somebody else");
            server.fail_to_tell("/srv/a.txt");
        });

        let done = app.upload([file], "/srv", Overwrite).await;

        assert_eq!(done.problems(), [("a.txt", IoError)]);
        assert_eq!(server.read("/srv/a.txt"), b"of somebody else");
        assert_eq!(server.names("/srv"), ["a.txt"]);
    }
}

/// The second way to give a file its name would replace what has it.
#[tokio::test]
async fn no_second_way_is_tried_when_nobody_can_tell_whether_a_name_is_free() {
    for is_move in [false, true] {
        let server = that_moves_by_two_names();
        write(&server, "/srv/a.txt", "a");
        server.make_folder("/backup");
        let app = App::new([("web", &server)]);
        let file = app.file("a.txt", "a");
        let request = match is_move {
            true => "hardlink /srv/a.txt",
            false => "hardlink /backup/.projectpane-",
        };
        server.when(request, 1, |server| {
            server.write("/backup/a.txt", "of somebody else");
            server.fail_to_tell("/backup/a.txt");
        });

        let done = match is_move {
            true => move_into(&app, ["web/srv/a.txt"], "web/backup").await,
            false => Ok(app.upload([file], "/backup", Overwrite).await),
        };

        assert_eq!(done.unwrap().problems(), [("a.txt", IoError)]);
        assert_eq!(server.read("/backup/a.txt"), b"of somebody else");
        assert_eq!(count(&server, "rename "), 0);
        assert_eq!(server.names("/backup"), ["a.txt"]);
        assert_eq!(server.read("/srv/a.txt"), b"a");
    }
}

#[tokio::test]
async fn names_that_cannot_be_looked_up_for_the_plan_are_left_out_of_it() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "of somebody else");
    server.write("/srv/site/index.html", "of somebody else");
    for path in ["/srv/a.txt", "/srv/site"] {
        server.fail_to_tell(path);
    }
    let app = App::new([("web", &server)]);
    app.file("site/index.html", "new");
    app.file("site/more.txt", "new");
    let files = [
        app.file("a.txt", "new"),
        app.file("b.txt", "new"),
        app.pc("site"),
    ];

    let plan = app.plan(app.up(files, "/srv")).await.unwrap();
    assert_eq!((plan.files, plan.folders, plan.bytes), (1, 0, 3));
    assert_eq!((plan.conflict_count, plan.skipped_count), (0, 2));
    let done = app.start(&plan, Overwrite).await;

    assert_eq!(done.problems(), [("a.txt", IoError), ("site", IoError)]);
    assert_eq!(server.read("/srv/a.txt"), b"of somebody else");
    assert_eq!(server.names("/srv/site"), ["index.html"]);
    assert_eq!(server.read("/srv/b.txt"), b"new");
}

/// The other way to rename something would replace what has the name.
#[tokio::test]
async fn a_move_that_a_server_refuses_is_not_tried_in_another_way() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "a");
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);
    server.when("rename /srv/a.txt", 1, |server| {
        server.change("/backup", |folder| folder.mode = 0o040_555);
    });

    let done = move_into(&app, ["web/srv/a.txt"], "web/backup")
        .await
        .unwrap();

    assert_eq!(done.problems(), [("a.txt", AccessDenied)]);
    assert_eq!(count(&server, "posix-rename "), 0);
    assert_eq!(server.read("/srv/a.txt"), b"a");
}

// ------------------------------------------- when the target is another by now

#[tokio::test]
async fn a_link_that_leads_to_another_file_since_the_question_is_not_followed() {
    for server in [server(Login::Open), that_writes_in_place()] {
        write(&server, "/releases/1", "release 1");
        write(&server, "/releases/2", "release 2");
        server.link("/deploy/current", "/releases/1");
        let app = App::new([("web", &server)]);
        let file = app.file("current", "new");
        let plan = app.plan(app.up([file], "/deploy")).await.unwrap();
        server.link("/deploy/current", "/releases/2");

        let done = app.start(&plan, Overwrite).await;

        assert_eq!(done.problems(), [("current", RemoteChanged)]);
        assert_eq!(server.read("/releases/1"), b"release 1");
        assert_eq!(server.read("/releases/2"), b"release 2");
        assert_eq!(server.names("/releases"), ["1", "2"]);
    }
}

/// The file is whole by then, and the last request would put it there.
#[tokio::test]
async fn a_link_that_leads_to_another_file_at_last_is_not_followed() {
    let server = server(Login::Open);
    write(&server, "/releases/1", "release 1");
    write(&server, "/releases/2", "release 2");
    server.link("/deploy/current", "/releases/1");
    let app = App::new([("web", &server)]);
    let file = app.file("current", "new");
    server.when("write /releases/.projectpane-", 1, |server| {
        server.link("/deploy/current", "/releases/2");
    });

    let done = app.upload([file], "/deploy", Overwrite).await;

    assert_eq!(done.problems(), [("current", RemoteChanged)]);
    assert_eq!(server.read("/releases/1"), b"release 1");
    assert_eq!(server.read("/releases/2"), b"release 2");
    assert_eq!(server.names("/releases"), ["1", "2"]);
}

/// It takes a path for real as it is. So what is written in the place of that
/// would be in the place of the link.
#[tokio::test]
async fn a_link_stays_also_when_nobody_tells_where_it_leads() {
    let server = server(Login::Open);
    server.disk().real_is_text = true;
    write(&server, "/data/a.txt", "old");
    server.make_folder("/srv");
    server.link("/srv/a.txt", "/data/a.txt");
    let app = App::new([("web", &server)]);

    let done = app.upload([app.file("a.txt", "a new one")], "/srv", Overwrite);
    let done = done.await;

    assert_eq!(done.problems(), []);
    assert_eq!(server.read("/data/a.txt"), b"a new one");
    assert_eq!(server.inode("/srv/a.txt").unwrap().data, b"/data/a.txt");
}

/// It can lead to the very file, over another link. That would be gone then.
#[tokio::test]
async fn a_link_does_not_replace_a_file_where_nobody_tells_where_it_leads() {
    let server = server(Login::Open);
    server.disk().real_is_text = true;
    write(&server, "/backup/a.txt", "the only one");
    server.link("/srv/a.txt", "/data/a.txt");
    server.link("/data/a.txt", "/backup/a.txt");
    let app = App::new([("web", &server)]);

    let done = app.copy(["web/srv/a.txt"], "web/backup", Overwrite).await;

    assert_eq!(done.problems(), [("a.txt", DestinationExists)]);
    assert_eq!(server.read("/backup/a.txt"), b"the only one");
}

/// The server tells it for others.
#[tokio::test]
async fn a_link_does_not_replace_a_file_when_nobody_can_tell_where_this_one_leads() {
    // From where it is now, and from its new place.
    for path in ["/srv/a", "/backup/new/site"] {
        let server = server(Login::Open);
        write(&server, "/srv/site", "where it leads now");
        write(&server, "/backup/new/a", "the only one");
        server.link("/srv/a", "site");
        server.fail_to_resolve(path);
        let app = App::new([("web", &server)]);

        let done = app.copy(["web/srv/a"], "web/backup/new", Overwrite).await;

        assert_eq!(done.problems(), [("a", DestinationExists)], "{path}");
        assert_eq!(server.read("/backup/new/a"), b"the only one");
        assert_eq!(server.names("/backup/new"), ["a"]);
    }
}

#[tokio::test]
async fn a_link_that_leads_to_another_file_is_not_followed_when_only_it_says_so() {
    let server = server(Login::Open);
    server.disk().real_is_text = true;
    for path in ["/data/a.txt", "/data/b.txt"] {
        write(&server, path, "old");
    }
    server.make_folder("/srv");
    server.link("/srv/a.txt", "/data/a.txt");
    let app = App::new([("web", &server)]);
    let request = app.up([app.file("a.txt", "a new one")], "/srv");
    let plan = app.plan(request).await.unwrap();
    server.put_a_link("/srv/a.txt", "/data/b.txt");

    let done = app.start(&plan, Overwrite).await;

    assert_eq!(done.problems(), [("a.txt", RemoteChanged)]);
    assert_eq!(server.read("/data/b.txt"), b"old");
}

#[tokio::test]
async fn a_link_that_says_something_else_since_the_question_is_not_replaced() {
    let server = server(Login::Open);
    server.link("/srv/latest", "releases/3");
    server.link("/backup/latest", "releases/1");
    let app = App::new([("web", &server)]);
    let request = app.over(["web/srv/latest"], "web/backup");
    let plan = app.plan(request).await.unwrap();
    server.link("/backup/latest", "releases/2");

    let done = app.start(&plan, Overwrite).await;

    assert_eq!(done.problems(), [("latest", RemoteChanged)]);
    let link = server.inode("/backup/latest").unwrap();
    assert_eq!(link.target().unwrap(), b"releases/2");
    assert_eq!(server.names("/backup"), ["latest"]);
}

#[tokio::test]
async fn a_target_folder_that_is_another_one_since_the_question_gets_nothing() {
    for choice in [Overwrite, Skip, NewName] {
        let server = server(Login::Open);
        write(&server, "/releases/1/index.html", "1");
        write(&server, "/releases/2/index.html", "2");
        server.link("/srv/current", "/releases/1");
        let app = App::new([("web", &server)]);
        let files = [app.file("index.html", "new"), app.file("new.txt", "new")];
        let plan = app.plan(app.up(files, "/srv/current")).await.unwrap();
        server.link("/srv/current", "/releases/2");

        let done = app.start(&plan, choice).await;

        assert_eq!(done.job.failure, Some(Fault::new(RemoteChanged)));
        assert_eq!(done.job.status, CopyStatus::Failed);
        for release in ["1", "2"] {
            let folder = format!("/releases/{release}");
            assert_eq!(server.names(&folder), ["index.html"]);
            let index = server.read(&format!("{folder}/index.html"));
            assert_eq!(index, release.as_bytes());
        }
    }
}

#[tokio::test]
async fn folders_that_lead_elsewhere_since_the_question_are_not_gone_into() {
    let server = server(Login::Open);
    for folder in ["/srv/site", "/data", "/releases/1", "/releases/2"] {
        write(&server, &format!("{folder}/index.html"), "old");
    }
    server.link("/srv/current", "/releases/1");
    let app = App::new([("web", &server)]);
    for folder in ["site", "current"] {
        app.file(&format!("{folder}/index.html"), "new");
        app.file(&format!("{folder}/new.txt"), "new");
    }
    let request = app.up([app.pc("site"), app.pc("current")], "/srv");
    let plan = app.plan(request).await.unwrap();
    server.put_a_link("/srv/site", "/data");
    server.link("/srv/current", "/releases/2");

    let done = app.start(&plan, Overwrite).await;

    let changed = [("current", RemoteChanged), ("site", RemoteChanged)];
    assert_eq!(done.problems(), changed);
    for folder in ["/srv/site.old", "/data", "/releases/1", "/releases/2"] {
        assert_eq!(server.names(folder), ["index.html"], "{folder}");
        let index = server.read(&format!("{folder}/index.html"));
        assert_eq!(index, b"old", "{folder}");
    }
}

/// Somebody else publishes another version meanwhile, at each moment once.
#[tokio::test]
async fn a_link_that_changes_while_a_job_goes_on_does_not_lead_it_elsewhere() {
    let server = server(Login::Open);
    let app = App::new([("web", &server)]);
    let files = [app.file("index.html", "new"), app.file("new.txt", "new")];
    for number in 1.. {
        server.disk().clear();
        for release in ["1", "2"] {
            write(&server, &format!("/releases/{release}/index.html"), "old");
        }
        server.link("/srv/current", "/releases/1");
        let request = app.up([&files[0], &files[1]], "/srv/current");
        let plan = app.plan(request).await.unwrap();
        let has_changed = Arc::<AtomicBool>::default();
        let changed = has_changed.clone();
        server.when("", number, move |server| {
            server.link("/srv/current", "/releases/2");
            changed.store(true, SeqCst);
        });

        app.start(&plan, Overwrite).await;

        assert_eq!(server.names("/releases/2"), ["index.html"], "{number}");
        assert_eq!(server.read("/releases/2/index.html"), b"old", "{number}");
        if !has_changed.load(SeqCst) {
            assert!(number > 5);
            break;
        }
    }
}

// ------------------------------------ folders that change while a job goes on

/// Somebody puts a link to `/data` in the place of a folder. That takes longer
/// than anybody goes by what was there before.
fn becomes_a_link(server: &ssh_server::Shared, folder: &str) {
    server.put_a_link(folder, "/data");
    sleep_a_moment();
}

/// The app shares what it has just seen for 200 ms. When it is busy an answer
/// can get there later.
fn sleep_a_moment() {
    thread::sleep(Duration::from_millis(600));
}

/// Calls `look` from now on whenever something is asked, before that is done.
fn at_every_request(
    server: &ssh_server::Shared,
    look: impl Fn(&ssh_server::Shared) + Send + 'static,
) {
    server.when("", 1, move |server| {
        look(server);
        at_every_request(server, look);
    });
}

/// Everything in a folder, without what changes in the folders themselves when
/// something in them does.
fn all_in(server: &ssh_server::Shared, folder: &str) -> Vec<(String, Inode)> {
    let mut all = Vec::new();
    for (path, _, mut inode) in server.disk().all() {
        if inode.is_folder() {
            inode.time = 0;
        }
        if path.starts_with(folder) {
            all.push((path, inode));
        }
    }
    all
}

/// Empty folders that are chosen after another one. By the ninth of them that
/// is there, and nothing goes into it yet.
fn and_others(app: &App, first: &str) -> Vec<PathBuf> {
    let others = (0..10).map(|n| {
        let folder = app.pc(&n.to_string());
        fs::create_dir_all(&folder).unwrap();
        folder
    });
    [app.pc(first)].into_iter().chain(others).collect()
}

/// An upload can go on for hours after it has made its folders, or has found
/// them there.
#[tokio::test]
async fn nothing_goes_where_a_folder_leads_that_has_become_a_link_meanwhile() {
    for is_there in [false, true] {
        let server = server(Login::Open);
        server.make_folder("/srv");
        write(&server, "/data/keep.txt", "theirs");
        if is_there {
            server.make_folder("/srv/site");
        }
        let app = App::new([("web", &server)]);
        app.file("site/a.txt", "mine");
        fs::create_dir(app.pc("site/deep")).unwrap();
        let request = up_to("web/srv", and_others(&app, "site"));
        server.when("mkdir /srv/", 9, |server| {
            becomes_a_link(server, "/srv/site");
        });

        let done = app.run(request, Overwrite).await;

        assert!(server.inode("/srv/site.old").is_some());
        let changed = [("a.txt", RemoteChanged), ("deep", RemoteChanged)];
        assert_eq!(done.problems(), changed, "{is_there}");
        assert_eq!(server.names("/data"), ["keep.txt"], "{is_there}");
        // It could not be removed any more when the connection ends.
        assert_eq!(count(&server, "open "), 0, "{is_there}");
    }
}

/// Not everybody who may see the one folder may see the other.
#[tokio::test]
async fn nothing_goes_into_a_new_file_that_was_made_where_a_link_leads() {
    let server = server(Login::Open);
    server.make_folder("/srv/site");
    write(&server, "/data/keep.txt", "theirs");
    let app = App::new([("web", &server)]);
    server.when("open /srv/site/.projectpane-", 1, |server| {
        becomes_a_link(server, "/srv/site");
    });

    let done = app.upload([app.file("a.txt", "mine")], "/srv/site", Overwrite);

    assert_eq!(done.await.problems(), [("a.txt", RemoteChanged)]);
    assert_eq!(count(&server, "write "), 0);
    assert_eq!(server.names("/data"), ["keep.txt"]);
}

/// It would have to be looked for where nobody has put it.
#[tokio::test]
async fn a_link_does_not_go_where_a_folder_leads_that_has_become_a_link_meanwhile() {
    // The first link only tries something out. Nobody can notice what comes
    // right before that, but it goes again.
    for (moment, number, links) in [("mkdir /backup/", 9, 0), ("symlink /backup/site/", 1, 1)] {
        let server = server(Login::Open);
        server.link("/srv/site/latest", "a");
        let mut sources = vec![on("web/srv/site")];
        for n in 0..10 {
            server.make_folder(&format!("/srv/{n}"));
            sources.push(on(&format!("web/srv/{n}")));
        }
        server.make_folder("/backup");
        write(&server, "/data/keep.txt", "theirs");
        let app = App::new([("web", &server)]);
        let target = on("web/backup");
        server.when(moment, number, |server| {
            becomes_a_link(server, "/backup/site");
        });

        let request = TransferRequest::ServerCopy { sources, target };
        let done = app.run(request, Overwrite).await;

        // The folder itself is not where it was put either.
        let gone = [("latest", RemoteChanged), ("site", RemoteChanged)];
        assert_eq!(done.problems(), gone, "{moment}");
        assert_eq!(server.names("/data"), ["keep.txt"], "{moment}");
        assert_eq!(count(&server, "symlink "), links, "{moment}");
    }
}

/// Before a link takes the place of another one, more is asked about it. The
/// first one only tries something out after that.
#[tokio::test]
async fn no_link_is_tried_out_where_a_folder_leads_that_has_just_become_a_link() {
    let server = server(Login::Open);
    server.link("/srv/latest", "a");
    for folder in ["/backup/site", "/data"] {
        server.link(&format!("{folder}/latest"), "b");
    }
    let app = App::new([("web", &server)]);
    server.when("realpath /srv/latest", 1, |server| {
        becomes_a_link(server, "/backup/site");
    });

    let done = app.copy(["web/srv/latest"], "web/backup/site", Overwrite);

    assert_eq!(done.await.problems(), [("latest", RemoteChanged)]);
    assert_eq!(server.names("/data"), ["latest"]);
    assert_eq!(count(&server, "symlink "), 0);
}

/// Somebody puts a link in the place of a folder that files go into, at each
/// moment once. What it leads to looks like what was there before, as a new
/// version often does.
async fn a_folder_becomes_a_link_at_each_moment(start: fn() -> TestServer) {
    for is_upload in [true, false] {
        for number in (1..).step_by(4) {
            let at = |number| a_folder_becomes_a_link_at(number, start(), is_upload);
            let (one, two, three, four) =
                join!(at(number), at(number + 1), at(number + 2), at(number + 3));
            if !(one && two && three && four) {
                assert!(number > 20);
                break;
            }
        }
    }
}

/// Tells whether there was this moment at all.
async fn a_folder_becomes_a_link_at(number: usize, server: TestServer, is_upload: bool) -> bool {
    // One of the same size is opened in another way.
    let old = if is_upload { "an old one" } else { "old" };
    for folder in ["/srv/site", "/data"] {
        write(&server, &format!("{folder}/a.txt"), old);
    }
    write(&server, "/data/deep/keep.txt", "theirs");
    server.change("/data/deep", |folder| folder.mode = 0o040_700);
    let app = App::new([("web", &server)]);
    app.file("site/a.txt", "new");
    app.file("site/deep/b.txt", "new");
    for file in ["a.txt", "deep/b.txt"] {
        server.write(&format!("/from/site/{file}"), "new");
    }
    let request = match is_upload {
        true => app.up([app.pc("site")], "/srv"),
        false => app.over(["web/from/site"], "web/srv"),
    };
    let plan = app.plan(request).await.unwrap();
    let theirs = all_in(&server, "/data");
    let changed = Arc::<Mutex<Option<bool>>>::default();
    let has_changed = changed.clone();
    server.when("", number, move |server| {
        // This one would be about the other folder by itself. Nobody can notice
        // what comes between a look and the next request.
        let request = server.requests().pop().unwrap();
        let empties = is_upload && request == "open /srv/site/a.txt";
        let changes = ["mkdir ", "lsetstat ", "setstat "];
        let is_change = empties || changes.iter().any(|it| request.starts_with(it));
        if !is_change {
            becomes_a_link(server, "/srv/site");
        }
        *has_changed.lock().unwrap() = Some(!is_change);
    });

    let done = app.start(&plan, Overwrite).await;

    let what = format!("{number}, {is_upload}: {:?}", done.outcomes);
    assert_eq!(all_in(&server, "/data"), theirs, "{what}");
    let changed = *changed.lock().unwrap();
    let folder = match changed {
        Some(true) => "/srv/site.old",
        _ => "/srv/site",
    };
    for source in done.sources(ItemStatus::Changed) {
        let source = source.replace('\\', "/");
        let (_, file) = source.split_once("site").unwrap();
        if file.ends_with(".txt") {
            let file = server.read(&format!("{folder}{file}"));
            assert_eq!(file, b"new", "{what}");
        }
    }
    for (path, _) in all_in(&server, "/srv/") {
        let name = path.rsplit('/').next().unwrap();
        let is_told = done.problems().contains(&(name, PartLeft));
        assert!(!name.starts_with(".projectpane-") || is_told, "{what}");
    }
    changed.is_some()
}

#[tokio::test]
async fn nothing_changes_behind_a_link_that_takes_the_place_of_a_folder() {
    let server = || server(Login::Open);
    a_folder_becomes_a_link_at_each_moment(server).await;
}

#[tokio::test]
async fn nothing_changes_behind_such_a_link_where_files_are_written_in_place() {
    a_folder_becomes_a_link_at_each_moment(that_writes_in_place).await;
}

#[tokio::test]
async fn nothing_changes_behind_such_a_link_where_files_get_their_names_by_links() {
    a_folder_becomes_a_link_at_each_moment(that_moves_by_two_names).await;
}

/// Some servers only look at the text of a path. There only the link itself says
/// where the files go.
#[tokio::test]
async fn a_link_to_the_target_that_changes_is_noticed_where_nobody_tells_where_it_leads() {
    for is_begun in [false, true] {
        let server = server(Login::Open);
        server.disk().real_is_text = true;
        for release in ["1", "2"] {
            server.make_folder(&format!("/releases/{release}"));
        }
        server.link("/srv/current", "/releases/1");
        let app = App::new([("web", &server)]);
        let files = [app.file("a.txt", "new"), app.file("b.txt", "new")];
        let plan = app.plan(app.up(files, "/srv/current")).await.unwrap();
        let change = |server: &ssh_server::Shared| {
            server.link("/srv/current", "/releases/2");
            sleep_a_moment();
        };
        match is_begun {
            false => change(&server),
            true => server.when("open /srv/current/", 1, change),
        }

        let done = app.start(&plan, Overwrite).await;

        assert_eq!(done.job.status, CopyStatus::Failed, "{is_begun}");
        assert_eq!(done.sources(ItemStatus::Changed), [""; 0], "{is_begun}");
        assert_eq!(server.names("/releases/2"), [""; 0], "{is_begun}");
    }
}

/// Such a copy leaves links as they are, so nobody has been asked about what one
/// leads to.
#[tokio::test]
async fn a_file_that_has_become_a_link_is_not_followed_by_a_copy_on_its_server() {
    for no_copy_data in [false, true] {
        let server = TestServer::start(TestServerOptions {
            no_copy_data,
            ..Default::default()
        });
        server.write("/srv/a.txt", "mine");
        server.write("/private/key", "secret");
        server.make_folder("/backup");
        let app = App::new([("web", &server)]);
        let plan = app.plan(app.over(["web/srv/a.txt"], "web/backup"));
        let plan = plan.await.unwrap();
        server.put_a_link("/srv/a.txt", "/private/key");

        let done = app.start(&plan, Overwrite).await;

        assert_eq!(done.problems(), [("a.txt", RemoteChanged)]);
        assert_eq!(server.names("/backup"), [""; 0]);
    }
}

#[tokio::test]
async fn nothing_moves_out_of_or_into_a_folder_that_has_become_a_link() {
    for folder in ["/srv/in", "/srv/out"] {
        for server in both_that_rename() {
            server.make_folder("/srv/out");
            for name in ["0", "1", "2"] {
                write(&server, &format!("/srv/in/{name}"), "mine");
                if folder == "/srv/in" {
                    write(&server, &format!("/data/{name}"), "theirs");
                }
            }
            write(&server, "/data/keep.txt", "theirs");
            let app = App::new([("web", &server)]);
            let theirs = all_in(&server, "/data");
            server.when("lstat /srv/out/", 1, move |server| {
                becomes_a_link(server, folder);
            });

            let sources = ["web/srv/in/0", "web/srv/in/1", "web/srv/in/2"];
            let done = move_into(&app, sources, "web/srv/out").await.unwrap();

            let changed = ["0", "1", "2"].map(|name| (name, RemoteChanged));
            assert_eq!(done.problems(), changed, "{folder}");
            assert_eq!(all_in(&server, "/data"), theirs, "{folder}");
        }
    }
}

/// Waits until nobody asks for anything for a while.
async fn nothing_more_is_asked(server: &TestServer) {
    let mut before = usize::MAX;
    while server.requests().len() != before {
        before = server.requests().len();
        sleep(Duration::from_millis(500)).await;
    }
}

/// That can be for hours.
#[tokio::test]
async fn a_rename_that_waits_for_a_job_does_not_go_where_its_folder_leads_by_then() {
    rename_that_waits(false).await;
    // Nobody is told that a name is taken which is in another folder.
    rename_that_waits(true).await;
}

async fn rename_that_waits(is_taken: bool) {
    let server = that_writes_in_place();
    write(&server, "/srv/site/a.bin", "old");
    write(&server, "/data/a.bin", "theirs");
    if is_taken {
        write(&server, "/data/b.bin", "theirs");
    }
    let app = App::new([("web", &server)]);
    let theirs = all_in(&server, "/data");
    let (go_on, held) = mpsc::channel();
    server.when("write /srv/site/a.bin", 2, move |_| {
        let _ = held.recv_timeout(Duration::from_secs(20));
    });
    let upload = app.up([app.file("a.bin", large())], "/srv/site");
    let plan = app.plan(upload).await.unwrap();
    app.begin(&plan, Overwrite).unwrap();
    until(|| count(&server, "write /srv/site/a.bin") > 1).await;

    let old = on("web/srv/site/a.bin");
    let (renamed, ()) = join!(app.rename(&old, "b.bin"), async {
        nothing_more_is_asked(&server).await;
        server.put_a_link("/srv/site", "/data");
        go_on.send(()).unwrap();
    });

    assert_eq!(all_in(&server, "/data"), theirs);
    assert_eq!(code(renamed), RemoteChanged);
    app.end(&plan.id).await;
}

/// Whoever may write to the folder sees the file there while it is sent.
#[tokio::test]
async fn a_part_file_that_somebody_has_exchanged_meanwhile_gets_no_name() {
    for link in [None, Some("/data/theirs")] {
        let server = server(Login::Open);
        server.write("/srv/a.txt", "old");
        server.write("/data/theirs", "bad");
        let app = App::new([("web", &server)]);
        let files = [app.file("a.txt", "new"), app.file("b.txt", "new")];
        for number in [1, 2] {
            server.when("write /srv/.projectpane-", number, move |server| {
                for name in server.names("/srv") {
                    let path = format!("/srv/{name}");
                    match link {
                        _ if !name.starts_with(".projectpane-") => {}
                        Some(target) => server.link(&path, target),
                        None => {
                            server.write(&path, "bad");
                            server.change(&path, |file| file.uid = OTHER);
                        }
                    }
                }
            });
        }

        let done = app.upload(files, "/srv", Overwrite).await;

        let problems = done.problems();
        let (parts, files) = problems.split_at(2);
        let changed = [("a.txt", RemoteChanged), ("b.txt", RemoteChanged)];
        assert_eq!(files, changed, "{link:?}");
        assert_eq!(server.read("/srv/a.txt"), b"old");
        assert!(server.inode("/srv/b.txt").is_none());
        assert_eq!(server.read("/data/theirs"), b"bad");
        // What is there by now is not of the app.
        for (part, reason) in parts {
            let there = server.inode(&format!("/srv/{part}")).unwrap();
            assert_eq!(there.data, link.unwrap_or("bad").as_bytes());
            assert_eq!(*reason, PartLeft);
        }
        assert_eq!(server.names("/srv").len(), 3);
    }
}

/// It leads somewhere else from its new place.
#[tokio::test]
async fn a_link_that_would_lead_to_itself_at_its_new_place_does_not_go_there() {
    let server = server(Login::Open);
    server.write("/c/x", "where it leads now");
    server.link("/a/x", "../c/x");
    server.write("/b/c/x", "there");
    let app = App::new([("web", &server)]);

    let done = app.copy(["web/a/x"], "web/b/c", Overwrite).await;

    assert_eq!(done.problems(), [("x", SameFile)]);
    assert_eq!(server.read("/b/c/x"), b"there");
    assert_eq!(server.names("/b/c"), ["x"]);
}

/// What a copy on its server takes along: files and links in a folder, and the
/// same ones of somebody else.
fn mine_and_theirs(server: &TestServer) {
    for (folder, whose) in [("/srv/site", "mine"), ("/data", "theirs")] {
        for name in ["a.txt", "config/a.txt"] {
            write(server, &format!("{folder}/{name}"), whose);
        }
        for name in ["latest", "config/latest"] {
            server.link(&format!("{folder}/{name}"), whose);
        }
    }
    server.make_folder("/backup");
}

/// The files and links in the backup, and what is in them. Fails when one of
/// them is not ours.
fn only_mine(server: &TestServer, what: &str) -> Vec<String> {
    let mut files = Vec::new();
    for (path, file) in all_in(server, "/backup/") {
        if file.is_folder() {
            continue;
        }
        // It was a link already when somebody has looked at it.
        let is_folder = file.target().is_some() && path.ends_with("/config");
        assert!(is_folder || file.data == b"mine", "{what}: {path}");
        files.push(path);
    }
    files
}

/// Somebody switches to another configuration while the question about the taken
/// names is there. Not everybody who may see the backup may see that one.
#[tokio::test]
async fn nothing_is_copied_from_where_a_folder_leads_that_has_become_a_link_meanwhile() {
    // Where nobody tells where a path leads, only the folder itself shows it.
    let (always, if_told) = (&[false, true][..], &[false][..]);
    for (source, folder, servers) in [
        ("web/srv/site", "/srv/site/config", always),
        ("web/srv/site", "/srv/site", if_told),
        ("web/srv/site/config", "/srv/site/config", always),
        ("web/srv/site/config/a.txt", "/srv/site/config", always),
        ("web/srv/site/config/latest", "/srv/site/config", always),
        ("web/srv/site/config/a.txt", "/srv/site", if_told),
    ] {
        for &real_is_text in servers {
            let server = server(Login::Open);
            server.disk().real_is_text = real_is_text;
            mine_and_theirs(&server);
            let app = App::new([("web", &server)]);
            let plan = app.plan(app.over([source], "web/backup")).await.unwrap();
            becomes_a_link(&server, folder);

            let done = app.start(&plan, Overwrite).await;

            let what = format!("{source}, {folder}, {real_is_text}");
            let files = only_mine(&server, &what);
            let problems = done.problems();
            assert!(!problems.is_empty(), "{what}: {files:?}");
            let is_other = |(_, reason): &(&str, FaultCode)| *reason != RemoteChanged;
            assert!(!problems.iter().any(is_other), "{what}: {problems:?}");
        }
    }
}

/// At each moment once, also while everything is still being looked at.
#[tokio::test]
async fn nothing_is_copied_from_behind_a_link_that_takes_the_place_of_a_folder() {
    let at = async |number: usize, no_copy_data| {
        let server = TestServer::start(TestServerOptions {
            no_copy_data,
            ..Default::default()
        });
        mine_and_theirs(&server);
        let app = App::new([("web", &server)]);
        let theirs = all_in(&server, "/data");
        let has_changed = Arc::<AtomicBool>::default();
        let changed = has_changed.clone();
        server.when("", number, move |server| {
            becomes_a_link(server, "/srv/site/config");
            changed.store(true, SeqCst);
        });

        let done = app.copy(["web/srv/site"], "web/backup", Overwrite).await;

        let what = format!("{number}, {no_copy_data}: {:?}", done.outcomes);
        let files = only_mine(&server, &what);
        assert_eq!(all_in(&server, "/data"), theirs, "{what}");
        assert!(files.contains(&"/backup/site/a.txt".into()), "{what}");
        has_changed.load(SeqCst)
    };
    for number in (1..).step_by(2) {
        let (one, two) = join!(at(number, false), at(number, true));
        let (three, four) = join!(at(number + 1, false), at(number + 1, true));
        if !(one || two || three || four) {
            assert!(number > 30);
            break;
        }
    }
}

/// Nobody asks for anything in there after that, which would show it.
#[tokio::test]
async fn a_folder_is_not_copied_as_an_empty_one_when_a_link_has_come_there() {
    let server = server(Login::Open);
    write(&server, "/srv/site/config/a.txt", "mine");
    server.make_folder("/data");
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);
    server.when("opendir /srv/site/config", 1, |server| {
        becomes_a_link(server, "/srv/site/config");
    });

    let done = app.copy(["web/srv/site"], "web/backup", Overwrite).await;

    assert_eq!(done.problems(), [("config", RemoteChanged)]);
    assert!(!is_whole(&done));
}

/// It was chosen behind a link, and that leads to another release by now. What
/// the person was asked about is still where it was.
#[tokio::test]
async fn a_copy_on_a_server_takes_what_was_there_at_the_question() {
    for (source, real_is_text) in [
        ("web/current/site", false),
        ("web/current/site/a.txt", false),
        ("web/current/a.txt", false),
        ("web/current/a.txt", true),
    ] {
        let server = server(Login::Open);
        server.disk().real_is_text = real_is_text;
        for (release, whose) in [("1", "mine"), ("2", "theirs")] {
            for file in ["a.txt", "site/a.txt"] {
                write(&server, &format!("/releases/{release}/{file}"), whose);
            }
        }
        server.link("/current", "/releases/1");
        server.make_folder("/backup");
        let app = App::new([("web", &server)]);
        let plan = app.plan(app.over([source], "web/backup")).await.unwrap();
        server.link("/current", "/releases/2");
        sleep_a_moment();

        let done = app.start(&plan, Overwrite).await;

        let files = only_mine(&server, source);
        match real_is_text {
            false => assert!(is_whole(&done) && files.len() == 1, "{source}"),
            // Nobody tells there where it was.
            true => assert_eq!(done.problems(), [("a.txt", RemoteChanged)], "{source}"),
        }
    }
}

/// Somebody switches to another release while the link waits for its turn.
#[tokio::test]
async fn a_link_that_has_come_to_lead_to_itself_meanwhile_does_not_go_there() {
    let server = server(Login::Open);
    server.write("/releases/1/report", "where it leads now");
    server.link("/current", "/releases/1");
    server.link("/srv/report", "../current/report");
    server.write("/backup/report", "there");
    let app = App::new([("web", &server)]);
    // The first one only tries something out.
    server.when("symlink /backup/.projectpane-", 2, |server| {
        server.link("/current", "/backup");
    });

    let done = app.copy(["web/srv/report"], "web/backup", Overwrite).await;

    assert_eq!(done.problems(), [("report", SameFile)]);
    assert_eq!(server.read("/backup/report"), b"there");
    assert_eq!(server.names("/backup"), ["report"]);
}

// ------------------------------------------- a server that does not tell much

/// Two servers of the list can be one. Then the file that is written is the one
/// that is read.
#[tokio::test]
async fn a_file_is_not_emptied_when_nobody_tells_how_large_it_is() {
    let nothing: &[&str] = &[];
    for (from, to, why) in [
        (nothing, &["size"][..], UnsupportedProvider),
        (&["size"], nothing, SizeUnknown),
        (&["size"], &["size"], SizeUnknown),
        (&["size", "time"], &["size", "time"], UnsupportedProvider),
    ] {
        let that_hides = |hides| TestServerOptions {
            hides,
            ..Default::default()
        };
        let server = TestServer::start(that_hides(to));
        server.write("/srv/a.txt", "content");
        // So it cannot be replaced by another one.
        server.change("/srv/a.txt", |file| {
            (file.mode, file.uid) = (0o100_666, OTHER);
        });
        let other = server.beside(that_hides(from));
        let app = App::new([("web", &server), ("web2", &other)]);

        let done = app.copy(["web2/srv/a.txt"], "web/srv", Overwrite).await;

        assert_eq!(server.read("/srv/a.txt"), b"content", "{from:?} {to:?}");
        assert_eq!(done.problems(), [("a.txt", why)]);
        assert_eq!(count(&server, "truncate "), 0);
    }
}

/// The server says of both that there is nothing in them. This one can only write
/// a file anew.
#[tokio::test]
async fn a_file_is_not_emptied_when_it_has_more_in_it_than_the_server_tells() {
    let options = || TestServerOptions {
        no_posix_rename: true,
        stores_at_close: true,
        ..Default::default()
    };
    let server = TestServer::start(options());
    write(&server, "/srv/a.txt", "content");
    server.change("/srv/a.txt", |file| file.says = Some(0));
    let other = server.beside(options());
    let app = App::new([("web", &server), ("web2", &other)]);

    let itself = app.copy(["web2/srv/a.txt"], "web/srv", Overwrite).await;
    let nothing = app.upload([app.file("a.txt", "")], "/srv", Overwrite).await;

    assert_eq!(server.read("/srv/a.txt"), b"content");
    assert_eq!(itself.problems(), [("a.txt", SizeUnknown)]);
    assert_eq!(nothing.problems(), [("a.txt", RemoteChanged)]);
    assert_eq!(count(&server, "truncate "), 0);
}

/// All of them look the same, so each could be another name of the others. But
/// nothing is written into them.
#[tokio::test]
async fn empty_files_that_stay_empty_do_not_wait_for_each_other() {
    let server = TestServer::start(TestServerOptions {
        no_posix_rename: true,
        latency: Duration::from_millis(40),
        ..Default::default()
    });
    let names: Vec<_> = (0..20).map(|n| format!("{n}/__init__.py")).collect();
    for name in &names {
        write(&server, &format!("/srv/site/{name}"), "");
    }
    let app = App::new([("web", &server)]);
    for name in &names {
        set_time(&app.file(&format!("site/{name}"), ""), 1_700_000_000);
    }

    let done = app.upload([app.pc("site")], "/srv", Overwrite).await;

    assert_eq!((done.problems(), done.notes()), (vec![], vec![]));
    for name in &names {
        let file = server.inode(&format!("/srv/site/{name}")).unwrap();
        assert_eq!((file.data.len(), file.time), (0, 1_700_000_000));
    }
    assert_eq!(count(&server, "truncate "), 0);
    let requests = server.requests();
    let opened = requests.iter().filter(|it| it.starts_with("open "));
    let set = requests.iter().position(|it| it.starts_with("fsetstat "));
    let before = opened.take_while(|it| requests.iter().position(|other| other == *it) < set);
    assert!(before.count() > 1);
}

/// By then it can be a file that nobody has been asked about.
#[tokio::test]
async fn a_file_is_not_replaced_when_nobody_tells_its_size_or_its_time() {
    for no_posix_rename in [false, true] {
        let server = TestServer::start(TestServerOptions {
            no_posix_rename,
            hides: &["size", "time"],
            ..Default::default()
        });
        write(&server, "/srv/a.txt", "old");
        let app = App::new([("web", &server)]);

        let done = app.upload([app.file("a.txt", "new")], "/srv", Overwrite);

        assert_eq!(done.await.problems(), [("a.txt", UnsupportedProvider)]);
        assert_eq!(server.read("/srv/a.txt"), b"old");
        assert_eq!(server.names("/srv"), ["a.txt"]);
    }
}

#[tokio::test]
async fn a_link_does_not_replace_a_file_when_nobody_tells_its_size_or_its_time() {
    let server = TestServer::start(TestServerOptions {
        hides: &["size", "time"],
        ..Default::default()
    });
    write(&server, "/data/real.txt", "where it leads");
    server.link("/srv/a.txt", "/data/real.txt");
    write(&server, "/backup/a.txt", "old");
    let app = App::new([("web", &server)]);

    let done = app.copy(["web/srv/a.txt"], "web/backup", Overwrite).await;

    assert_eq!(done.problems(), [("a.txt", UnsupportedProvider)]);
    assert_eq!(server.read("/backup/a.txt"), b"old");
    assert_eq!(server.names("/backup"), ["a.txt"]);
}

/// Only the list of its folder has told it.
#[tokio::test]
async fn a_file_is_whole_when_it_is_as_large_as_somebody_has_told() {
    let web = that_copies_nothing_itself(TestServerOptions {
        hides: &["size when open"],
        ..Default::default()
    });
    let db = server(Login::Open);
    let files = [
        ("grown", 5_000, 4_000),
        ("same", 5_000, 5_000),
        ("short", 4_000, 8_000),
    ];
    for (name, size, says) in files {
        for (folder, large) in [("small", 0), ("large", LARGE)] {
            let path = format!("/srv/{folder}/{name}");
            write(&web, &path, vec![1; large + size]);
            web.change(&path, |file| file.says = Some((large + says) as u64));
            write(&db, &format!("/old/{folder}/{name}"), "old");
        }
    }
    db.make_folder("/new");
    let app = App::new([("web", &web), ("db", &db)]);

    for folder in ["small", "large"] {
        let source = format!("web/srv/{folder}");
        let over = app.copy([&*source], "db/old", Overwrite).await;
        let there = app.copy([&*source], "db/new", Overwrite).await;
        let down = app
            .download([&*format!("/srv/{folder}")], "down", Skip)
            .await;

        let changed = [("grown", RemoteChanged), ("short", RemoteChanged)];
        assert_eq!(over.problems(), changed, "{folder}");
        assert_eq!(db.read(&format!("/old/{folder}/grown")), b"old");
        assert_eq!(db.read(&format!("/old/{folder}/short")), b"old");
        for done in [there, down] {
            assert_eq!(done.problems(), changed[1..], "{folder}");
            assert_eq!(done.notes(), [("grown", SourceGrew)], "{folder}");
        }
        assert_eq!(db.names(&format!("/new/{folder}")), ["grown", "same"]);
        assert_eq!(app.names(&format!("down/{folder}")), ["grown", "same"]);
    }
}

/// Some servers make it up as long as somebody reads it.
#[tokio::test]
async fn a_file_that_does_not_end_is_given_up() {
    let web = that_copies_nothing_itself(TestServerOptions::default());
    write(&web, "/srv/endless", vec![0; (64 << 20) + 1]);
    web.change("/srv/endless", |file| file.says = Some(0));
    web.make_folder("/backup");
    let app = App::new([("web", &web)]);

    let there = app.copy(["web/srv/endless"], "web/backup", Overwrite);
    let there = there.await;
    let down = app.download(["/srv/endless"], "down", Skip).await;

    for done in [there, down] {
        assert_eq!(done.problems(), [("endless", SizeUnknown)]);
    }
    assert_eq!(web.names("/backup"), [""; 0]);
    assert_eq!(app.names("down"), [""; 0]);
}

/// Another file in its place would belong to somebody else, and nobody would
/// know.
#[tokio::test]
async fn a_file_whose_owner_or_permissions_nobody_tells_stays_the_same_one() {
    for hides in [&["owner"][..], &["mode"]] {
        let server = TestServer::start(TestServerOptions {
            hides,
            ..Default::default()
        });
        server.write("/srv/a.txt", "old");
        server.change("/srv/a.txt", |file| {
            (file.mode, file.uid, file.gid) = (0o100_646, OTHER, OTHER);
        });
        let app = App::new([("web", &server)]);

        let done = app.upload([app.file("a.txt", "new")], "/srv", Overwrite);

        assert_eq!(done.await.job.status, CopyStatus::Succeeded);
        let file = server.inode("/srv/a.txt").unwrap();
        assert_eq!((&*file.data, file.mode), (&b"new"[..], 0o100_646));
        assert_eq!((file.uid, file.gid), (OTHER, OTHER), "{hides:?}");
        assert_eq!(server.names("/srv"), ["a.txt"]);
    }
}

/// The draft of the protocol and OpenSSH have the two paths in another order.
#[tokio::test]
async fn a_server_that_takes_a_new_link_for_its_target_gets_none() {
    let server = TestServer::start(TestServerOptions {
        links_the_other_way: true,
        ..Default::default()
    });
    server.link("/srv/far", "/gone");
    server.link("/srv/near", "site");
    server.link("/srv/there", "/lost");
    server.link("/backup/there", "/old");
    let app = App::new([("web", &server)]);

    let sources = ["web/srv/far", "web/srv/near", "web/srv/there"];
    let done = app.copy(sources, "web/backup", Overwrite).await;

    let why = ["far", "near", "there"].map(|name| (name, UnsupportedProvider));
    assert_eq!(done.problems(), why);
    assert_eq!(server.names("/"), ["backup", "srv"]);
    assert_eq!(server.names("/backup"), ["there"]);
    let there = server.inode("/backup/there").unwrap();
    assert_eq!(there.target().unwrap(), b"/old");
}

/// It comes there while the app makes its own.
#[tokio::test]
async fn a_link_of_somebody_else_is_not_removed_when_the_own_one_is_missing() {
    for (links_the_other_way, request, reason) in [
        (false, "readlink /backup/a", RemoteChanged),
        (true, "symlink ", UnsupportedProvider),
    ] {
        let server = TestServer::start(TestServerOptions {
            links_the_other_way,
            ..Default::default()
        });
        server.link("/srv/a", "site");
        server.make_folder("/backup");
        let app = App::new([("web", &server)]);
        server.when(request, 1, |server| server.link("/backup/a", "/theirs"));

        let done = app.copy(["web/srv/a"], "web/backup", Overwrite).await;

        assert_eq!(done.problems(), [("a", reason)]);
        let there = server.inode("/backup/a").unwrap();
        assert_eq!(there.target().unwrap(), b"/theirs");
        assert_eq!(server.names("/backup"), ["a"]);
        assert_eq!(server.names("/"), ["backup", "srv"]);
    }
}

/// How a server takes the two paths is only tried out once, with names of the
/// app.
#[tokio::test]
async fn a_link_that_only_tries_something_out_does_not_stay_unnoticed() {
    for (links_the_other_way, reason) in [(false, AccessDenied), (true, UnsupportedProvider)] {
        let server = TestServer::start(TestServerOptions {
            links_the_other_way,
            ..Default::default()
        });
        server.link("/srv/a", "site");
        server.make_folder("/backup");
        let app = App::new([("web", &server)]);
        server.when("readlink /backup/.projectpane-", 1, |server| {
            server.change("/backup", |folder| folder.mode = 0o040_555);
        });

        let done = app.copy(["web/srv/a"], "web/backup", Overwrite).await;

        let names = server.names("/backup");
        let [part] = &names[..] else {
            panic!("{names:?}");
        };
        assert_eq!(done.problems(), [(&**part, PartLeft), ("a", reason)]);
    }
}

// --------------------------------------------- what is copied changes meanwhile

/// Everything that is copied from this one goes through the app.
fn that_copies_nothing_itself(options: TestServerOptions) -> TestServer {
    TestServer::start(TestServerOptions {
        no_copy_data: true,
        ..options
    })
}

/// It ends in the middle of a piece, or a whole piece is missing.
#[tokio::test]
async fn a_file_that_ends_before_it_should_replaces_nothing() {
    for no_end in [false, true] {
        let web = that_copies_nothing_itself(TestServerOptions {
            no_end,
            ..Default::default()
        });
        let db = server(Login::Open);
        for (name, size, missing) in [("large", LARGE, 300_000), ("small", 4_096, 4_096)] {
            write(&web, &format!("/srv/{name}"), vec![1; size]);
            web.change(&format!("/srv/{name}"), |file| {
                file.says = Some((size + missing) as u64);
            });
            for server in [&web, &db] {
                write(server, &format!("/backup/{name}"), "old");
            }
        }
        let app = App::new([("web", &web), ("db", &db)]);
        let sources = ["web/srv/large", "web/srv/small"];

        let there = app.copy(sources, "web/backup", Overwrite).await;
        let over = app.copy(sources, "db/backup", Overwrite).await;
        let down = app.download(["/srv/large", "/srv/small"], "down", Skip);

        let why = [("large", RemoteChanged), ("small", RemoteChanged)];
        for done in [there, over, down.await] {
            assert_eq!(done.problems(), why, "{no_end}");
        }
        for server in [&web, &db] {
            assert_eq!(server.names("/backup"), ["large", "small"]);
            for name in ["large", "small"] {
                assert_eq!(server.read(&format!("/backup/{name}")), b"old");
            }
        }
        assert_eq!(app.names("down"), [""; 0]);
    }
}

/// Another way to copy a file, and what is copied there. The app is only at the
/// third piece of it when `change` is called.
struct Way<'a> {
    app: &'a App,
    /// Has the source, unless that is on this PC.
    server: &'a TestServer,
    request: &'static str,
    source: &'static str,
    target: &'static str,
    size: usize,
}

/// More than the server copies with one request.
const VERY_LARGE: usize = 18_000_000;

impl Way<'_> {
    /// Copies `a.bin` to where another one is, or none.
    async fn copy(&self, is_there: bool, change: fn(&mut Vec<u8>)) -> (Done, Vec<u8>) {
        let Self {
            app,
            server,
            request,
            source,
            target,
            size,
        } = self;
        for (folder, is_here) in [("/srv", true), ("/backup", is_there)] {
            let path = format!("{folder}/a.bin");
            let _ = server.disk().remove(path.as_bytes(), false);
            server.make_folder(folder);
            if is_here {
                let content = if folder == "/srv" { *size } else { 3 };
                write(server, &path, vec![1; content]);
            }
        }
        let _ = std::fs::remove_dir_all(app.pc("down"));
        let here = app.file("a.bin", vec![1; *size]);
        let number = if request.starts_with("copy-data") {
            2
        } else {
            3
        };
        let changed = here.clone();
        server.when(request, number, move |server| {
            server.change("/srv/a.bin", |file| {
                change(&mut file.data);
                file.time = BEFORE + 1;
            });
            // Never without all that was there, as if it were emptied first.
            let mut content = std::fs::read(&changed).unwrap();
            change(&mut content);
            let mut file = std::fs::File::options().write(true).open(&changed);
            let file = file.as_mut().unwrap();
            file.write_all(&content).unwrap();
            file.set_len(content.len() as u64).unwrap();
        });
        let request = match (source.is_empty(), target.is_empty()) {
            (true, _) => app.up([here], target),
            (_, true) => app.down([*source], "down"),
            _ => app.over([&*format!("web{source}")], &format!("web{target}")),
        };
        let choice = if target.is_empty() { Skip } else { Overwrite };
        let done = app.run(request, choice).await;
        let copy = match target.is_empty() {
            true => std::fs::read(app.pc("down/a.bin")).unwrap_or_default(),
            false => {
                let copy = server.inode(&format!("{target}/a.bin"));
                copy.map(|file| file.data).unwrap_or_default()
            }
        };
        (done, copy)
    }
}

/// All ways to copy a file, with why it fails when the file has changed.
async fn in_all_ways(check: impl AsyncFn(&Way<'_>, FaultCode)) {
    let streams = that_copies_nothing_itself(TestServerOptions::default());
    let copies = server(Login::Open);
    let through = App::new([("web", &streams)]);
    let there = App::new([("web", &copies)]);
    let read = Way {
        app: &through,
        server: &streams,
        request: "read /srv/a.bin",
        source: "/srv/a.bin",
        target: "/backup",
        size: LARGE,
    };
    check(&read, RemoteChanged).await;
    let down = Way { target: "", ..read };
    check(&down, RemoteChanged).await;
    let up = Way {
        request: "write /backup/.projectpane-",
        source: "",
        target: "/backup",
        ..down
    };
    check(&up, StaleRequest).await;
    let by_itself = Way {
        app: &there,
        server: &copies,
        request: "copy-data /srv/a.bin",
        source: "/srv/a.bin",
        size: VERY_LARGE,
        ..up
    };
    check(&by_itself, RemoteChanged).await;
}

/// Some of the pieces would be of the old content, and some of the new one.
#[tokio::test]
async fn a_file_that_is_rewritten_between_two_pieces_is_not_copied() {
    in_all_ways(async |way, why| {
        for is_there in [true, false] {
            let (done, copy) = way.copy(is_there, |data| data.fill(2)).await;

            assert_eq!(done.problems(), [("a.bin", why)], "{}", way.request);
            let old = if is_there && !way.target.is_empty() {
                3
            } else {
                0
            };
            assert_eq!(copy, vec![1; old], "{}", way.request);
            assert_eq!(way.server.names("/backup").len(), usize::from(is_there));
        }
    })
    .await;
}

/// Such as a log. Nobody can say of it when it is whole.
#[tokio::test]
async fn a_new_copy_of_a_file_that_grows_meanwhile_ends_where_that_ended_at_first() {
    in_all_ways(async |way, _| {
        let (done, copy) = way.copy(false, |data| data.extend(vec![2; 5_000])).await;

        assert_eq!(done.problems(), [], "{}", way.request);
        assert_eq!(done.notes(), [("a.bin", SourceGrew)], "{}", way.request);
        assert!(copy == vec![1; way.size], "{}: {}", way.request, copy.len());
    })
    .await;
}

#[tokio::test]
async fn a_file_that_grows_while_it_is_copied_replaces_nothing() {
    in_all_ways(async |way, why| {
        if way.target.is_empty() {
            return;
        }
        let (done, copy) = way.copy(true, |data| data.extend(vec![2; 5_000])).await;

        assert_eq!(done.problems(), [("a.bin", why)], "{}", way.request);
        assert_eq!(copy, [1; 3], "{}", way.request);
        assert_eq!(way.server.names("/backup"), ["a.bin"]);
    })
    .await;
}

/// What it was at first can be something else by now, also when it only seems to
/// have grown.
#[tokio::test]
async fn a_small_file_that_grows_while_it_is_read_is_no_other_one_for_that() {
    let db = server(Login::Open);
    let web = that_copies_nothing_itself(TestServerOptions::default());
    write(&db, "/srv/log", "old");
    let app = App::new([("web", &web), ("db", &db)]);
    let grows = || {
        write(&web, "/srv/log", "one ");
        web.when("read /srv/log", 1, |web| {
            web.change("/srv/log", |file| {
                file.data.extend(b"two ");
                file.time += 1;
            });
        });
    };

    grows();
    let down = app.download(["/srv/log"], "down", Skip).await;
    grows();
    let over = app.copy(["web/srv/log"], "db/srv", Overwrite).await;

    assert_eq!(
        (down.problems(), down.notes()),
        (vec![], vec![("log", SourceGrew)])
    );
    assert_eq!(app.read("down/log"), b"one ");
    assert_eq!(over.problems(), [("log", RemoteChanged)]);
    assert_eq!(db.read("/srv/log"), b"old");
}

/// Then nothing would be written into the file that is there. But this has read
/// some of the old content and some of the new one.
#[tokio::test]
async fn a_file_is_not_the_same_when_it_changes_while_it_is_compared() {
    let web = that_writes_in_place();
    let db = server(Login::Open);
    for server in [&web, &db] {
        write(server, "/srv/a.bin", vec![1; LARGE]);
    }
    let app = App::new([("web", &web), ("db", &db)]);
    db.when("read /srv/a.bin", 4, |db| {
        db.change("/srv/a.bin", |file| {
            (file.data[0], file.time) = (2, BEFORE + 1)
        });
    });

    let done = app.copy(["db/srv/a.bin"], "web/srv", Overwrite).await;

    assert_eq!(done.problems(), [("a.bin", RemoteChanged)]);
    assert!(web.read("/srv/a.bin") == vec![1; LARGE]);
}

/// The last look at what is copied takes long, and somebody saves the file that
/// is there meanwhile.
#[tokio::test]
async fn a_file_that_changes_shortly_before_it_goes_is_not_replaced() {
    for no_posix_rename in [false, true] {
        let web = TestServer::start(TestServerOptions {
            no_posix_rename,
            ..Default::default()
        });
        // It has the same disk, but is slower.
        let slow = web.beside(TestServerOptions::default());
        write(&web, "/srv/a.bin", vec![1; LARGE]);
        write(&web, "/backup/a.bin", "old");
        let app = App::new([("web", &web), ("slow", &slow)]);
        slow.when("fstat /srv/a.bin", 2, |slow| {
            thread::sleep(Duration::from_millis(500));
            write(slow, "/backup/a.bin", "of somebody else");
        });

        let done = app.copy(["slow/srv/a.bin"], "web/backup", Overwrite).await;

        assert_eq!(done.problems(), [("a.bin", RemoteChanged)]);
        assert_eq!(web.read("/backup/a.bin"), b"of somebody else");
        assert_eq!(web.names("/backup"), ["a.bin"]);
    }
}

/// Everything is in the new one by then, and it gets its time and permissions.
#[tokio::test]
async fn a_file_that_changes_while_the_new_one_is_finished_is_not_replaced() {
    let server = server(Login::Open);
    write(&server, "/srv/a.txt", "old");
    let app = App::new([("web", &server)]);
    server.when("fsetstat /srv/.projectpane-", 2, |server| {
        write(server, "/srv/a.txt", "of somebody else");
        sleep_a_moment();
    });

    let done = app.upload([app.file("a.txt", "new")], "/srv", Overwrite);

    assert_eq!(done.await.problems(), [("a.txt", RemoteChanged)]);
    assert_eq!(server.read("/srv/a.txt"), b"of somebody else");
    assert_eq!(server.names("/srv"), ["a.txt"]);
}

/// Both looks at the path show the right file, but it is another one that is
/// open.
#[tokio::test]
async fn nothing_goes_into_a_file_that_was_there_only_for_a_moment() {
    let server = that_writes_in_place();
    write(&server, "/srv/a.txt", "old");
    write(&server, "/data/a.txt", "theirs");
    let app = App::new([("web", &server)]);
    server.when("open /srv/a.txt", 1, |server| {
        server.put_a_link("/srv/a.txt", "/data/a.txt");
        server.when("lstat /srv/a.txt", 1, |server| {
            let (old, path) = (b"/srv/a.txt.old", b"/srv/a.txt");
            server.disk().rename(old, path, true).unwrap();
        });
    });

    let done = app.upload([app.file("a.txt", "new")], "/srv", Overwrite);

    assert!(is_whole(&done.await));
    assert_eq!(server.read("/data/a.txt"), b"theirs");
    assert_eq!(server.read("/srv/a.txt"), b"new");
}

/// There is no way back once something is written into the old file.
#[tokio::test]
async fn a_file_that_is_written_in_place_stays_as_it_was_when_the_new_one_ends_too_early() {
    let web = that_writes_in_place();
    let db = server(Login::Open);
    write(&web, "/srv/a.txt", "old");
    write(&db, "/srv/a.txt", "a new one");
    db.change("/srv/a.txt", |file| file.says = Some(500));
    let app = App::new([("web", &web), ("db", &db)]);

    let done = app.copy(["db/srv/a.txt"], "web/srv", Overwrite).await;

    assert_eq!(done.problems(), [("a.txt", RemoteChanged)]);
    assert_eq!(web.read("/srv/a.txt"), b"old");
}

#[tokio::test]
async fn a_file_that_is_written_in_place_stays_as_it_was_when_the_new_one_grows() {
    let server = that_writes_in_place();
    write(&server, "/srv/a.bin", vec![0; LARGE]);
    let app = App::new([("web", &server)]);
    let file = app.file("a.bin", vec![1; LARGE]);
    // Both look the same, so they are compared before anything is written.
    set_time(&file, BEFORE.into());
    let grows = file.clone();
    server.when("read /srv/a.bin", 1, move |_| {
        let mut file = fs::OpenOptions::new().append(true).open(&grows).unwrap();
        file.write_all(b"more").unwrap();
    });

    let done = app.upload([file], "/srv", Overwrite).await;

    assert_eq!(done.problems(), [("a.bin", StaleRequest)]);
    assert!(server.read("/srv/a.bin") == vec![0; LARGE]);
}

/// Both have the same size and time, so they are compared first, and that can
/// take long.
#[tokio::test]
async fn a_file_that_changes_while_it_is_compared_is_left_alone() {
    let server = that_writes_in_place();
    write(&server, "/srv/a.txt", "old");
    let app = App::new([("web", &server)]);
    let file = app.file("a.txt", "new");
    set_time(&file, BEFORE.into());
    server.when("read /srv/a.txt", 1, |server| {
        server.write("/srv/a.txt", "of somebody else");
    });

    let done = app.upload([file], "/srv", Overwrite).await;

    assert_eq!(done.problems(), [("a.txt", RemoteChanged)]);
    assert_eq!(server.read("/srv/a.txt"), b"of somebody else");
}

/// Somebody files the old one away meanwhile, and leaves a link to it where it
/// was. So what is found there has the same size and time.
#[tokio::test]
async fn nothing_goes_through_a_link_that_comes_while_a_file_is_compared() {
    // The last piece that is compared, and the moment when it is opened to be
    // written.
    for (moment, number, is_same) in [
        ("read /srv/a.bin", 4, false),
        ("read /srv/a.bin", 4, true),
        ("open /srv/a.bin", 2, false),
    ] {
        let server = that_writes_in_place();
        let old = vec![1; LARGE];
        write(&server, "/srv/a.bin", &old);
        let app = App::new([("web", &server)]);
        let mut new = old.clone();
        new[LARGE - 1] = if is_same { 1 } else { 2 };
        let file = app.file("a.bin", new);
        set_time(&file, BEFORE.into());
        server.when(moment, number, |server| {
            server.put_a_link("/srv/a.bin", "/srv/a.bin.old");
        });

        let done = app.upload([file], "/srv", Overwrite).await;

        let what = format!("{moment} {is_same}");
        assert!(server.read("/srv/a.bin.old") == old, "{what}");
        assert_eq!(done.problems(), [("a.bin", RemoteChanged)], "{what}");
        assert_eq!(count(&server, "write "), 0, "{what}");
    }
}

#[tokio::test]
async fn a_file_that_can_be_empty_by_now_is_told_as_partial() {
    let server = that_writes_in_place();
    write(&server, "/srv/a.txt", "an old one");
    let app = App::new([("web", &server)]);
    let file = app.file("a.txt", "new");
    server.when("truncate /srv/a.txt", 1, |server| server.drop_connections());

    let done = app.upload([file], "/srv", Overwrite).await;

    assert_eq!(done.problems(), [("a.txt", PartlyWritten)]);
    assert_eq!(server.read("/srv/a.txt"), b"");
}

#[tokio::test]
async fn a_file_that_is_written_in_place_is_told_as_partial_when_the_new_one_changes() {
    let server = that_writes_in_place();
    write(&server, "/srv/a.bin", "old");
    let app = App::new([("web", &server)]);
    let file = app.file("a.bin", vec![1; LARGE]);
    let changed = file.clone();
    server.when("write /srv/a.bin", 3, move |_| {
        std::fs::write(&changed, vec![2; LARGE]).unwrap();
    });

    let done = app.upload([file], "/srv", Overwrite).await;

    assert_eq!(done.problems(), [("a.bin", PartlyWritten)]);
}

/// The results are gone with the app, and nothing else tells of such a file.
#[tokio::test]
async fn closing_waits_for_somebody_to_hear_of_a_file_that_is_not_whole() {
    for by_closing in [true, false] {
        // Nobody knows whose file it is, so nothing else takes its place.
        let server = TestServer::start(TestServerOptions {
            hides: &["owner"],
            ..Default::default()
        });
        write(&server, "/srv/a.bin", "old");
        let app = App::new([("web", &server)]);
        let file = app.file("a.bin", vec![1; LARGE]);
        let jobs = app.jobs.clone();
        server.when("write /srv/a.bin", 3, move |server| match by_closing {
            true => jobs.close(true),
            false => server.drop_connections(),
        });

        let done = app.upload([file], "/srv", Overwrite).await;
        app.jobs.close(false);

        assert_eq!(done.problems(), [("a.bin", PartlyWritten)]);
        assert!(app.jobs.has_unclear(), "{by_closing}");
    }
}

#[tokio::test]
async fn closing_needs_nobody_when_a_cancelled_upload_leaves_nothing() {
    let server = server(Login::Open);
    write(&server, "/srv/a.bin", "old");
    let app = App::new([("web", &server)]);
    let file = app.file("a.bin", vec![1; LARGE]);
    let jobs = app.jobs.clone();
    server.when("write /srv/.projectpane-", 3, move |_| jobs.close(true));

    let done = app.upload([file], "/srv", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Cancelled);
    assert_eq!(server.names("/srv"), ["a.bin"]);
    assert_eq!(server.read("/srv/a.bin"), b"old");
    assert!(!app.jobs.has_unclear());
}

/// What was looked at for the question is no measure for that.
#[tokio::test]
async fn a_file_that_has_changed_since_the_question_is_copied_as_it_is_now() {
    let server = server(Login::Open);
    let sizes = [
        ("emptied", 10, 0),
        ("filled", 0, 10),
        ("grown", 10, 2_000),
        ("into-large", 10, LARGE),
        ("into-small", LARGE, 10),
        ("large", LARGE, LARGE + 1),
        ("rewritten", 10, 10),
        ("shrunk", 2_000, 10),
    ];
    for (name, size, _) in sizes {
        write(&server, &format!("/srv/site/{name}"), vec![1; size]);
    }
    let app = App::new([("web", &server)]);
    for (name, size, _) in sizes {
        app.file(&format!("site/{name}"), vec![1; size]);
    }
    let up = app.up([app.pc("site")], "/up");
    server.make_folder("/up");
    server.make_folder("/backup");
    let down = app.down(["/srv/site"], "down");
    let there = app.over(["web/srv/site"], "web/backup");
    let plans = [
        app.plan(up).await.unwrap(),
        app.plan(down).await.unwrap(),
        app.plan(there).await.unwrap(),
    ];

    for (name, _, size) in sizes {
        server.change(&format!("/srv/site/{name}"), |file| {
            (file.data, file.time) = (vec![2; size], BEFORE + 1);
        });
        app.file(&format!("site/{name}"), vec![2; size]);
    }
    for plan in &plans {
        let done = app.start(plan, Skip).await;
        assert_eq!((done.problems(), done.notes()), (vec![], vec![]));
    }

    for (name, _, size) in sizes {
        let new = vec![2; size];
        assert!(server.read(&format!("/up/site/{name}")) == new, "{name}");
        assert!(
            server.read(&format!("/backup/site/{name}")) == new,
            "{name}"
        );
        assert!(app.read(&format!("down/site/{name}")) == new, "{name}");
    }
}

/// Such as those that Linux makes up when somebody reads them.
#[tokio::test]
async fn a_file_that_does_not_say_how_large_it_is_is_copied_up_to_its_end() {
    for hides in [&[][..], &["size"]] {
        let server = TestServer::start(TestServerOptions {
            hides,
            ..Default::default()
        });
        for (name, size) in [("large", LARGE), ("nothing", 0), ("small", 5_000)] {
            write(&server, &format!("/srv/{name}"), vec![1; size]);
            server.change(&format!("/srv/{name}"), |file| file.says = Some(0));
        }
        server.make_folder("/backup");
        let app = App::new([("web", &server)]);

        let sources = ["web/srv/large", "web/srv/nothing", "web/srv/small"];
        let there = app.copy(sources, "web/backup", Overwrite).await;
        let sources = ["/srv/large", "/srv/nothing", "/srv/small"];
        let down = app.download(sources, "down", Skip).await;

        for done in [there, down] {
            assert_eq!(done.problems(), [], "{hides:?}");
        }
        for (name, size) in [("large", LARGE), ("nothing", 0), ("small", 5_000)] {
            let whole = vec![1; size];
            assert!(server.read(&format!("/backup/{name}")) == whole, "{name}");
            assert!(app.read(&format!("down/{name}")) == whole, "{name}");
        }
    }
}

/// An answer with nothing in it does not say that this is the end.
#[tokio::test]
async fn an_empty_answer_is_only_an_end_where_one_is_expected() {
    let server = that_copies_nothing_itself(TestServerOptions {
        no_end: true,
        ..Default::default()
    });
    for (name, size) in [("nothing", 0), ("small", 10), ("unknown", 5_000)] {
        write(&server, &format!("/srv/{name}"), vec![1; size]);
    }
    server.change("/srv/unknown", |file| file.says = Some(0));
    let app = App::new([("web", &server)]);

    let sources = ["/srv/nothing", "/srv/small", "/srv/unknown"];
    let done = app.download(sources, "down", Skip).await;

    assert_eq!(done.problems(), [("unknown", ProtocolError)]);
    assert_eq!(app.names("down"), ["nothing", "small"]);
    assert_eq!(app.read("down/small"), [1; 10]);
}

/// The disk was full, and the server only finds that out now.
#[tokio::test]
async fn a_file_that_is_shorter_once_it_is_closed_replaces_nothing() {
    let server = server(Login::Open);
    write(&server, "/srv/a.txt", "old");
    let app = App::new([("web", &server)]);
    let file = app.file("a.txt", "a new one");
    server.when("close /srv/.projectpane-", 1, |server| {
        let part = server.names("/srv").remove(0);
        server.change(&format!("/srv/{part}"), |file| file.data.truncate(4));
    });

    let done = app.upload([file], "/srv", Overwrite).await;

    assert_eq!(done.problems(), [("a.txt", IoError)]);
    assert_eq!(server.read("/srv/a.txt"), b"old");
    assert_eq!(server.names("/srv"), ["a.txt"]);
}

/// It can have been asked for too much at once.
#[tokio::test]
async fn a_folder_is_whole_when_the_server_tells_its_names_at_the_second_time() {
    let server = server(Login::Open);
    for n in 0..250 {
        write(&server, &format!("/srv/site/{n}"), "x");
    }
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);

    server.leave_out_names(2, false);
    let copied = app.copy(["web/srv/site"], "web/backup", Overwrite).await;
    server.leave_out_names(2, false);
    let fetched = app.download(["/srv/site"], "down", Skip).await;
    server.leave_out_names(2, false);
    let changed = set_mode(&app, ["web/srv/site"], 0o020, 0, true).await;
    let changed = changed.unwrap();
    server.leave_out_names(2, false);
    let deleted = delete(&app, ["web/srv/site"]).await.unwrap();

    for done in [&copied, &fetched, &changed, &deleted] {
        assert_eq!(done.problems(), []);
        assert!(is_whole(done));
    }
    assert_eq!(server.names("/backup/site").len(), 250);
    assert_eq!(app.names("down/site").len(), 250);
    assert_eq!(server.names("/srv"), [""; 0]);
}

/// The names before that and after it are there.
#[tokio::test]
async fn a_folder_is_not_whole_when_the_server_fails_to_tell_some_of_its_names() {
    let server = server(Login::Open);
    let site = || {
        for n in 0..250 {
            write(&server, &format!("/srv/site/{n}"), "x");
        }
    };
    site();
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);
    let why = [("site", IoError)];

    server.leave_out_names(2, true);
    let copied = app.copy(["web/srv/site"], "web/backup", Overwrite).await;
    let fetched = app.download(["/srv/site"], "down", Skip).await;
    let changed = set_mode(&app, ["web/srv/site"], 0o020, 0, true).await;
    let deleted = delete(&app, ["web/srv/site"]).await;

    assert_eq!(copied.problems(), why);
    assert_eq!(fetched.problems(), why);
    assert_eq!(changed.unwrap().problems(), why);
    assert_eq!(deleted.unwrap().problems(), why);
    assert_eq!(server.names("/backup"), [""; 0]);
    assert_eq!(app.names("down"), [""; 0]);
    assert!(server.names("/srv/site").len() >= 100);
}

// -------------------------------------------- permissions, times and addresses

/// It refuses to change them, or says that it has and does nothing.
#[tokio::test]
async fn what_a_copy_loses_besides_its_content_is_told() {
    for changes in [Changes::Refused, Changes::Ignored] {
        let server = TestServer::start(TestServerOptions {
            changes,
            ..Default::default()
        });
        write(&server, "/srv/site/run.sh", "#!/bin/sh");
        server.change("/srv/site", |folder| folder.mode = 0o040_550);
        write(&server, "/srv/there", "new");
        write(&server, "/backup/there", "old");
        server.make_folder("/up");
        let app = App::new([("web", &server)]);
        let file = app.file("a.txt", "x");
        set_time(&file, BEFORE.into());

        let sources = ["web/srv/site", "web/srv/there"];
        let there = app.copy(sources, "web/backup", Overwrite).await;
        let up = app.upload([file], "/up", Overwrite).await;

        assert_eq!(there.job.status, CopyStatus::Succeeded);
        let lost = [
            ("run.sh", NotAllKept),
            ("site", NotAllKept),
            ("there", NotAllKept),
        ];
        assert_eq!(there.notes(), lost, "{changes:?}");
        assert_eq!(up.notes(), [("a.txt", NotAllKept)], "{changes:?}");
        assert_eq!(server.read("/backup/there"), b"new");
        assert_eq!(server.read("/backup/site/run.sh"), b"#!/bin/sh");
    }
}

/// The new folder gets the permissions of the one it is a copy of when it is
/// whole. Somebody has put a link in its place by then.
#[tokio::test]
async fn a_new_folder_that_becomes_a_link_does_not_open_the_one_it_leads_to() {
    let old = TestServerOptions {
        is_old: true,
        ..Default::default()
    };
    let other = TestServerOptions {
        no_openssh: true,
        ..Default::default()
    };
    // The last moment that can be noticed at each of them.
    for (options, last) in [
        (Default::default(), "lsetstat"),
        (old, "lsetstat"),
        (other, "lstat"),
    ] {
        let server = TestServer::start(options);
        server.make_folder("/srv/site");
        server.change("/srv/site", |folder| folder.mode = 0o040_777);
        for folder in ["/srv/app", "/backup", "/home/private"] {
            server.make_folder(folder);
        }
        server.change("/home/private", |folder| folder.mode = 0o040_700);
        let app = App::new([("web", &server)]);
        let sources = ["web/srv/site", "web/srv/app"];
        let plan = app.plan(app.over(sources, "web/backup")).await.unwrap();
        server.when(&format!("{last} /backup/site"), 1, |server| {
            server.put_a_link("/backup/site", "/home/private");
        });

        let done = app.start(&plan, Overwrite).await;

        // Nobody finds the copy there.
        assert_eq!(done.problems(), [("site", RemoteChanged)], "{last}");
        assert_eq!((done.notes(), is_whole(&done)), (vec![], false), "{last}");
        let counts = done.job.counts;
        assert_eq!((counts.changed, counts.failed), (1, 1), "{last}");
        let private = server.inode("/home/private").unwrap();
        assert_eq!(private.mode, 0o040_700, "{last}");
    }
}

#[tokio::test]
async fn a_new_folder_that_is_gone_at_the_end_is_not_told_as_copied() {
    let server = server(Login::Open);
    server.make_folder("/srv/site");
    server.change("/srv/site", |folder| folder.mode = 0o040_777);
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);
    let request = app.over(["web/srv/site"], "web/backup");
    let plan = app.plan(request).await.unwrap();
    server.when("lsetstat /backup/site", 1, |server| {
        server.disk().remove(b"/backup/site", true).unwrap();
    });

    let done = app.start(&plan, Overwrite).await;

    assert_eq!(done.problems(), [("site", NotFound)]);
    assert!(!is_whole(&done));
}

/// Until then its owner can do more in it than in the one it is a copy of.
#[tokio::test]
async fn a_folder_that_has_not_got_its_permissions_is_not_a_whole_copy() {
    for (is_lost, status, missing) in [
        (false, CopyStatus::Cancelled, &["site"][..]),
        (true, CopyStatus::Failed, &["inner", "site"]),
    ] {
        let server = server(Login::Open);
        write(&server, "/srv/site/inner/a.txt", "x");
        for folder in ["/srv/site/inner", "/srv/site"] {
            server.change(folder, |folder| folder.mode = 0o040_555);
        }
        server.make_folder("/backup");
        let app = App::new([("web", &server)]);
        let request = app.over(["web/srv/site"], "web/backup");
        let plan = app.plan(request).await.unwrap();
        // The files are done, and the folder inside comes first.
        let (jobs, id) = (app.jobs.clone(), plan.id.clone());
        server.when(
            "lsetstat /backup/site/inner",
            1,
            move |server| match is_lost {
                true => server.drop_connections(),
                false => jobs.cancel(&id),
            },
        );

        let done = app.start(&plan, Overwrite).await;

        assert_eq!(server.read("/backup/site/inner/a.txt"), b"x");
        assert_eq!(done.job.status, status);
        assert_eq!(done.job.roots_completed, 0);
        let missing = missing.iter().map(|name| (*name, NotAllKept));
        assert_eq!(done.notes(), Vec::from_iter(missing), "{status:?}");
        assert_eq!(done.problems(), []);
    }
}

/// What is made in such a folder belongs to its group, also in the new ones.
#[tokio::test]
async fn a_new_folder_keeps_the_mark_that_it_has_from_the_one_above() {
    let server = server(Login::Open);
    write(&server, "/srv/site/a.txt", "x");
    server.change("/srv/site", |folder| folder.mode = 0o040_770);
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);
    server.when("open /backup/site/", 1, |server| {
        server.change("/backup/site", |folder| folder.mode |= 0o2_000);
    });

    let done = app.copy(["web/srv/site"], "web/backup", Overwrite).await;

    assert_eq!(done.notes(), []);
    assert_eq!(server.inode("/backup/site").unwrap().mode, 0o042_770);
}

/// `000` would be made up, and nobody could go into the folder.
#[tokio::test]
async fn permissions_that_nobody_tells_are_not_made_up() {
    let web = TestServer::start(TestServerOptions {
        bare_lists: true,
        ..Default::default()
    });
    let hides = web.beside(TestServerOptions {
        hides: &["mode"],
        ..Default::default()
    });
    let db = server(Login::Open);
    write(&web, "/srv/site/deep/a.txt", "x");
    web.change("/srv/site", |folder| folder.mode = 0o040_750);
    web.change("/srv/site/deep", |folder| folder.mode = 0o040_700);
    web.change("/srv/site/deep/a.txt", |file| file.mode = 0o100_640);
    write(&web, "/srv/b.txt", "x");
    db.make_folder("/backup");
    let app = App::new([("web", &web), ("hides", &hides), ("db", &db)]);

    let site = app.copy(["web/srv/site"], "db/backup", Overwrite).await;
    let file = app.copy(["hides/srv/b.txt"], "db/backup", Overwrite).await;

    assert_eq!((site.problems(), file.problems()), (vec![], vec![]));
    assert_eq!(site.notes(), [("deep", NotAllKept)]);
    assert_eq!(file.notes(), [("b.txt", NotAllKept)]);
    let mode = |path| db.inode(path).unwrap().mode;
    assert_eq!(mode("/backup/site"), 0o040_750);
    // Nobody else may see what others could not see before.
    assert_eq!(mode("/backup/site/deep"), 0o040_700);
    // That is told by the time that it is opened.
    assert_eq!(mode("/backup/site/deep/a.txt"), 0o100_640);
    assert_eq!(mode("/backup/b.txt"), 0o100_600);
}

/// It is not whole yet, and somebody can still close it to others meanwhile.
#[tokio::test]
async fn a_copy_is_closed_to_others_until_all_of_it_is_there() {
    let cases = [(false, false), (false, true), (true, false), (true, true)];
    for (is_there, makes_files_open) in cases {
        let server = that_copies_nothing_itself(TestServerOptions {
            makes_files_open,
            ..Default::default()
        });
        write(&server, "/srv/a.bin", vec![1; LARGE]);
        server.make_folder("/backup");
        if is_there {
            write(&server, "/backup/a.bin", "old");
            server.change("/backup/a.bin", |file| file.mode = 0o100_664);
        }
        let app = App::new([("web", &server)]);
        let modes = Arc::new(Mutex::new(Vec::new()));
        for number in 1..=4 {
            let modes = modes.clone();
            server.when("write /backup/.projectpane-", number, move |server| {
                let part = &server.names("/backup")[0];
                let part = server.inode(&format!("/backup/{part}")).unwrap();
                modes.lock().unwrap().push(part.mode & 0o077);
            });
        }

        let done = app.copy(["web/srv/a.bin"], "web/backup", Overwrite).await;

        assert_eq!((done.problems(), done.notes()), (vec![], vec![]));
        let modes = modes.lock().unwrap();
        assert_eq!(*modes, [0; 4], "{is_there} {makes_files_open}");
        let mode = if is_there { 0o100_664 } else { 0o100_644 };
        assert_eq!(server.inode("/backup/a.bin").unwrap().mode, mode);
    }
}

/// The new one would be open to those again who may not see the old one any
/// more.
#[tokio::test]
async fn a_file_that_is_closed_to_others_meanwhile_is_not_replaced() {
    for change in [(|file| file.mode = 0o100_600) as fn(&mut Inode), |file| {
        file.gid = OTHER
    }] {
        let server = server(Login::Open);
        write(&server, "/srv/a.txt", "old");
        server.change("/srv/a.txt", |file| file.mode = 0o100_664);
        let app = App::new([("web", &server)]);
        server.when("write /srv/.projectpane-", 1, move |server| {
            server.change("/srv/a.txt", change);
        });

        let done = app.upload([app.file("a.txt", "new")], "/srv", Overwrite);

        assert_eq!(done.await.problems(), [("a.txt", RemoteChanged)]);
        assert_eq!(server.read("/srv/a.txt"), b"old");
        assert_eq!(server.names("/srv"), ["a.txt"]);
    }
}

/// It has been given the permissions of the old one before anybody has looked
/// at that again.
#[tokio::test]
async fn a_new_content_is_never_open_to_those_who_may_not_see_the_old_one_any_more() {
    for content in [b"new".to_vec(), large()] {
        let server = server(Login::Open);
        write(&server, "/srv/a.txt", "old");
        server.change("/srv/a.txt", |file| file.mode = 0o100_664);
        let app = App::new([("web", &server)]);
        let open = Arc::<Mutex<Vec<String>>>::default();
        let seen = open.clone();
        server.when("write /srv/.projectpane-", 1, move |server| {
            server.change("/srv/a.txt", |file| file.mode = 0o100_600);
            sleep_a_moment();
            at_every_request(server, move |server| {
                let parts = all_in(server, "/srv/.projectpane-");
                if parts.iter().any(|(_, part)| part.mode & 0o077 != 0) {
                    let request = server.requests().pop().unwrap();
                    seen.lock().unwrap().push(request);
                }
            });
        });

        let done = app.upload([app.file("a.txt", &content)], "/srv", Overwrite);

        assert_eq!(done.await.problems(), [("a.txt", RemoteChanged)]);
        assert_eq!(server.read("/srv/a.txt"), b"old");
        assert_eq!(*open.lock().unwrap(), [""; 0]);
    }
}

/// Whoever it belongs to can read it. That is right once it is whole, and only
/// when it takes the place of a file that still belongs to them.
#[tokio::test]
async fn a_new_content_is_given_to_another_account_as_late_as_it_can_be() {
    for is_theirs in [true, false] {
        let server = server(Login::Open);
        server.disk().is_root = true;
        write(&server, "/etc/app.conf", "old");
        server.change("/etc/app.conf", |file| {
            (file.mode, file.uid, file.gid) = (0o100_640, OTHER, OTHER);
        });
        let app = App::new([("web", &server)]);
        let sizes = Arc::<Mutex<BTreeSet<usize>>>::default();
        let seen = sizes.clone();
        at_every_request(&server, move |server| {
            let parts = all_in(server, "/etc/.projectpane-").into_iter();
            let theirs = parts.filter(|(_, part)| part.uid == OTHER);
            let sizes = theirs.map(|(_, part)| part.data.len());
            seen.lock().unwrap().extend(sizes.filter(|size| *size > 0));
        });
        if !is_theirs {
            server.when("write /etc/.projectpane-", 2, |server| {
                server.change("/etc/app.conf", |file| file.uid = OTHER + 1);
                sleep_a_moment();
            });
        }

        let done = app.upload([app.file("app.conf", large())], "/etc", Overwrite);
        let done = done.await;

        let file = server.inode("/etc/app.conf").unwrap();
        let sizes = Vec::from_iter(sizes.lock().unwrap().iter().copied());
        if is_theirs {
            assert_eq!((done.problems(), done.notes()), (vec![], vec![]));
            assert!(file.data == large());
            assert_eq!((file.mode, file.uid, file.gid), (0o100_640, OTHER, OTHER));
            assert_eq!(sizes, [LARGE]);
        } else {
            assert_eq!(done.problems(), [("app.conf", RemoteChanged)]);
            assert_eq!(file.data, b"old");
            assert_eq!(sizes, [0; 0]);
        }
        assert_eq!(server.names("/etc"), ["app.conf"]);
    }
}

#[tokio::test]
async fn a_time_that_nobody_tells_is_not_made_up() {
    let server = TestServer::start(TestServerOptions {
        hides: &["time"],
        ..Default::default()
    });
    write(&server, "/srv/a.txt", "x");
    let app = App::new([("web", &server)]);

    let done = app.download(["/srv/a.txt"], "down", Skip).await;

    assert_eq!(done.problems(), []);
    assert_eq!(done.notes(), [("a.txt", NotAllKept)]);
}

/// Somebody has edited its address since the person was asked.
#[tokio::test]
async fn a_plan_is_not_carried_out_on_another_server_that_has_got_the_name() {
    let (old, new) = (server(Login::Open), server(Login::Open));
    for server in [&old, &new] {
        write(server, "/srv/a.txt", "there");
        server.make_folder("/backup");
    }
    let app = App::new([]);
    app.hub
        .save_server(saved("web", &old), false)
        .await
        .unwrap();
    let requests = [
        app.up([app.file("b.txt", "here")], "/srv"),
        app.down(["/srv/a.txt"], "down"),
        app.over(["web/srv/a.txt"], "web/backup"),
    ];
    let mut plans = Vec::new();
    for request in requests {
        plans.push(app.plan(request).await.unwrap());
    }
    app.hub.save_server(saved("web", &new), true).await.unwrap();
    let before = new.disk().all();

    for plan in &plans {
        let done = app.start(plan, Skip).await;
        assert_eq!(done.job.failure, Some(Fault::new(ServerChanged)));
        assert_eq!(done.job.status, CopyStatus::Failed);
        assert_eq!(done.outcomes, []);
    }
    assert_eq!(new.disk().all(), before);
    assert_eq!(app.names("down"), [""; 0]);
}

/// A file of that name belongs to somebody else there.
#[tokio::test]
async fn nothing_is_cleaned_up_on_another_server_that_has_got_the_name() {
    let (old, new) = (server(Login::Open), server(Login::Open));
    for server in [&old, &new] {
        server.make_folder("/srv");
    }
    let app = App::new([]);
    app.hub
        .save_server(saved("web", &old), false)
        .await
        .unwrap();
    let request = app.up([app.file("a.bin", vec![1; LARGE])], "/srv");
    let plan = app.plan(request).await.unwrap();
    old.when("write /srv/.projectpane-", 3, |server| server.stall());

    app.begin(&plan, Overwrite).unwrap();
    until(|| count(&old, "write /srv/.projectpane-") >= 3).await;
    app.hub.save_server(saved("web", &new), true).await.unwrap();
    old.go_on();
    let done = app.end(&plan.id).await;

    let part = old.names("/srv").remove(0);
    let why = [(&*part, PartLeft), ("a.bin", RemoteDisconnected)];
    assert_eq!(done.problems(), why);
    let requests = new.requests();
    assert!(!requests.iter().any(|it| it.contains(".projectpane-")));
}

// ----------------------------------------------- links that come up on this PC

/// The person looks at the question for a while.
#[tokio::test]
async fn a_folder_that_becomes_a_junction_after_the_plan_gives_nothing_else_away() {
    // In the chosen folder, and above it.
    for (place, secret) in [
        ("work/site/notes", "private"),
        ("work/site", "private"),
        ("work", "private"),
    ] {
        let server = server(Login::Open);
        server.make_folder("/srv");
        let app = App::new([("web", &server)]);
        app.file("work/site/notes/report.txt", "mine");
        app.file("work/site/large.bin", vec![1; LARGE]);
        let rest = "work/site/notes/report.txt".strip_prefix(place).unwrap();
        app.file(&format!("{secret}{rest}"), "secret");
        let rest = "work/site/large.bin".strip_prefix(place);
        if let Some(rest) = rest.filter(|rest| rest.starts_with('/')) {
            app.file(&format!("{secret}{rest}"), vec![2; LARGE]);
        }
        let plan = app.plan(app.up([app.pc("work/site")], "/srv"));
        let plan = plan.await.unwrap();

        swap_for_junction(&app.pc(place), &app.pc(secret));
        let done = app.start(&plan, Skip).await;

        let report = ("report.txt", UnsafeReparsePoint);
        let problems = done.problems();
        assert!(problems.contains(&report), "{place}: {problems:?}");
        for (path, _, inode) in server.disk().all() {
            let is_theirs = inode.data == b"secret" || inode.data.first() == Some(&2);
            assert!(!is_theirs, "{place}: {path}");
        }
    }
}

#[tokio::test]
async fn a_folder_that_becomes_a_junction_after_the_plan_gets_nothing() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "theirs");
    server.write("/srv/site/b.txt", "theirs");
    let app = App::new([("web", &server)]);
    app.file("elsewhere/mine.txt", "mine");
    let request = app.down(["/srv/a.txt", "/srv/site"], "work/down");
    // The folder itself, and one above it.
    for place in ["work/down", "work"] {
        let plan = app.plan(request.clone()).await.unwrap();
        fs::create_dir_all(app.pc("elsewhere/down")).unwrap();
        swap_for_junction(&app.pc(place), &app.pc("elsewhere"));

        let done = app.start(&plan, Skip).await;

        assert_eq!(done.job.status, CopyStatus::Failed);
        assert_eq!(done.sources(ItemStatus::Changed), [""; 0]);
        assert_eq!(app.names("elsewhere"), ["down", "mine.txt"], "{place}");
        assert_eq!(app.names("elsewhere/down"), [""; 0], "{place}");
        fs::remove_dir(app.pc(place)).unwrap();
        fs::rename(app.pc(&format!("{place}.old")), app.pc(place)).unwrap();
    }
}

/// It is empty until the first file comes, and then anybody can remove it.
#[tokio::test]
async fn a_new_folder_that_becomes_a_junction_before_its_file_comes_gets_nothing() {
    let server = server(Login::Open);
    for n in 0..100 {
        server.write(&format!("/srv/site/{n:02}/a.txt"), "theirs");
    }
    let app = App::new([("web", &server)]);
    app.file("elsewhere/mine.txt", "mine");
    let plan = app.plan(app.down(["/srv/site"], "down")).await.unwrap();
    // Not all of them go at once, so the last ones wait for the others then.
    server.when("open /srv/site/", 1, |server| server.stall());

    app.begin(&plan, Skip).unwrap();
    until(|| count(&server, "open /srv/site/") > 1).await;
    sleep(Duration::from_millis(200)).await;
    let folder = app.pc("down/site/99");
    fs::remove_dir(&folder).unwrap();
    junction(&folder, &app.pc("elsewhere"));
    server.go_on();
    let done = app.end(&plan.id).await;

    assert_eq!(done.problems(), [("a.txt", UnsafeReparsePoint)]);
    assert_eq!(app.names("elsewhere"), ["mine.txt"]);
    assert_eq!(app.read("down/site/98/a.txt"), b"theirs");
}

/// Otherwise the file could get its name in the place of another one, or
/// another one could be removed instead of it.
#[tokio::test]
async fn nobody_can_put_something_else_in_the_place_of_a_file_that_is_still_coming() {
    let server = server(Login::Open);
    server.write("/srv/large.bin", large());
    let app = App::new([("web", &server)]);
    let plan = app.plan(app.down(["/srv/large.bin"], "down"));
    let plan = plan.await.unwrap();
    server.when("read /srv/large.bin", 1, |server| server.stall());

    app.begin(&plan, Skip).unwrap();
    until(|| count(&server, "read /srv/large.bin") > 0).await;
    let part = app.names("down").remove(0);
    assert!(part.starts_with(".projectpane-"));
    let part = app.pc("down").join(part);

    assert!(fs::remove_file(&part).is_err());
    assert!(fs::rename(&part, app.pc("away")).is_err());
    assert!(fs::write(&part, "other").is_err());
    assert!(fs::rename(app.pc("down"), app.pc("away")).is_err());
    // It can be looked at.
    assert!(fs::read(&part).is_ok());
    server.go_on();
    let done = app.end(&plan.id).await;
    assert!(is_whole(&done));
    assert_eq!(app.names("down"), ["large.bin"]);
    assert!(app.read("down/large.bin") == large());
}

/// Something looks into a file. Windows 10 does not remove that from anywhere as
/// long as it does, but newer versions can.
struct Look(MEMORY_MAPPED_VIEW_ADDRESS);

// SAFETY: the address is only given back.
unsafe impl Send for Look {}

impl Look {
    fn into(path: &Path) -> Self {
        let file = fs::File::open(path).unwrap();
        // SAFETY: the handle belongs to a live file, and the system keeps what a
        // view needs when the mapping is closed.
        let view = unsafe {
            let file = HANDLE(file.as_raw_handle());
            let all = CreateFileMappingW(file, None, PAGE_READONLY, 0, 0, None).unwrap();
            let view = MapViewOfFile(all, FILE_MAP_READ, 0, 0, 0);
            CloseHandle(all).unwrap();
            view
        };
        assert!(!view.Value.is_null());
        Self(view)
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        // SAFETY: nobody has read there.
        let _ = unsafe { UnmapViewOfFile(self.0) };
    }
}

/// Nobody else would ever tell where it is. And nobody looks for one that is
/// gone.
#[tokio::test]
async fn a_part_file_on_this_pc_is_told_if_it_cannot_be_removed() {
    for (is_lost, status) in [(false, CopyStatus::Cancelled), (true, CopyStatus::Failed)] {
        let server = server(Login::Open);
        server.write("/srv/large.bin", large());
        let app = App::new([("web", &server)]);
        let plan = app.plan(app.down(["/srv/large.bin"], "down"));
        let plan = plan.await.unwrap();
        let look = Arc::<Mutex<Option<Look>>>::default();
        let (jobs, id) = (app.jobs.clone(), plan.id.clone());
        let (folder, looks) = (app.pc("down"), look.clone());
        // Something of it has arrived by then.
        server.when("read /srv/large.bin", 3, move |server| {
            let part = folder.join(names(&folder).remove(0));
            hold_until(|| fs::metadata(&part).is_ok_and(|part| part.len() > 0));
            *looks.lock().unwrap() = Some(Look::into(&part));
            match is_lost {
                true => server.drop_connections(),
                false => jobs.cancel(&id),
            }
        });

        let done = app.start(&plan, Skip).await;

        assert_eq!(done.job.status, status);
        let look = look.lock().unwrap().take();
        assert!(look.is_some());
        let left = app.names("down").into_iter();
        let left: Vec<_> = left.map(|part| app.pc("down").join(part)).collect();
        let told = done.outcomes.iter().filter(|it| it.3 == Some(PartLeft));
        let told: Vec<_> = told.map(|it| (PathBuf::from(&it.0), it.2)).collect();
        let failed = left.iter().map(|part| (part.clone(), ItemStatus::Failed));
        assert_eq!(told, failed.collect::<Vec<_>>());
        // The person can do it when nothing looks into it any more.
        drop(look);
        for part in left {
            let name = part.file_name().unwrap().to_str().unwrap();
            assert!(name.starts_with(".projectpane-"));
            fs::remove_file(part).unwrap();
        }
    }
}

// ---------------------------------------------------------- after a cancel

/// Everything on the server by its path, with the number of each file. Two names
/// of one file have the same.
type There = BTreeMap<String, (usize, Inode)>;

fn there(server: &ssh_server::Shared) -> There {
    let all = server.disk().all().into_iter();
    all.map(|(path, number, mut inode)| {
        if inode.is_folder() {
            // It changes with everything that changes in it.
            inode.time = 0;
        }
        (path, (number, inode))
    })
    .collect()
}

/// Everything on this PC, with what is in the files.
type Here = BTreeMap<String, Option<Vec<u8>>>;

fn here(app: &App) -> Here {
    let all = app.all_files().into_iter();
    all.map(|path| (path.to_string_lossy().into_owned(), fs::read(&path).ok()))
        .collect()
}

/// A file that the app is still writing, or the name of one.
fn is_part(path: &str) -> bool {
    path.contains(".projectpane-")
}

/// The paths of all that is not the same in both.
fn different<T: PartialEq>(one: &BTreeMap<String, T>, other: &BTreeMap<String, T>) -> Vec<String> {
    let paths: BTreeSet<_> = one.keys().chain(other.keys()).collect();
    let paths = paths.into_iter();
    paths
        .filter(|path| one.get(*path) != other.get(*path))
        .cloned()
        .collect()
}

/// Whether a request changes something, except that it takes away what the app
/// itself has left.
fn changes_something(request: &str) -> bool {
    let (kind, paths) = request.split_once(' ').unwrap_or((request, ""));
    match kind {
        "remove" => !is_part(paths),
        // These are only opened to be made.
        "open" => is_part(paths),
        "write" | "truncate" | "copy-data" | "rename" | "posix-rename" | "hardlink" | "symlink"
        | "mkdir" | "rmdir" | "setstat" | "fsetstat" | "lsetstat" => true,
        _ => false,
    }
}

/// A job that was cancelled.
struct Cancelled {
    /// What was there at that moment.
    there: There,
    here: Here,
    /// What was asked of the server after it.
    asked: Vec<String>,
    /// It may not have begun.
    done: Option<Done>,
}

/// Cancels what `begin` begins at its first request, then at its second and so
/// on, while the answer to that is on its way. Only what has begun by then comes
/// to its end, nothing is left of what has not, and `check` is to see that the
/// job tells all of it. It gets what was on the server before the job.
/// `begin` calls the other function right before the requests that count.
async fn cancel_at_each_request(
    server: &TestServer,
    app: &App,
    reset: impl Fn(),
    begin: impl AsyncFn(String, &dyn Fn()),
    check: impl Fn(&There, &Done),
) {
    reset();
    let id = app.new_id();
    begin(id.clone(), &|| ()).await;
    assert_eq!(app.end(&id).await.job.status, CopyStatus::Succeeded);
    let (whole, whole_here) = (there(server), here(app));

    for number in 1.. {
        reset();
        let before = there(server);
        let (has_come, cancelled) = cancel_at(number, server, app, &begin).await;
        if !has_come {
            assert!(number > 5);
            return;
        }
        let Some(mut then) = cancelled else {
            continue;
        };
        let at = format!("cancelled at request {number}, after that {:?}", then.asked);

        // A file that is moved by a second name loses the old one, as it would be
        // at both places otherwise.
        let new_names = then.there.iter().filter(|it| it.0.starts_with("/backup/"));
        let moved: Vec<_> = new_names.map(|(_, file)| file.0).collect();
        let is_moved = |path: &str| {
            let file = then.there.get(path);
            path.starts_with("/srv/") && file.is_some_and(|file| moved.contains(&file.0))
        };
        let is_wrong = |request: &&String| {
            let is_old_name = request.strip_prefix("remove ").is_some_and(is_moved);
            changes_something(request) && !is_old_name
        };
        let wrong: Vec<_> = then.asked.iter().filter(is_wrong).collect();
        assert!(wrong.is_empty(), "{wrong:?} was asked: {at}");
        let gone = then.there.keys().filter(|it| is_part(it) || is_moved(it));
        let gone: BTreeSet<_> = gone.cloned().collect();
        then.there.retain(|path, _| !gone.contains(path));
        then.here.retain(|path, _| !is_part(path));
        let now = there(server);
        assert_eq!(different(&then.there, &now), [""; 0], "{at}");
        assert_eq!(different(&then.here, &here(app)), [""; 0], "{at}");

        let Some(done) = then.done else {
            assert_eq!(different(&before, &now), [""; 0], "{at}");
            continue;
        };
        println!("{at}");
        match done.job.roots_completed == done.job.roots_total {
            true => {
                assert_eq!(done.job.status, CopyStatus::Succeeded);
                assert_eq!(different(&shape(&whole), &shape(&now)), [""; 0]);
                assert_eq!(different(&whole_here, &here(app)), [""; 0]);
            }
            false => assert_eq!(done.job.status, CopyStatus::Cancelled),
        }
        check(&before, &done);
    }
}

/// Whether there were so many requests, and what has become of the job when it
/// did not end before the cancel.
async fn cancel_at(
    number: usize,
    server: &TestServer,
    app: &App,
    begin: &impl AsyncFn(String, &dyn Fn()),
) -> (bool, Option<Cancelled>) {
    const MARK: &str = "/after-the-cancel";
    // All jobs with a server use the same connection.
    let session = app
        .hub
        .transfer(&name("web"))
        .await
        .unwrap()
        .session
        .clone();
    let (is_held, is_over) = <(Arc<AtomicBool>, Arc<AtomicBool>)>::default();
    let arm = || {
        let (is_held, is_over) = (is_held.clone(), is_over.clone());
        server.when("", number, move |server| {
            // The next job can have the request with this number.
            if !is_over.load(SeqCst) {
                server.stall();
                is_held.store(true, SeqCst);
            }
        });
    };
    let id = app.new_id();
    let has_ended = || {
        let job = app.jobs.get(&id);
        job.is_ok_and(|job| !job.job.status.active())
    };
    let seen = Arc::<Mutex<Option<There>>>::default();
    let cancel = async {
        until(|| is_held.load(SeqCst) || has_ended()).await;
        is_over.store(true, SeqCst);
        if has_ended() {
            server.go_on();
            return None;
        }
        let now = seen.clone();
        server.when(&format!("lstat {MARK}"), 1, move |server| {
            *now.lock().unwrap() = Some(there(server));
        });
        app.jobs.cancel(&id);
        // The app has only this thread for its requests, so it sends none between
        // these two. What comes after this one was sent after the cancel.
        let mut mark = pin!(session.sftp.lstat(MARK));
        select! {
            biased;
            _ = &mut mark => {}
            () = ready(()) => {}
        }
        // What has begun on this PC comes to its end.
        sleep(Duration::from_millis(50)).await;
        let here = here(app);
        server.go_on();
        assert!(mark.await.is_err());
        Some(here)
    };
    let ((), here) = join!(begin(id.clone(), &arm), cancel);
    let has_come = is_held.load(SeqCst);
    let done = match app.jobs.get(&id) {
        Ok(_) => Some(app.end(&id).await),
        Err(_) => None,
    };
    let Some(here) = here else {
        return (has_come, None);
    };
    // Nothing may come later either.
    sleep(Duration::from_millis(50)).await;
    assert!(session.sftp.lstat("/at-the-end").await.is_err());
    let mut asked = server.requests();
    let mark = asked.iter().rposition(|it| it.ends_with(MARK));
    let asked = asked.split_off(mark.expect("the one right after the cancel") + 1);
    let there = seen.lock().unwrap().take().expect("what was there");
    let cancelled = Cancelled {
        there,
        here,
        asked,
        done,
    };
    (has_come, Some(cancelled))
}

/// What everybody sees of the files: their permissions and what is in them.
type Shape = BTreeMap<String, (u32, Vec<u8>)>;

fn shape(there: &There) -> Shape {
    let all = there.iter();
    all.map(|(path, (_, inode))| (path.clone(), (inode.mode, inode.data.clone())))
        .collect()
}

/// What has to be there when exactly that has happened which a job tells. `change`
/// does it with an item, from its source to where it is now.
fn as_told(before: Shape, done: &Done, change: impl Fn(&mut Shape, &str, &str)) -> Shape {
    let mut all = before;
    for (source, target, status, _) in &done.outcomes {
        if *status == ItemStatus::Changed {
            change(&mut all, source, target.as_deref().unwrap());
        }
    }
    all
}

/// The same for copies. Nobody knows what is in a file that is told as not whole.
fn is_as_told(
    server: &TestServer,
    before: &There,
    done: &Done,
    source: impl Fn(&str) -> (u32, Vec<u8>),
) {
    let change = |all: &mut Shape, from: &str, to: &str| {
        all.insert(on_web(to).to_owned(), source(from));
    };
    let mut told = as_told(shape(before), done, change);
    let mut now = shape(&there(server));
    for (_, target, status, reason) in &done.outcomes {
        match (status, reason) {
            (ItemStatus::Changed, _) => {}
            (ItemStatus::Failed, Some(PartlyWritten)) => {
                let target = on_web(target.as_deref().unwrap());
                assert!(told.remove(target).is_some() && now.remove(target).is_some());
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(different(&told, &now), [""; 0]);
}

/// The path of something on the server.
fn on_web(url: &str) -> &str {
    url.strip_prefix("sftp://web").unwrap()
}

fn is_begun_or_cancelled(asked: Result<(), Fault>) {
    if let Err(fault) = asked {
        assert_eq!(fault.code, Cancelled);
    }
}

async fn cancel_an_upload(options: TestServerOptions) {
    let server = TestServer::start(options);
    let app = App::new([("web", &server)]);
    let more = 300_000;
    let sources = [app.file("a.bin", vec![1; more]), app.pc("site")];
    app.file("site/index.html", "new");
    app.file("site/new/deep/b.txt", "new");
    let reset = || {
        server.disk().clear();
        for path in ["/srv/a.bin", "/srv/site/index.html"] {
            write(&server, path, "old");
        }
    };
    let begin = async |id, arm: &dyn Fn()| {
        let request = app.up([&sources[0], &sources[1]], "/srv");
        let plan = app.plan_as(id, request).await.unwrap();
        arm();
        app.begin(&plan, Overwrite).unwrap();
    };
    cancel_at_each_request(&server, &app, reset, begin, |before, done| {
        is_as_told(&server, before, done, |file| match fs::read(file) {
            Ok(data) => (0o100_644, data),
            Err(_) => (0o040_755, Vec::new()),
        });
    })
    .await;
}

#[tokio::test]
async fn nothing_changes_after_an_upload_is_cancelled() {
    cancel_an_upload(TestServerOptions::default()).await;
}

#[tokio::test]
async fn nothing_changes_after_an_upload_is_cancelled_where_files_are_written_in_place() {
    cancel_an_upload(TestServerOptions {
        no_posix_rename: true,
        ..Default::default()
    })
    .await;
}

#[tokio::test]
async fn nothing_changes_after_an_upload_is_cancelled_where_a_rename_replaces() {
    cancel_an_upload(TestServerOptions {
        rename_replaces: true,
        ..Default::default()
    })
    .await;
}

/// They wait until some of those before them are there.
#[tokio::test]
async fn folders_that_wait_for_others_are_not_made_after_a_cancel() {
    let server = server(Login::Open);
    server.make_folder("/srv");
    let app = App::new([("web", &server)]);
    for n in 0..70 {
        std::fs::create_dir_all(app.pc("site").join(n.to_string())).unwrap();
    }
    let plan = app.plan(app.up([app.pc("site")], "/srv")).await.unwrap();
    server.when("mkdir /srv/site/", 1, |server| server.stall());

    app.begin(&plan, Overwrite).unwrap();
    until(|| count(&server, "mkdir /srv/site/") > 1).await;
    sleep(Duration::from_millis(500)).await;
    let made = count(&server, "mkdir /srv/site/");
    app.jobs.cancel(&plan.id);
    server.go_on();
    let done = app.end(&plan.id).await;

    assert!(made < 70);
    assert_eq!(count(&server, "mkdir /srv/site/"), made);
    assert_eq!(done.job.status, CopyStatus::Cancelled);
}

#[tokio::test]
async fn nothing_changes_after_a_copy_on_a_server_is_cancelled() {
    let server = server(Login::Open);
    let app = App::new([("web", &server)]);
    let reset = || {
        server.disk().clear();
        for path in ["/srv/a.txt", "/srv/site/b.txt"] {
            write(&server, path, "new");
        }
        write(&server, "/backup/a.txt", "old");
        server.link("/srv/latest", "site");
        server.link("/srv/site/link", "b.txt");
        server.link("/backup/latest", "gone");
    };
    let begin = async |id, arm: &dyn Fn()| {
        let sources = ["web/srv/a.txt", "web/srv/site", "web/srv/latest"];
        let request = app.over(sources, "web/backup");
        let plan = app.plan_as(id, request).await.unwrap();
        arm();
        app.begin(&plan, Overwrite).unwrap();
    };
    cancel_at_each_request(&server, &app, reset, begin, |before, done| {
        let all = shape(before);
        is_as_told(&server, before, done, |file| all[on_web(file)].clone());
    })
    .await;
}

#[tokio::test]
async fn nothing_changes_after_a_download_is_cancelled() {
    let server = server(Login::Open);
    let app = App::new([("web", &server)]);
    let reset = || {
        server.disk().clear();
        server.write("/srv/a.bin", vec![1; 300_000]);
        server.write("/srv/site/deep/b.txt", "b");
        let _ = std::fs::remove_dir_all(app.pc("down"));
    };
    let begin = async |id, arm: &dyn Fn()| {
        let request = app.down(["/srv/a.bin", "/srv/site"], "down");
        let plan = app.plan_as(id, request).await.unwrap();
        arm();
        app.begin(&plan, Skip).unwrap();
    };
    cancel_at_each_request(&server, &app, reset, begin, |before, done| {
        assert_eq!(different(before, &there(&server)), [""; 0]);
        let mut told = Here::new();
        for (source, target, status, _) in &done.outcomes {
            assert_eq!(*status, ItemStatus::Changed);
            let file = &before[on_web(source)].1;
            let data = (!file.is_folder()).then(|| file.data.clone());
            told.insert(target.clone().unwrap(), data);
        }
        let down = app.pc("down").join("").to_string_lossy().into_owned();
        let mut now = here(&app);
        now.retain(|path, _| path.starts_with(&down));
        assert_eq!(different(&told, &now), [""; 0]);
    })
    .await;
}

#[tokio::test]
async fn nothing_changes_after_a_move_is_cancelled() {
    for server in both_that_rename() {
        let app = App::new([("web", &server)]);
        let reset = || {
            server.disk().clear();
            for path in ["/srv/a.txt", "/srv/b.txt", "/srv/site/c.txt"] {
                write(&server, path, "x");
            }
            server.make_folder("/backup");
        };
        let begin = async |id, arm: &dyn Fn()| {
            let sources = ["a.txt", "b.txt", "site"].map(|name| on(&format!("web/srv/{name}")));
            arm();
            let moved = app.files.move_into(id, sources.into(), on("web/backup"));
            is_begun_or_cancelled(moved.await);
        };
        cancel_at_each_request(&server, &app, reset, begin, |before, done| {
            let change = |all: &mut Shape, from: &str, to: &str| {
                let (from, to) = (on_web(from), on_web(to));
                let those = all.keys().filter(|path| {
                    let rest = path.strip_prefix(from);
                    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                });
                for path in those.cloned().collect::<Vec<_>>() {
                    let file = all.remove(&path).unwrap();
                    all.insert(path.replacen(from, to, 1), file);
                }
            };
            assert_eq!(done.problems(), []);
            let told = as_told(shape(before), done, change);
            assert_eq!(different(&told, &shape(&there(&server))), [""; 0]);
        })
        .await;
    }
}

#[tokio::test]
async fn nothing_changes_after_a_delete_or_a_change_of_permissions_is_cancelled() {
    let server = server(Login::Open);
    let app = App::new([("web", &server)]);
    let reset = || {
        server.disk().clear();
        for path in ["a.txt", "b.txt", "deep/c.txt", "deep/d.txt"] {
            write(&server, &format!("/srv/site/{path}"), "x");
        }
    };
    let site = || vec![on("web/srv/site")];
    // The chosen folder is told once all of it is done, and how many are done by
    // then at any time.
    let tells_all = |done: &Done, count: usize, is_all: bool| {
        assert_eq!(done.job.entries_removed, count as u64);
        let told = if is_all { vec!["/srv/site"] } else { vec![] };
        let changed = done.sources(ItemStatus::Changed).into_iter().map(on_web);
        assert_eq!(changed.collect::<Vec<_>>(), told);
        assert_eq!(done.outcomes.len(), told.len());
    };
    let delete = async |id, arm: &dyn Fn()| {
        arm();
        is_begun_or_cancelled(app.files.delete(id, site()).await);
    };
    cancel_at_each_request(&server, &app, reset, delete, |before, done| {
        let now = there(&server);
        let gone = different(before, &now);
        assert!(gone.iter().all(|path| !now.contains_key(path)));
        tells_all(done, gone.len(), !now.contains_key("/srv/site"));
    })
    .await;
    let change = ModeChange {
        set: 0o020,
        clear: 0o004,
    };
    let set_mode = async |id, arm: &dyn Fn()| {
        arm();
        let begun = app.files.set_mode(id, site(), change, true).await;
        is_begun_or_cancelled(begun);
    };
    cancel_at_each_request(&server, &app, reset, set_mode, |before, done| {
        let (before, now) = (shape(before), shape(&there(&server)));
        let changed = different(&before, &now);
        for path in &changed {
            assert_eq!(now[path].0, before[path].0 & !0o004 | 0o020, "{path}");
        }
        let chosen = before.keys().filter(|path| path.starts_with("/srv/site"));
        tells_all(done, changed.len(), changed.len() == chosen.count());
    })
    .await;
}

// ------------------------------------------------- an answer that never comes

/// The server has done it, and only its answer is lost with the connection.
/// Where a file gets its new name before it loses the old one, it can have both.
#[tokio::test]
async fn a_file_that_has_got_its_name_is_told_as_copied_although_no_answer_came() {
    for (rename_replaces, is_there, request) in [
        (false, true, "posix-rename"),
        (false, false, "rename"),
        (true, false, "hardlink"),
        (true, false, "remove"),
    ] {
        let server = TestServer::start(TestServerOptions {
            rename_replaces,
            ..Default::default()
        });
        server.make_folder("/srv");
        if is_there {
            server.write("/srv/a.txt", "old");
        }
        let app = App::new([("web", &server)]);
        let file = app.file("a.txt", "new");
        server.when(&format!("{request} /srv/.projectpane-"), 1, |server| {
            server.drop_connections();
        });

        let done = app.upload([file], "/srv", Overwrite).await;

        assert_eq!(server.read("/srv/a.txt"), b"new");
        assert_eq!(server.names("/srv"), ["a.txt"], "{request}");
        assert_eq!(done.problems(), [], "{request}");
        assert_eq!(done.of(ItemStatus::Changed), ["sftp://web/srv/a.txt"]);
        assert_eq!(done.job.status, CopyStatus::Succeeded);
    }
}

#[tokio::test]
async fn a_file_that_has_not_got_its_name_is_told_as_not_copied() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "old");
    let app = App::new([("web", &server)]);
    let file = app.file("a.txt", "new");
    // It refuses, and nobody hears that.
    server.when("posix-rename /srv/.projectpane-", 1, |server| {
        server.drop_connections();
        server.change("/srv", |folder| folder.mode = 0o040_555);
    });
    server.when("remove /srv/.projectpane-", 1, |server| {
        server.change("/srv", |folder| folder.mode = 0o040_755);
    });

    let done = app.upload([file], "/srv", Overwrite).await;

    assert_eq!(done.problems(), [("a.txt", RemoteDisconnected)]);
    assert_eq!(done.sources(ItemStatus::Failed).len(), 1);
    assert_eq!(server.read("/srv/a.txt"), b"old");
    assert_eq!(server.names("/srv"), ["a.txt"]);
}

/// Somebody else was faster with the name, and nobody has heard that either.
#[tokio::test]
async fn a_file_of_somebody_else_is_not_taken_for_one_that_has_arrived() {
    for (hides, status) in [
        (&[][..], ItemStatus::Failed),
        (&["size", "time"], ItemStatus::Unknown),
    ] {
        let server = TestServer::start(TestServerOptions {
            hides,
            ..Default::default()
        });
        server.make_folder("/srv");
        let app = App::new([("web", &server)]);
        server.when("rename /srv/.projectpane-", 1, |server| {
            server.drop_connections();
            write(server, "/srv/a.txt", "theirs");
        });

        let done = app.upload([app.file("a.txt", "new")], "/srv", Overwrite);
        let done = done.await;

        assert_eq!(server.read("/srv/a.txt"), b"theirs");
        assert_eq!(server.names("/srv"), ["a.txt"]);
        assert_eq!(done.problems(), [("a.txt", RemoteDisconnected)]);
        assert_eq!(done.sources(status).len(), 1, "without {hides:?}");
    }
}

/// It has got its name, and then somebody else has put another one there.
#[tokio::test]
async fn a_file_that_is_another_one_by_now_is_not_told_as_copied() {
    for is_there in [true, false] {
        let server = server(Login::Open);
        server.make_folder("/srv");
        if is_there {
            write(&server, "/srv/a.txt", "old");
        }
        let app = App::new([("web", &server)]);
        let request = match is_there {
            true => "posix-rename /srv/.projectpane-",
            false => "rename /srv/.projectpane-",
        };
        server.when(request, 1, |server| server.drop_connections());
        server.when("lstat /srv/.projectpane-", 2, |server| {
            write(server, "/srv/a.txt", "theirs");
        });

        let done = app.upload([app.file("a.txt", "new")], "/srv", Overwrite);
        let done = done.await;

        assert_eq!(server.read("/srv/a.txt"), b"theirs");
        assert_eq!(done.sources(ItemStatus::Unknown).len(), 1, "{is_there}");
        assert_eq!(done.problems(), [("a.txt", RemoteDisconnected)]);
    }
}

/// The connection breaks at `request` in `/srv/site`. After that somebody puts a
/// link in the place of this folder, and the request with this number is the
/// first one that is answered with it.
fn breaks_and_becomes_a_link(server: &TestServer, request: &str, number: usize) {
    server.when(&format!("{request} /srv/site/"), 1, move |server| {
        server.drop_connections();
        server.when("", number, |server| {
            server.put_a_link("/srv/site", "/data");
        });
    });
}

/// What has the name where a link leads by then looks just like it. This can
/// come at each moment, however soon the next connection is there.
#[tokio::test]
async fn a_file_is_not_looked_for_in_another_folder_when_no_answer_came() {
    for number in 1.. {
        let server = server(Login::Open);
        server.make_folder("/srv/site");
        write(&server, "/data/a.txt", "new");
        let app = App::new([("web", &server)]);
        let file = app.file("a.txt", "new");
        set_time(&file, BEFORE.into());
        breaks_and_becomes_a_link(&server, "rename", number);

        let done = app.upload([file], "/srv/site", Overwrite).await;

        let why = format!("{number}: {:?}", done.outcomes);
        let copied = done.sources(ItemStatus::Changed);
        if server.names("/srv") == ["site"] {
            assert_eq!(copied.len(), 1, "{why}");
            assert!(number > 4);
            break;
        }
        assert_eq!(server.read("/srv/site.old/a.txt"), b"new");
        assert_eq!(copied, [""; 0], "{why}");
        assert_eq!(done.sources(ItemStatus::Unknown).len(), 1, "{why}");
    }
}

/// Nobody finds it where the link leads, and it is still in the other folder.
#[tokio::test]
async fn a_part_file_is_told_when_its_folder_is_another_one_before_it_is_removed() {
    for number in 1.. {
        let server = server(Login::Open);
        server.make_folder("/srv/site");
        server.make_folder("/data");
        let app = App::new([("web", &server)]);
        let file = app.file("a.txt", "new");
        breaks_and_becomes_a_link(&server, "write", number);

        let done = app.upload([file], "/srv/site", Overwrite).await;

        let is_another = server.names("/srv") != ["site"];
        let left = server.names(match is_another {
            true => "/srv/site.old",
            false => "/srv/site",
        });
        let left = left.iter().map(|part| (&**part, PartLeft));
        let why: Vec<_> = left.chain([("a.txt", RemoteDisconnected)]).collect();
        assert_eq!(done.problems(), why, "{number}");
        if !is_another {
            assert_eq!(why.len(), 1);
            assert!(number > 3);
            break;
        }
    }
}

#[tokio::test]
async fn what_is_amiss_with_a_file_is_told_also_when_no_answer_came() {
    let server = TestServer::start(TestServerOptions {
        changes: Changes::Ignored,
        ..Default::default()
    });
    server.make_folder("/srv");
    let app = App::new([("web", &server)]);
    let file = app.file("a.txt", "new");
    set_time(&file, BEFORE.into());
    server.when("rename /srv/.projectpane-", 1, |server| {
        server.drop_connections();
    });

    let done = app.upload([file], "/srv", Overwrite).await;

    assert_eq!(done.problems(), []);
    assert_eq!(done.notes(), [("a.txt", NotAllKept)]);
}

#[tokio::test]
async fn a_part_file_that_stays_is_told_also_when_its_end_is_unclear() {
    let server = server(Login::Open);
    server.make_folder("/srv");
    let app = App::new([("web", &server)]);
    server.when("rename /srv/.projectpane-", 1, |server| {
        server.drop_connections();
        server.change("/srv", |folder| folder.mode = 0o040_555);
    });

    let done = app.upload([app.file("a.txt", "new")], "/srv", Overwrite);
    let done = done.await;

    let part = &server.names("/srv")[0];
    assert!(part.starts_with(".projectpane-"));
    let why = [(&**part, PartLeft), ("a.txt", RemoteDisconnected)];
    assert_eq!(done.problems(), why);
    assert_eq!(done.sources(ItemStatus::Unknown).len(), 1);
}

/// An answer without sense does not say that nothing was done.
#[tokio::test]
async fn what_was_done_is_not_told_as_failed_when_the_answer_has_no_sense() {
    let server = that_moves_by_two_names();
    for path in ["/srv/a.txt", "/srv/b.txt", "/in/c.txt", "/in/d.txt"] {
        write(&server, path, "old");
    }
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);
    let files = [app.file("a.txt", "new"), app.file("b.txt", "new")];
    server.answer_strangely("posix-rename /srv/.projectpane-");
    server.answer_strangely("hardlink /in/c.txt");

    let copied = app.upload(files, "/srv", Overwrite).await;
    let sources = ["web/in/c.txt", "web/in/d.txt"];
    let moved = move_into(&app, sources, "web/backup").await.unwrap();

    // That can be looked up.
    assert_eq!(copied.problems(), []);
    assert!(is_whole(&copied));
    for path in ["/srv/a.txt", "/srv/b.txt"] {
        assert_eq!(server.read(path), b"new");
    }
    assert_eq!(moved.problems(), [("c.txt", ProtocolError)]);
    assert_eq!(moved.sources(ItemStatus::Unknown).len(), 1);
    assert_eq!(server.read("/in/c.txt"), b"old");
    assert_eq!(server.names("/in"), ["c.txt"]);
}

#[tokio::test]
async fn a_file_that_is_emptied_with_an_answer_without_sense_is_told_as_partial() {
    let server = that_writes_in_place();
    write(&server, "/srv/a.txt", "an old one");
    let app = App::new([("web", &server)]);
    server.answer_strangely("truncate /srv/a.txt");

    let done = app.upload([app.file("a.txt", "new")], "/srv", Overwrite);

    assert_eq!(done.await.problems(), [("a.txt", PartlyWritten)]);
    assert_eq!(server.read("/srv/a.txt"), b"");
}

/// Nobody can look afterwards when the app has to ask for a password again.
#[tokio::test]
async fn nobody_claims_to_know_what_became_of_a_file_without_an_answer() {
    let server = server(Login::Password("right"));
    server.write("/srv/a.txt", "old");
    let app = App::new([("web", &server)]);
    app.log_in("right").await;
    let file = app.file("a.txt", "new");
    server.when("posix-rename /srv/.projectpane-", 1, |server| {
        server.drop_connections();
    });

    let done = app.upload([file], "/srv", Overwrite).await;

    let unknown = done
        .outcomes
        .iter()
        .filter(|it| it.2 == ItemStatus::Unknown);
    let unknown: Vec<_> = unknown.map(|it| (it.1.as_deref(), it.3)).collect();
    let target = Some("sftp://web/srv/a.txt");
    assert_eq!(unknown, [(target, Some(RemoteDisconnected))]);
    assert_eq!(done.job.status, CopyStatus::Failed);
}

#[tokio::test]
async fn new_folders_and_links_without_an_answer_are_told_as_unclear() {
    for (request, name) in [("mkdir", "site"), ("symlink", "link")] {
        let server = server(Login::Open);
        server.make_folder("/srv/site");
        server.link("/srv/link", "site");
        server.make_folder("/backup");
        let app = App::new([("web", &server)]);
        server.when(&format!("{request} /backup/{name}"), 1, |server| {
            server.drop_connections();
        });

        let source = format!("web/srv/{name}");
        let done = app.copy([&*source], "web/backup", Overwrite).await;

        let unknown = done.sources(ItemStatus::Unknown);
        assert_eq!(unknown, [format!("sftp://{source}")], "{request}");
        assert_eq!(done.problems(), [(name, RemoteDisconnected)]);
    }
}

/// The person should know that the old file is gone.
#[tokio::test]
async fn a_file_that_was_replaced_is_told_also_after_a_cancel() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "old");
    let app = App::new([("web", &server)]);
    let request = app.up([app.file("a.txt", "new")], "/srv");
    let plan = app.plan(request).await.unwrap();
    server.when("posix-rename /srv/.projectpane-", 1, |server| {
        server.stall()
    });

    app.begin(&plan, Overwrite).unwrap();
    until(|| count(&server, "posix-rename ") == 1).await;
    app.jobs.cancel(&plan.id);
    let done = app.end(&plan.id).await;

    assert_eq!(server.read("/srv/a.txt"), b"new");
    assert_eq!(done.of(ItemStatus::Changed), ["sftp://web/srv/a.txt"]);
}
