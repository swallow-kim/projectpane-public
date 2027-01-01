#![cfg(windows)]
//! Copies to, from and between servers. With the ssh.exe of Windows and test
//! servers, and without anything of the user's own.

#[path = "support/credentials.rs"]
mod credentials;
#[path = "support/remote_app.rs"]
mod remote_app;
#[path = "support/ssh_client.rs"]
mod ssh_client;
#[path = "support/ssh_server.rs"]
mod ssh_server;

use std::{
    env, fs,
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use FaultCode::*;
use projectpane_core::{
    domain::{Fault, FaultCode, operations::ItemStatus},
    services::{
        copy_jobs::{CopyStatus, Counts, JobKind, NameLanguage, OutcomeFilter, Snapshot},
        remote::{
            Stop,
            jobs::{RemoteJob, RemoteOutcome, RemoteOutcomes},
            transfer::{
                Choice::{NewName, Overwrite, Skip},
                Conflict, TransferPlan,
            },
        },
    },
};
use remote_app::{App, LARGE, all_files, count, junction, large, name, set_time, time};
use ssh_client::{both_that_rename, run, server, time_goes_by, until};
use ssh_server::{Login, Shown, TestServer, TestServerOptions, disk::OTHER};
use tokio::{sync::Notify, time::sleep};

const FILE: u32 = 0o100_644;

// ---------------------------------------------------- several jobs together

/// How much of a file is asked for at once.
const PIECE: u64 = 261_120;

/// Folders are read over the same connection as nobody types the password for a
/// second one. They wait for all that is under way there.
#[tokio::test]
async fn jobs_over_one_connection_have_little_under_way_together() {
    for (files, size, place) in [(40, 10, 60), (1, 8 * LARGE, 70)] {
        // One of them would be done before the next one begins otherwise.
        let server = TestServer::start(TestServerOptions {
            login: Login::Password("right"),
            latency: Duration::from_millis(20),
            ..TestServerOptions::default()
        });
        let app = App::new([("web", &server)]);
        app.log_in("right").await;
        let mut plans = Vec::new();
        for job in 0..4 {
            for file in 0..files {
                server.write(&format!("/srv/{job}/{file}"), vec![7; size]);
            }
            let request = app.down([&*format!("/srv/{job}")], "here");
            plans.push(app.plan(request).await.unwrap());
        }
        server.when("read /srv/", place, |server| server.stall());

        for plan in &plans {
            app.begin(plan, Skip).unwrap();
        }
        until(|| count(&server, "read /srv/") >= place).await;
        sleep(Duration::from_millis(300)).await;
        let under_way = match files {
            1 => {
                // By now it is on the disk.
                let there = plans.iter().map(|plan| app.job(&plan.id).bytes_copied);
                let there: u64 = there.map(|bytes| bytes.div_ceil(PIECE)).sum();
                count(&server, "read /srv/") - there as usize
            }
            _ => {
                let opened = count(&server, "open /srv/") + count(&server, "opendir /srv/");
                opened - count(&server, "close /srv/")
            }
        };
        server.go_on();

        assert!(under_way <= 8, "{under_way} of {files} files");
        for plan in &plans {
            assert_eq!(app.end(&plan.id).await.job.counts.changed, files + 1);
        }
    }
}

/// A large file is open as long as it is on its way, besides the small ones.
#[tokio::test]
async fn jobs_together_do_not_open_more_than_a_server_allows() {
    let server = TestServer::start(TestServerOptions {
        handles: 12,
        // Each of them goes over this PC, so it is open twice.
        no_copy_data: true,
        latency: Duration::from_millis(20),
        ..TestServerOptions::default()
    });
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);
    let mut jobs = Vec::new();
    for job in 0..4 {
        server.write(&format!("/srv/{job}/large"), vec![7; 3 * LARGE]);
        for file in 0..30 {
            server.write(&format!("/srv/{job}/{file}"), [7; 10]);
        }
        let request = app.over([&*format!("web/srv/{job}")], "web/backup");
        jobs.push(app.plan(request).await.unwrap());
    }

    for job in &jobs {
        app.begin(job, Skip).unwrap();
    }
    for job in &jobs {
        let done = app.end(&job.id).await;
        assert_eq!(done.problems(), []);
        assert_eq!(done.job.counts.changed, 32);
    }
}

/// Each of them needs something of both.
#[tokio::test]
async fn copies_between_two_servers_in_both_directions_do_not_wait_for_each_other() {
    let [web, db] = [(); 2].map(|()| server(Login::Password("right")));
    let app = App::new([("web", &web), ("db", &db)]);
    app.log_in("right").await;
    app.log_in_to("db", "right").await;
    let names: Vec<_> = (0..200).map(|n| format!("{n}.txt")).collect();
    for name in &names {
        web.write(&format!("/srv/there/{name}"), "there");
        db.write(&format!("/srv/back/{name}"), "back");
    }
    let there = app.plan(app.over(["web/srv/there"], "db/srv")).await;
    let back = app.plan(app.over(["db/srv/back"], "web/srv")).await;
    let (there, back) = (there.unwrap(), back.unwrap());

    let (there, back) = tokio::join!(app.start(&there, Skip), app.start(&back, Skip));

    for done in [there, back] {
        assert_eq!(done.job.counts.changed, 201, "{:?}", done.problems());
    }
}

// ---------------------------------------------------------- for the window

/// `server-job-client.test.ts` reads the same file.
#[test]
fn the_window_reads_what_it_gets() {
    let replies = include_str!("../../tests/fixtures/remote-replies.json");
    let replies: serde_json::Value = serde_json::from_str(replies).unwrap();
    let taken = |name: &str, folder| Conflict {
        name: name.into(),
        folder,
    };
    let plan = TransferPlan {
        id: "plan-1".into(),
        files: 3,
        folders: 1,
        bytes: 4096,
        conflict_count: 2,
        conflicts: vec![taken("site", true), taken("site/index.html", false)],
        skipped_count: 1,
    };
    assert_eq!(serde_json::to_value(plan).unwrap(), replies["plan"]);

    let running = Snapshot {
        id: "job-1".into(),
        project_id: None,
        status: CopyStatus::Running,
        counts: Counts {
            changed: 1,
            ..Counts::default()
        },
        roots_total: 2,
        roots_completed: 1,
        outcome_count: 1,
        journal_saved: true,
        failure: None,
        bytes_copied: 1024,
        bytes_found: 4096,
        scan_complete: true,
        kind: JobKind::Upload,
        entries_removed: 0,
    };
    let failed = Snapshot {
        id: "job-2".into(),
        status: CopyStatus::Failed,
        counts: Counts {
            skipped: 1,
            failed: 1,
            ..Counts::default()
        },
        roots_completed: 2,
        outcome_count: 2,
        failure: Some(Fault::new(RemoteDisconnected)),
        bytes_copied: 0,
        bytes_found: 0,
        kind: JobKind::ServerDelete,
        entries_removed: 7,
        ..running.clone()
    };
    let jobs = [(running, false, true), (failed, true, false)];
    let jobs = jobs.map(|(job, unseen, waits)| RemoteJob {
        job,
        server: name("test-server"),
        unseen,
        waits,
    });
    assert_eq!(serde_json::to_value(jobs).unwrap(), replies["jobs"]);
    let kinds = [
        JobKind::Upload,
        JobKind::Download,
        JobKind::ServerCopy,
        JobKind::ServerMove,
        JobKind::ServerDelete,
        JobKind::ServerMode,
    ];
    assert_eq!(serde_json::to_value(kinds).unwrap(), replies["kinds"]);

    let sent = RemoteOutcome {
        source: r"C:\work\a.txt".into(),
        destination: Some("sftp://test-server/srv/a.txt".into()),
        status: ItemStatus::Changed,
        reason: None,
    };
    let refused = RemoteOutcome {
        source: "sftp://test-server/srv/b.txt".into(),
        destination: None,
        status: ItemStatus::Failed,
        reason: Some(AccessDenied),
    };
    let noted = RemoteOutcome {
        reason: Some(SourceGrew),
        ..sent.clone()
    };
    let unheard = RemoteOutcome {
        status: ItemStatus::Unknown,
        reason: Some(RemoteDisconnected),
        ..sent.clone()
    };
    let outcomes = RemoteOutcomes {
        items: vec![sent, refused, noted, unheard],
        next_offset: 4,
        done: true,
    };
    assert_eq!(serde_json::to_value(outcomes).unwrap(), replies["outcomes"]);
}

// ---------------------------------------------------- replacing a file there

#[tokio::test]
async fn a_file_is_replaced_in_one_go_and_keeps_its_mode() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "old");
    server.change("/srv/a.txt", |file| file.mode = 0o104_640);
    let app = App::new([("web", &server)]);

    let done = app.upload([app.file("a.txt", "new")], "/srv", Overwrite);

    assert_eq!(done.await.job.status, CopyStatus::Succeeded);
    let file = server.inode("/srv/a.txt").unwrap();
    // Whoever may run it as its owner may not do that with the new content.
    assert_eq!((&*file.data, file.mode), (&b"new"[..], 0o100_640));
    assert_eq!(server.names("/srv"), ["a.txt"]);
    assert_eq!(count(&server, "posix-rename /srv/.projectpane-"), 1);
}

#[tokio::test]
async fn a_file_of_somebody_else_is_written_in_place() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "a longer text than the new one");
    server.change("/srv/a.txt", |file| {
        (file.mode, file.uid, file.gid) = (0o100_666, OTHER, OTHER);
    });
    let app = App::new([("web", &server)]);

    let done = app.upload([app.file("a.txt", "new")], "/srv", Overwrite);

    assert_eq!(done.await.job.status, CopyStatus::Succeeded);
    let file = server.inode("/srv/a.txt").unwrap();
    assert_eq!((&*file.data, file.mode), (&b"new"[..], 0o100_666));
    assert_eq!((file.uid, file.gid), (OTHER, OTHER));
    assert_eq!(server.names("/srv"), ["a.txt"]);
}

/// So that a file is not sent twice, and is never half there.
#[tokio::test]
async fn whoever_may_give_a_file_away_gives_it_back_to_its_owner() {
    let server = server(Login::Open);
    for (path, uid, gid) in [("/etc/app.conf", OTHER, OTHER), ("/srv/shared", 1_000, 33)] {
        server.write(path, "old");
        server.change(path, |file| {
            (file.mode, file.uid, file.gid) = (0o100_660, uid, gid);
        });
    }
    let app = App::new([("web", &server)]);
    let files = [app.file("app.conf", "new"), app.file("shared", "new")];
    server.disk().groups = vec![33];

    let done = app.upload([&files[1]], "/srv", Overwrite).await;
    assert_eq!(done.job.status, CopyStatus::Succeeded);
    server.disk().is_root = true;
    let done = app.upload([&files[0]], "/etc", Overwrite).await;
    assert_eq!(done.job.status, CopyStatus::Succeeded);

    for (path, uid, gid) in [("/etc/app.conf", OTHER, OTHER), ("/srv/shared", 1_000, 33)] {
        let file = server.inode(path).unwrap();
        assert_eq!((&*file.data, file.mode), (&b"new"[..], 0o100_660), "{path}");
        assert_eq!((file.uid, file.gid), (uid, gid), "{path}");
    }
    assert_eq!(count(&server, "posix-rename "), 2);
}

#[tokio::test]
async fn a_file_in_a_folder_that_takes_no_new_ones_is_written_in_place() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "old");
    server.change("/srv", |folder| {
        (folder.mode, folder.uid) = (0o040_755, OTHER);
    });
    let app = App::new([("web", &server)]);
    let files = [app.file("a.txt", "new"), app.file("b.txt", "new")];

    let done = app.upload(files, "/srv", Overwrite).await;

    assert_eq!(server.read("/srv/a.txt"), b"new");
    assert_eq!(done.job.status, CopyStatus::Failed);
    assert_eq!(done.problems(), [("b.txt", AccessDenied)]);
}

#[tokio::test]
async fn a_link_stays_and_what_it_leads_to_is_replaced() {
    let server = server(Login::Open);
    server.write("/data/real.txt", "old");
    server.link("/srv/a.txt", "../data/real.txt");
    let app = App::new([("web", &server)]);

    let done = app.upload([app.file("a.txt", "new")], "/srv", Overwrite);

    assert_eq!(done.await.job.status, CopyStatus::Succeeded);
    let link = server.inode("/srv/a.txt").unwrap();
    assert_eq!(link.target().unwrap(), b"../data/real.txt");
    assert_eq!(server.read("/data/real.txt"), b"new");
    assert_eq!(server.names("/data"), ["real.txt"]);
    assert_eq!(server.names("/srv"), ["a.txt"]);
}

#[tokio::test]
async fn a_server_that_cannot_swap_files_gets_them_in_place() {
    let server = TestServer::start(TestServerOptions {
        no_posix_rename: true,
        ..Default::default()
    });
    server.write("/srv/a.txt", "old one");
    let app = App::new([("web", &server)]);
    let files = [app.file("a.txt", "new"), app.file("b.txt", "new")];

    let done = app.upload(files, "/srv", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(server.names("/srv"), ["a.txt", "b.txt"]);
    assert_eq!(server.read("/srv/a.txt"), b"new");
    // Known beforehand, so it is sent only once.
    assert_eq!(count(&server, "write "), 2);
}

/// Nothing can be asked about an open file there.
#[tokio::test]
async fn a_server_that_stores_files_when_they_are_closed_gets_them() {
    let server = TestServer::start(TestServerOptions {
        stores_at_close: true,
        ..Default::default()
    });
    server.write("/srv/a.txt", "old");
    server.write("/srv/c.txt", "1.0");
    server.write("/srv/d.txt", "1.0");
    server.write("/srv/e.txt", "1.0");
    let app = App::new([("web", &server)]);
    let files = [
        app.file("a.txt", large()),
        app.file("b.txt", large()),
        app.file("c.txt", "1.1"),
        // These two can be the same files, whatever their names are there.
        app.file("d.txt", "1.0"),
        app.file("e.txt", "1.1"),
    ];
    server.change("/srv/c.txt", |file| file.time = 1_500_000_000);
    for (file, path) in [(&files[3], "/srv/d.txt"), (&files[4], "/srv/e.txt")] {
        set_time(file, 1_600_000_000);
        server.change(path, |file| file.time = 1_600_000_000);
    }

    let done = app.upload(files, "/srv", Overwrite).await;

    assert_eq!(done.problems(), []);
    let names = ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"];
    assert_eq!(server.names("/srv"), names);
    for path in ["/srv/a.txt", "/srv/b.txt"] {
        assert!(server.read(path) == large(), "{path}");
    }
    assert_eq!(server.read("/srv/c.txt"), b"1.1");
    assert_eq!(server.read("/srv/d.txt"), b"1.0");
    assert_eq!(server.read("/srv/e.txt"), b"1.1");
    let emptied = |path: &str| server.requests().contains(&format!("truncate {path}"));
    assert_eq!(
        (emptied("/srv/d.txt"), emptied("/srv/e.txt")),
        (false, true)
    );
}

#[tokio::test]
async fn a_cut_connection_leaves_the_original_and_no_part_file() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "old");
    let app = App::new([("web", &server)]);
    let files = [app.file("a.txt", large()), app.file("b.txt", large())];
    server.when("write /srv/.projectpane-", 3, |server| {
        server.drop_connections();
    });

    let done = app.upload(files, "/srv", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Failed);
    assert_eq!(done.job.failure, Some(Fault::new(RemoteDisconnected)));
    assert_eq!(server.names("/srv"), ["a.txt"]);
    assert_eq!(server.read("/srv/a.txt"), b"old");
}

/// The app does not ask for a password to clean up.
#[tokio::test]
async fn what_a_cut_connection_leaves_behind_is_told() {
    let server = server(Login::Password("right"));
    server.write("/srv/a.txt", "old");
    let app = App::new([("web", &server)]);
    app.log_in("right").await;
    let file = app.file("a.txt", large());
    server.when("write /srv/.projectpane-", 3, |server| {
        server.drop_connections();
    });

    let done = app.upload([file], "/srv", Overwrite).await;

    let [part, _] = &server.names("/srv")[..] else {
        panic!("{:?}", server.names("/srv"))
    };
    assert_eq!(
        done.problems(),
        [(&**part, PartLeft), ("a.txt", RemoteDisconnected)]
    );
    assert_eq!(server.read("/srv/a.txt"), b"old");
}

#[tokio::test]
async fn a_full_disk_leaves_the_original() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "old");
    let app = App::new([("web", &server)]);
    let files = [app.file("a.txt", large()), app.file("b.txt", large())];
    server.disk().room = LARGE / 2;

    let done = app.upload(files, "/srv", Overwrite).await;

    assert_eq!(done.problems(), [("a.txt", IoError), ("b.txt", IoError)]);
    assert_eq!(server.read("/srv/a.txt"), b"old");
    assert_eq!(server.names("/srv"), ["a.txt"]);
}

/// The others need the room that it has taken.
#[tokio::test]
async fn what_is_there_of_a_file_goes_as_soon_as_it_fails() {
    let server = server(Login::Open);
    server.make_folder("/srv");
    let app = App::new([("web", &server)]);
    for n in 0..200 {
        app.file(&format!("site/{n}"), "x");
    }
    server.when("write ", 1, |server| server.disk().room = 0);
    server.when("remove ", 1, |server| server.disk().room = usize::MAX);

    let done = app.upload([app.pc("site")], "/srv", Overwrite).await;

    let failed = done.problems().len();
    assert!((1..100).contains(&failed), "{failed}");
}

#[tokio::test]
async fn a_cut_in_place_write_is_reported_as_partial() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "old");
    server.change("/srv/a.txt", |file| {
        (file.mode, file.uid) = (0o100_666, OTHER);
    });
    let app = App::new([("web", &server)]);
    let file = app.file("a.txt", large());
    server.when("write /srv/a.txt", 3, |server| server.drop_connections());

    let done = app.upload([file], "/srv", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Failed);
    assert_eq!(done.problems(), [("a.txt", PartlyWritten)]);
}

#[tokio::test]
async fn a_file_that_changed_since_the_question_is_not_replaced() {
    let server = server(Login::Open);
    for name in ["before", "while"] {
        server.write(&format!("/srv/{name}"), "old");
    }
    let app = App::new([("web", &server)]);
    let files = ["before", "while"].map(|name| app.file(name, "new"));
    let plan = app.plan(app.up(files, "/srv")).await.unwrap();
    assert_eq!(plan.conflict_count, 2);

    server.write("/srv/before", "of somebody else");
    server.when("write /srv/.projectpane-", 1, |server| {
        server.write("/srv/while", "of somebody else");
    });
    let done = app.start(&plan, Overwrite).await;

    let changed = [("before", RemoteChanged), ("while", RemoteChanged)];
    assert_eq!(done.problems(), changed);
    for name in ["before", "while"] {
        assert_eq!(server.read(&format!("/srv/{name}")), b"of somebody else");
    }
    assert_eq!(server.names("/srv"), ["before", "while"]);
}

/// The folder on this PC can be a network drive of the same server. Then the
/// one that is written is the one that is read.
#[tokio::test]
async fn a_file_that_may_be_the_same_is_not_emptied_first() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "old");
    server.change("/srv/a.txt", |file| {
        (file.mode, file.uid) = (0o100_666, OTHER);
    });
    let app = App::new([("web", &server)]);
    let file = app.file("a.txt", "new");
    let before = Arc::<Mutex<Vec<u8>>>::default();
    let seen = before.clone();
    server.when("write /srv/a.txt", 1, move |server| {
        *seen.lock().unwrap() = server.read("/srv/a.txt");
    });

    let done = app.upload([file], "/srv", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(*before.lock().unwrap(), b"old");
    assert_eq!(server.read("/srv/a.txt"), b"new");
}

/// There is no way back once it is opened, so it is looked at right before.
#[tokio::test]
async fn a_file_that_changes_before_it_is_written_in_place_is_left_alone() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "old");
    server.change("/srv", |folder| {
        (folder.mode, folder.uid) = (0o040_755, OTHER);
    });
    let app = App::new([("web", &server)]);
    let file = app.file("a.txt", "new");
    server.when("open /srv/.projectpane-", 1, |server| {
        server.write("/srv/a.txt", "of somebody else");
    });

    let done = app.upload([file], "/srv", Overwrite).await;

    assert_eq!(done.problems(), [("a.txt", RemoteChanged)]);
    assert_eq!(server.read("/srv/a.txt"), b"of somebody else");
}

#[tokio::test]
async fn a_name_that_is_taken_meanwhile_is_not_overwritten() {
    for server in both_that_rename() {
        server.make_folder("/srv");
        let app = App::new([("web", &server)]);
        let file = app.file("a.txt", "new");
        server.when("write /srv/.projectpane-", 1, |server| {
            server.write("/srv/a.txt", "of somebody else");
        });

        let done = app.upload([file], "/srv", Overwrite).await;

        assert_eq!(done.problems(), [("a.txt", DestinationExists)]);
        assert_eq!(server.read("/srv/a.txt"), b"of somebody else");
        assert_eq!(server.names("/srv"), ["a.txt"]);
    }
}

/// OpenSSH refuses it then, and that is not the time for the way which replaces.
/// Where the usual way replaces as well, a file gets its new name by a link.
#[tokio::test]
async fn a_name_that_is_taken_in_the_last_moment_is_not_overwritten() {
    for server in both_that_rename() {
        server.make_folder("/srv");
        let app = App::new([("web", &server)]);
        let file = app.file("a.txt", "new");
        for way in ["rename", "hardlink"] {
            server.when(&format!("{way} /srv/.projectpane-"), 1, |server| {
                server.write("/srv/a.txt", "of somebody else");
            });
        }

        let done = app.upload([file], "/srv", Overwrite).await;

        assert_eq!(done.problems(), [("a.txt", DestinationExists)]);
        assert_eq!(server.read("/srv/a.txt"), b"of somebody else");
        assert_eq!(server.names("/srv"), ["a.txt"]);
    }
}

// ------------------------------------------------------------------ sending

#[tokio::test]
async fn a_folder_is_sent_with_everything_in_it() {
    let server = server(Login::Open);
    server.make_folder("/srv");
    let app = App::new([("web", &server)]);
    app.file("site/index.html", "<html>");
    app.file("site/사진/바다 1.jpg", large());
    app.file("site/a/b/c/deep.txt", "deep");
    app.file("site/nothing.txt", "");
    fs::create_dir(app.pc("site/empty")).unwrap();
    set_time(&app.pc("site/index.html"), 1_600_000_000);

    let request = app.up([app.pc("site")], "/srv");
    let plan = app.plan(request).await.unwrap();
    assert_eq!((plan.files, plan.folders), (4, 6));
    assert_eq!(plan.bytes, LARGE as u64 + 10);
    assert_eq!((plan.conflict_count, plan.skipped_count), (0, 0));
    let done = app.start(&plan, Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.job.kind, JobKind::Upload);
    assert_eq!(done.job.counts.changed, 10);
    assert_eq!(done.job.bytes_copied, plan.bytes);
    assert_eq!((done.job.roots_completed, done.job.roots_total), (1, 1));
    assert_eq!(
        server.names("/srv/site"),
        ["a", "empty", "index.html", "nothing.txt", "사진"]
    );
    assert!(server.read("/srv/site/사진/바다 1.jpg") == large());
    assert_eq!(server.read("/srv/site/a/b/c/deep.txt"), b"deep");
    let index = server.inode("/srv/site/index.html").unwrap();
    assert_eq!((index.time, index.mode), (1_600_000_000, FILE));
    let sent = done.of(ItemStatus::Changed);
    assert!(
        sent.contains(&"sftp://web/srv/site/a/b/c/deep.txt"),
        "{sent:?}"
    );
}

#[tokio::test]
async fn folders_merge_when_overwriting() {
    let server = server(Login::Open);
    server.write("/srv/site/index.html", "old");
    server.write("/srv/site/keep.txt", "keep");
    let app = App::new([("web", &server)]);
    app.file("site/index.html", "new");
    app.file("site/more/new.txt", "new");

    let plan = app.plan(app.up([app.pc("site")], "/srv")).await.unwrap();
    let conflicts: Vec<_> = plan.conflicts.iter().map(|it| &*it.name).collect();
    assert_eq!(conflicts, ["site", "site/index.html"]);
    let done = app.start(&plan, Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(server.read("/srv/site/index.html"), b"new");
    assert_eq!(server.read("/srv/site/keep.txt"), b"keep");
    assert_eq!(server.read("/srv/site/more/new.txt"), b"new");
}

/// As with copies on this PC.
#[tokio::test]
async fn skipping_leaves_out_a_folder_that_is_there_with_everything_in_it() {
    let server = server(Login::Open);
    server.write("/srv/site/index.html", "old");
    let app = App::new([("web", &server)]);
    app.file("site/index.html", "new");
    app.file("site/new.txt", "new");
    app.file("site/more/deep.txt", "new");
    let sources = [app.pc("site"), app.file("a.txt", "a")];

    let done = app.upload(sources, "/srv", Skip).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.problems(), [("site", DestinationExists)]);
    assert_eq!(done.job.counts.skipped, 1);
    // As much as is copied.
    assert_eq!((done.job.bytes_found, done.job.bytes_copied), (1, 1));
    assert_eq!(server.names("/srv/site"), ["index.html"]);
    assert_eq!(server.read("/srv/site/index.html"), b"old");
    assert_eq!(server.read("/srv/a.txt"), b"a");
}

#[tokio::test]
async fn a_new_name_is_given_to_what_was_chosen() {
    let server = server(Login::Open);
    server.write("/srv/site/index.html", "old");
    server.write("/srv/a.txt", "old");
    server.write("/srv/a - 복사본.txt", "old");
    let app = App::new([("web", &server)]);
    app.file("site/index.html", "new");
    let sources = [
        app.pc("site"),
        app.file("a.txt", "new"),
        app.file("b", "new"),
    ];

    let done = app.upload(sources, "/srv", NewName).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(
        server.names("/srv"),
        [
            "a - 복사본 (2).txt",
            "a - 복사본.txt",
            "a.txt",
            "b",
            "site",
            "site - 복사본"
        ]
    );
    assert_eq!(server.read("/srv/a - 복사본 (2).txt"), b"new");
    assert_eq!(server.read("/srv/site - 복사본/index.html"), b"new");
    for path in ["/srv/site/index.html", "/srv/a.txt", "/srv/a - 복사본.txt"] {
        assert_eq!(server.read(path), b"old", "{path}");
    }
}

#[tokio::test]
async fn a_folder_never_replaces_a_file_of_the_same_name() {
    let server = server(Login::Open);
    server.write("/srv/both", "a file");
    server.write("/srv/other/inside", "in a folder");
    let app = App::new([("web", &server)]);
    app.file("both/inside.txt", "x");
    let sources = [
        app.pc("both"),
        app.file("other", "a file"),
        app.file("c", "c"),
    ];

    let done = app.upload(sources, "/srv", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Failed);
    let problems = [("both", DestinationExists), ("other", DestinationExists)];
    assert_eq!(done.problems(), problems);
    assert_eq!(server.read("/srv/both"), b"a file");
    assert_eq!(server.names("/srv"), ["both", "c", "other"]);
}

#[tokio::test]
async fn links_on_this_pc_are_not_followed() {
    let server = server(Login::Open);
    server.make_folder("/srv");
    let app = App::new([("web", &server)]);
    app.file("site/index.html", "x");
    app.file("elsewhere/secret.txt", "x");
    junction(&app.pc("site/link"), &app.pc("elsewhere"));

    let done = app.upload([app.pc("site")], "/srv", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.problems(), [("link", LinkSkipped)]);
    assert_eq!(server.names("/srv/site"), ["index.html"]);
}

#[tokio::test]
async fn a_name_that_is_too_long_for_the_server_is_skipped() {
    let server = server(Login::Open);
    server.make_folder("/srv");
    let app = App::new([("web", &server)]);
    let long = format!("{}.txt", "가".repeat(84));
    app.file(&format!("site/{long}"), "x");
    app.file(&format!("site/{}", &long[3..]), "x");

    let done = app.upload([app.pc("site")], "/srv", Overwrite).await;

    assert_eq!(done.problems(), [(&*long, NameNotAllowed)]);
    assert_eq!(server.names("/srv/site"), [&long[3..]]);
}

#[tokio::test]
async fn cancel_keeps_finished_files() {
    let server = TestServer::start(TestServerOptions {
        rate: Some(2_000_000),
        ..Default::default()
    });
    server.write("/srv/large", "old");
    let app = App::new([("web", &server)]);
    let small = app.file("a small one", "new");
    let large = app.file("large", vec![7; 40 * LARGE]);
    let plan = app.plan(app.up([small, large], "/srv")).await.unwrap();
    app.begin(&plan, Overwrite).unwrap();
    until(|| app.job(&plan.id).bytes_copied > 0 && server.inode("/srv/a small one").is_some())
        .await;

    let start = Instant::now();
    app.jobs.cancel(&plan.id);
    let done = app.end(&plan.id).await;

    assert!(
        start.elapsed() < Duration::from_secs(8),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(done.job.status, CopyStatus::Cancelled);
    assert_eq!(server.names("/srv"), ["a small one", "large"]);
    assert_eq!(server.read("/srv/large"), b"old");
    assert_eq!(server.read("/srv/a small one"), b"new");
}

#[tokio::test]
async fn two_hundred_small_files_take_under_two_seconds_at_30ms() {
    let server = TestServer::start(TestServerOptions {
        latency: Duration::from_millis(30),
        ..Default::default()
    });
    server.make_folder("/srv");
    let app = App::new([("web", &server)]);
    for n in 0..200 {
        app.file(&format!("many/{n}.txt"), format!("this is {n}"));
    }
    drop(app.hub.transfer(&name("web")).await.unwrap());

    let start = Instant::now();
    let done = app.upload([app.pc("many")], "/srv", Overwrite).await;
    let up = start.elapsed();
    let start = Instant::now();
    let back = app.download(["/srv/many"], "back", Skip).await;
    let down = start.elapsed();

    assert_eq!(done.job.counts.changed, 201);
    assert_eq!(back.job.counts.changed, 201);
    assert_eq!(app.read("back/many/199.txt"), b"this is 199");
    let most = Duration::from_secs(if std::env::var_os("CI").is_some() {
        5
    } else {
        2
    });
    assert!(up < most && down < most, "{up:?} {down:?}");
}

// ----------------------------------------------------------------- fetching

#[tokio::test]
async fn a_folder_is_fetched_with_everything_in_it() {
    let server = server(Login::Open);
    server.write("/srv/site/index.html", "<html>");
    server.change("/srv/site/index.html", |file| file.time = 1_600_000_000);
    server.write("/srv/site/사진/바다 1.jpg", large());
    server.write("/srv/site/nothing.txt", "");
    server.make_folder("/srv/site/empty");
    server.link("/srv/site/link.html", "index.html");
    server.write("/data/linked/inside.txt", "inside");
    server.link("/srv/site/linked", "/data/linked");
    let app = App::new([("web", &server)]);

    let request = app.down(["/srv/site"], "down");
    let plan = app.plan(request).await.unwrap();
    assert_eq!((plan.files, plan.folders), (5, 4));
    assert_eq!(plan.bytes, LARGE as u64 + 18);
    let done = app.start(&plan, Skip).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.job.kind, JobKind::Download);
    assert_eq!(done.job.bytes_copied, plan.bytes);
    assert_eq!(
        app.names("down/site"),
        [
            "empty",
            "index.html",
            "link.html",
            "linked",
            "nothing.txt",
            "사진"
        ]
    );
    assert!(app.read("down/site/사진/바다 1.jpg") == large());
    assert_eq!(app.read("down/site/link.html"), b"<html>");
    assert_eq!(app.read("down/site/linked/inside.txt"), b"inside");
    let index = fs::metadata(app.pc("down/site/index.html")).unwrap();
    assert_eq!(index.modified().unwrap(), time(1_600_000_000));
}

#[tokio::test]
async fn what_goes_to_this_pc_and_back_is_the_same() {
    let server = server(Login::Open);
    let movie = large().repeat(3);
    let files: [(&str, &[u8]); 4] = [
        ("읽어 보기.txt", "안녕하세요".as_bytes()),
        ("사진/바다/해 질 녘.txt", b"x"),
        ("사진/비어 있음.txt", b""),
        ("영상.mp4", &movie),
    ];
    for (name, content) in files {
        server.write(&format!("/srv/여행/{name}"), content);
    }
    server.make_folder("/srv/여행/빈 폴더");
    server.make_folder("/back");
    let app = App::new([("web", &server)]);
    let has_come = |folder: &str| {
        for (name, content) in files {
            assert!(app.read(&format!("{folder}/{name}")) == content, "{name}");
        }
        assert_eq!(app.names(&format!("{folder}/빈 폴더")), [""; 0]);
    };

    let done = app.download(["/srv/여행"], "down", Skip).await;
    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.problems(), []);
    has_come("down/여행");

    // It is there now, and one of the files is another one.
    app.file("down/여행/읽어 보기.txt", "mine");
    let done = app.download(["/srv/여행"], "down", Skip).await;
    assert_eq!(done.problems(), [("여행", DestinationExists)]);
    assert_eq!(app.names("down"), ["여행"]);
    let done = app.download(["/srv/여행"], "down", NewName).await;
    assert_eq!(done.job.status, CopyStatus::Succeeded);
    has_come("down/여행 - 복사본");
    assert_eq!(app.names("down"), ["여행", "여행 - 복사본"]);
    assert_eq!(app.read("down/여행/읽어 보기.txt"), b"mine");

    let has_gone = |folder: &str| {
        for (name, content) in files {
            assert!(
                server.read(&format!("{folder}/{name}")) == content,
                "{name}"
            );
        }
        assert_eq!(server.names(&format!("{folder}/빈 폴더")), [""; 0]);
    };
    let folder = app.pc("down/여행 - 복사본");
    for choice in [Overwrite, Skip, NewName] {
        let done = app.upload([&folder], "/back", choice).await;
        assert_eq!(done.job.status, CopyStatus::Succeeded);
        let why = [("여행 - 복사본", DestinationExists)];
        assert_eq!(done.problems(), why[..usize::from(choice == Skip)]);
        has_gone("/back/여행 - 복사본");
    }
    let names = server.names("/back");
    let [_, new] = &names[..] else {
        panic!("{names:?}");
    };
    has_gone(&format!("/back/{new}"));

    // Something of it has come or gone when it is cancelled.
    for (request, is_up) in [("read /srv/여행/영상.mp4", false), ("write /to/", true)] {
        server.make_folder("/to");
        let request_to = match is_up {
            true => app.up([folder.join("영상.mp4")], "/to"),
            false => app.down(["/srv/여행/영상.mp4"], "to"),
        };
        let plan = app.plan(request_to).await.unwrap();
        let (jobs, id) = (app.jobs.clone(), plan.id.clone());
        server.when(request, 3, move |_| jobs.cancel(&id));
        let done = app.start(&plan, Skip).await;
        assert_eq!(done.job.status, CopyStatus::Cancelled);
        assert_eq!((app.names("to"), server.names("/to")), (vec![], vec![]));
    }
}

#[tokio::test]
async fn download_never_overwrites() {
    let server = server(Login::Open);
    for name in ["there.txt", "small.txt"] {
        server.write(&format!("/srv/{name}"), "theirs");
    }
    server.write("/srv/large.bin", large());
    let app = App::new([("web", &server)]);
    app.file("down/there.txt", "mine");
    let sources = ["/srv/there.txt", "/srv/small.txt", "/srv/large.bin"];

    let plan = app.plan(app.down(sources, "down")).await.unwrap();
    assert_eq!(plan.conflict_count, 1);
    let refused = app.begin(&plan, Overwrite).unwrap_err();
    assert_eq!(refused.code, InvalidRequest);
    // Two of them come up while it runs.
    for name in ["small.txt", "large.bin"] {
        let path = app.pc(&format!("down/{name}"));
        server.when(&format!("read /srv/{name}"), 1, move |_| {
            fs::write(path, "mine").unwrap();
        });
    }
    let done = app.start(&plan, Skip).await;

    assert_eq!(
        done.problems(),
        [
            ("large.bin", DestinationExists),
            ("small.txt", DestinationExists),
            ("there.txt", DestinationExists)
        ]
    );
    assert_eq!((done.job.counts.skipped, done.job.counts.failed), (1, 2));
    assert_eq!(app.names("down"), ["large.bin", "small.txt", "there.txt"]);
    for name in ["large.bin", "small.txt", "there.txt"] {
        assert_eq!(app.read(&format!("down/{name}")), b"mine", "{name}");
    }

    let done = app.download(["/srv/there.txt"], "down", NewName).await;
    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(app.read("down/there.txt"), b"mine");
    assert_eq!(app.read("down/there - 복사본.txt"), b"theirs");
}

#[tokio::test]
async fn a_download_does_not_go_into_a_folder_that_is_there() {
    let server = server(Login::Open);
    server.write("/srv/site/index.html", "theirs");
    server.write("/srv/site/new.txt", "theirs");
    let app = App::new([("web", &server)]);
    app.file("down/site/index.html", "mine");

    let plan = app.plan(app.down(["/srv/site"], "down")).await.unwrap();
    // Nobody has to be asked about what is in it.
    assert_eq!((plan.conflict_count, plan.conflicts.len()), (1, 1));
    let done = app.start(&plan, Skip).await;

    assert_eq!(done.problems(), [("site", DestinationExists)]);
    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(app.names("down/site"), ["index.html"]);
    assert_eq!(app.read("down/site/index.html"), b"mine");
}

#[tokio::test]
async fn a_folder_that_cannot_be_entered_is_not_copied_as_an_empty_one() {
    let server = server(Login::Open);
    server.write("/srv/site/a.txt", "x");
    server.write("/srv/site/closed/b.txt", "x");
    server.change("/srv/site/closed", |folder| folder.mode = 0o040_600);
    let app = App::new([("web", &server)]);

    let done = app.download(["/srv/site"], "down", Skip).await;

    assert_eq!(done.problems(), [("closed", AccessDenied)]);
    assert_eq!(app.names("down/site"), ["a.txt"]);
}

#[tokio::test]
async fn a_download_does_not_go_where_a_junction_leads() {
    let server = server(Login::Open);
    server.write("/srv/site/index.html", "theirs");
    let app = App::new([("web", &server)]);
    app.file("elsewhere/index.html", "mine");
    fs::create_dir(app.pc("down")).unwrap();
    junction(&app.pc("down/site"), &app.pc("elsewhere"));

    let plan = app.plan(app.down(["/srv/site"], "down")).await.unwrap();
    assert_eq!(plan.conflict_count, 1);
    let done = app.start(&plan, Skip).await;

    assert_eq!(done.problems(), [("site", DestinationExists)]);
    assert_eq!(app.names("elsewhere"), ["index.html"]);
    let done = app.download(["/srv/site"], "down", NewName).await;
    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(app.names("elsewhere"), ["index.html"]);
    assert_eq!(app.read("elsewhere/index.html"), b"mine");
    assert_eq!(app.read("down/site - 복사본/index.html"), b"theirs");
}

/// The person has opened it and sees what is in there.
#[tokio::test]
async fn a_download_can_go_to_a_folder_that_was_opened_by_a_junction() {
    let server = server(Login::Open);
    server.write("/srv/site/index.html", "theirs");
    let app = App::new([("web", &server)]);
    app.file("elsewhere/mine.txt", "mine");
    junction(&app.pc("down"), &app.pc("elsewhere"));

    let done = app.download(["/srv/site"], "down", Skip).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(app.read("elsewhere/site/index.html"), b"theirs");
}

#[tokio::test]
async fn names_windows_cannot_hold_are_skipped_with_a_reason() {
    let server = server(Login::Open);
    let odd = [
        "a:b",
        "back\\slash",
        "CON",
        "nul.txt",
        "q?",
        "space ",
        "tab\tin",
        "tail.",
    ];
    for name in odd {
        server.write(&format!("/srv/site/{name}"), "x");
    }
    server.write("/srv/site/COM1/inside.txt", "x");
    for name in ["A.txt", "a.txt", "b.txt"] {
        server.write(&format!("/srv/site/{name}"), name);
    }
    server.show("/srv/site", vec![Shown::new(b"\xFF", FILE)]);
    let app = App::new([("web", &server)]);

    let plan = app.plan(app.down(["/srv/site"], "down")).await.unwrap();
    assert_eq!(plan.skipped_count, 11);
    let done = app.start(&plan, Skip).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    let shown = odd.map(|name| {
        if name == "tab\tin" {
            r"tab\x09in"
        } else {
            name
        }
    });
    let mut wanted: Vec<_> = shown.map(|name| (name, NameNotAllowed)).into();
    wanted.extend([
        ("COM1", NameNotAllowed),
        ("a.txt", NameCaseConflict),
        (r"\xFF", NameNotText),
    ]);
    wanted.sort_by_key(|(name, _)| *name);
    let mut problems = done.problems();
    problems.sort_by_key(|(name, _)| *name);
    assert_eq!(problems, wanted);
    assert_eq!(app.names("down/site"), ["A.txt", "b.txt"]);
    assert_eq!(app.read("down/site/A.txt"), b"A.txt");
}

#[tokio::test]
async fn a_server_name_cannot_escape_the_target_folder() {
    let server = server(Login::Open);
    server.make_folder("/srv/site");
    // All of them can be read there by their paths.
    let odd = [r"..\evil", r"C:\evil", r"\\pc\evil", r"\evil", "a:evil"];
    for name in odd {
        server.write(&format!("/srv/site/{name}"), "x");
    }
    server.write("/srv/evil", "x");
    let more = ["../evil", "..", "../../srv/evil"];
    let more = more.map(|name| Shown::new(name, FILE));
    server.show("/srv/site", more.into());
    let app = App::new([("web", &server)]);

    let done = app.download(["/srv/site"], "a/down", Skip).await;

    assert_eq!(count(&server, "open "), 0);
    assert_eq!(done.of(ItemStatus::Changed).len(), 1);
    let why: Vec<_> = done.problems().iter().map(|it| it.1).collect();
    assert_eq!(why, [NameNotAllowed; 7]);
    assert_eq!(app.names("a/down"), ["site"]);
    assert_eq!(app.names("a/down/site"), [""; 0]);
    assert_eq!(app.names("a"), ["down"]);
    assert_eq!(app.names(""), ["a"]);
}

#[tokio::test]
async fn links_inside_folders_do_not_loop() {
    let server = server(Login::Open);
    server.write("/srv/site/a/file.txt", "x");
    server.link("/srv/site/a/itself", ".");
    server.link("/srv/site/a/top", "/srv");
    server.link("/srv/site/dead", "/nowhere");
    // Two ways to the same place are no loop.
    server.link("/srv/site/b", "a");
    let app = App::new([("web", &server)]);

    let done = app.download(["/srv/site"], "down", Skip).await;

    assert_eq!(app.names("down/site"), ["a", "b"]);
    assert_eq!(app.names("down/site/a"), ["file.txt"]);
    assert_eq!(app.names("down/site/b"), ["file.txt"]);
    assert_eq!(
        done.problems(),
        [
            ("dead", NotFound),
            ("itself", LinkLoop),
            ("itself", LinkLoop),
            ("top", LinkLoop),
            ("top", LinkLoop)
        ]
    );
}

/// Such a server takes a path for real as it is. Nobody can see there whether a
/// link leads back, and it does so for about forty times.
#[tokio::test]
async fn folders_behind_links_are_left_out_where_nobody_tells_where_they_are() {
    let server = server(Login::Open);
    server.disk().real_is_text = true;
    server.write("/srv/site/deep/page.html", "x");
    server.link("/srv/site/deep/up", "..");
    server.link("/srv/site/file", "/data/file");
    server.write("/data/file", "of a link");
    server.link("/srv/latest", "site");
    let app = App::new([("web", &server)]);

    let done = app.download(["/srv/latest"], "down", Skip).await;

    assert_eq!(done.problems(), [("up", LinkSkipped)]);
    assert_eq!(app.names("down/latest"), ["deep", "file"]);
    assert_eq!(app.names("down/latest/deep"), ["page.html"]);
    assert_eq!(app.read("down/latest/file"), b"of a link");
}

/// Whoever opens a pipe waits for whoever writes into it.
#[tokio::test]
async fn only_files_and_folders_are_fetched() {
    let server = server(Login::Open);
    let kinds = [0o010_644, 0o020_644, 0o060_644, 0o140_644];
    for (name, mode) in ["pipe", "tty", "disk", "socket"].into_iter().zip(kinds) {
        server.disk().put(&format!("/srv/{name}"), mode, b"");
    }
    let app = App::new([("web", &server)]);

    let done = app.download(["/srv"], "down", Skip).await;

    let wanted = ["disk", "pipe", "socket", "tty"].map(|name| (name, SpecialFile));
    assert_eq!(done.problems(), wanted);
    assert_eq!(count(&server, "open "), 0);
}

#[tokio::test]
async fn a_cut_connection_leaves_no_half_file_on_this_pc() {
    let server = server(Login::Open);
    server.write("/srv/large.bin", large());
    let app = App::new([("web", &server)]);
    server.when("read /srv/large.bin", 3, |server| server.drop_connections());

    let done = app.download(["/srv/large.bin"], "down", Skip).await;

    assert_eq!(done.job.failure, Some(Fault::new(RemoteDisconnected)));
    assert_eq!(app.names("down"), [""; 0]);
}

/// As a log that is emptied, and one that is written on after that.
#[tokio::test]
async fn a_file_that_is_cut_while_it_is_fetched_is_not_taken_for_a_whole_one() {
    let server = TestServer::start(TestServerOptions {
        latency: Duration::from_millis(20),
        ..Default::default()
    });
    server.write("/srv/emptied", large().repeat(2));
    server.write("/srv/filled", large().repeat(2));
    let app = App::new([("web", &server)]);
    for log in ["/srv/emptied", "/srv/filled"] {
        server.when(&format!("read {log}"), 4, move |server| {
            server.change(log, |file| file.data.clear());
        });
    }
    // Some of the reads that were on their way with the one before get
    // something again.
    server.when("read /srv/filled", 5, |server| {
        server.change("/srv/filled", |file| file.data = large().repeat(2));
    });

    let done = app.download(["/srv/emptied", "/srv/filled"], "down", Skip);

    let changed = [("emptied", RemoteChanged), ("filled", RemoteChanged)];
    assert_eq!(done.await.problems(), changed);
    assert_eq!(app.names("down"), [""; 0]);
}

// ------------------------------------------------- on and between servers

#[tokio::test]
async fn a_same_server_copy_does_not_pass_through_the_pc() {
    let server = server(Login::Open);
    server.write("/srv/site/large.bin", large());
    server.write("/srv/site/nothing", "");
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);

    let done = app.copy(["web/srv/site"], "web/backup", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.job.kind, JobKind::ServerCopy);
    assert_eq!(done.job.bytes_copied, LARGE as u64);
    assert!(server.read("/backup/site/large.bin") == large());
    assert_eq!(server.names("/backup/site"), ["large.bin", "nothing"]);
    // Of the other one only that there is nothing in it.
    let reads = count(&server, "read /srv/site/large.bin");
    assert_eq!((reads, count(&server, "write ")), (0, 0));
    assert!(count(&server, "copy-data ") > 0);
}

#[tokio::test]
async fn an_old_server_copies_through_the_pc() {
    let server = TestServer::start(TestServerOptions {
        no_copy_data: true,
        ..Default::default()
    });
    server.write("/srv/large.bin", large());
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);

    let done = app.copy(["web/srv/large.bin"], "web/backup", Overwrite);

    assert_eq!(done.await.job.status, CopyStatus::Succeeded);
    assert!(server.read("/backup/large.bin") == large());
}

/// Everything is in memory here but for what the app writes. The other tests
/// write files too, so this one runs in a process of its own, with a folder of
/// its own for all that is only there for a while.
#[tokio::test]
async fn a_copy_between_servers_leaves_no_file_on_the_pc() {
    let Some(temp) = env::var_os("PROJECTPANE_TEST_ALONE") else {
        let temp = tempfile::tempdir().unwrap();
        let mut alone = Command::new(env::current_exe().unwrap());
        alone.args(["--exact", "a_copy_between_servers_leaves_no_file_on_the_pc"]);
        for name in ["PROJECTPANE_TEST_ALONE", "TEMP", "TMP"] {
            alone.env(name, temp.path());
        }
        return run(alone.current_dir(temp.path()));
    };
    let temp = PathBuf::from(temp);
    let (web, db) = (server(Login::Open), server(Login::Open));
    web.write("/srv/site/large.bin", large());
    web.write("/srv/site/small", "small");
    web.link("/srv/site/link", "small");
    db.write("/data/site/small", "old");
    let app = App::new([("web", &web), ("db", &db)]);
    let request = app.over(["web/srv/site"], "db/data");
    let plan = app.plan(request).await.unwrap();
    let before = all_files(&temp);
    assert!(before.len() > 3);
    // Nor is there one in the middle of it.
    db.when("write /data/site/.projectpane-", 3, |db| db.stall());

    app.begin(&plan, Overwrite).unwrap();
    until(|| count(&db, "write /data/site/.projectpane-") >= 3).await;
    assert_eq!(all_files(&temp), before);
    db.go_on();
    let done = app.end(&plan.id).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert!(db.read("/data/site/large.bin") == large());
    assert_eq!(db.read("/data/site/small"), b"small");
    // What it leads to need not be on the other one.
    assert_eq!(db.inode("/data/site/link").unwrap().data, b"small");
    assert_eq!(all_files(&temp), before);
}

/// In a file that is written in place nothing would be left to read.
#[tokio::test]
async fn copying_a_file_onto_itself_changes_nothing_in_it() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "content");
    server.change("/srv/a.txt", |file| {
        (file.mode, file.uid) = (0o100_666, OTHER);
    });
    let before = server.inode("/srv/a.txt");
    server.link("/other/a.txt", "/srv/a.txt");
    // Two names for one server.
    let app = App::new([("web", &server), ("web2", &server)]);

    for (source, target) in [
        ("web/srv/a.txt", "web/other"),
        ("web/srv/a.txt", "web2/srv"),
        ("web2/other/a.txt", "web/srv"),
    ] {
        let done = app.copy([source], target, Overwrite).await;
        assert_eq!(done.job.status, CopyStatus::Succeeded, "{source} {target}");
        assert_eq!(server.inode("/srv/a.txt"), before, "{source} {target}");
    }
    let changes = ["write ", "truncate "].map(|request| count(&server, request));
    assert_eq!(changes, [0, 0]);

    // On one server it is the link that would take the place of the file.
    let done = app.copy(["web/other/a.txt"], "web/srv", Overwrite).await;
    assert_eq!(done.problems(), [("a.txt", SameFile)]);
    assert_eq!(server.read("/srv/a.txt"), b"content");
}

/// Two servers can have one disk, and not show the same about a file.
#[tokio::test]
async fn a_file_that_looks_different_elsewhere_is_not_emptied_either() {
    let server = server(Login::Open);
    let content = [large(), b"content".to_vec()];
    for (name, content) in ["large", "small"].into_iter().zip(&content) {
        server.write(&format!("/srv/{name}"), content);
        server.change(&format!("/srv/{name}"), |file| {
            (file.mode, file.uid) = (0o100_666, OTHER);
        });
    }
    let nobody = TestServerOptions {
        owner: Some(65_534),
        ..Default::default()
    };
    let nas = server.beside(nobody);
    let app = App::new([("web", &server), ("nas", &nas)]);

    let sources = ["nas/srv/large", "nas/srv/small"];
    let done = app.copy(sources, "web/srv", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert!(server.read("/srv/large") == content[0]);
    assert_eq!(server.read("/srv/small"), content[1]);
}

/// There it cannot be seen by its size whether all of it was copied.
#[tokio::test]
async fn a_file_of_the_same_size_that_is_written_in_place_is_whole() {
    let server = server(Login::Open);
    server.write("/srv/a.bin", large());
    server.write("/backup/a.bin", vec![7; LARGE]);
    server.change("/backup/a.bin", |file| {
        (file.mode, file.uid) = (0o100_666, OTHER);
    });
    server.copy_too_little();
    let app = App::new([("web", &server)]);

    let done = app.copy(["web/srv/a.bin"], "web/backup", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert!(server.read("/backup/a.bin") == large());
}

#[tokio::test]
async fn files_can_be_copied_again_to_a_server_that_cannot_swap_them() {
    let server = TestServer::start(TestServerOptions {
        no_posix_rename: true,
        ..Default::default()
    });
    server.write("/srv/a.txt", "content");
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);

    for _ in 0..2 {
        let done = app.copy(["web/srv/a.txt"], "web/backup", Overwrite).await;
        assert_eq!(done.job.status, CopyStatus::Succeeded);
        assert_eq!(server.read("/backup/a.txt"), b"content");
    }
}

#[tokio::test]
async fn a_folder_cannot_be_copied_into_itself() {
    let server = server(Login::Open);
    server.write("/srv/site/a/file", "x");
    server.link("/way", "/srv/site/a");
    let app = App::new([("web", &server)]);

    for target in ["web/srv/site", "web/srv/site/a", "web/way"] {
        let request = app.over(["web/srv/site"], target);
        let refused = app.plan(request).await.unwrap_err();
        assert_eq!(refused.code, IntoItself, "{target}");
    }
    assert_eq!(server.names("/srv/site"), ["a"]);
    assert_eq!(server.names("/srv/site/a"), ["file"]);
}

#[tokio::test]
async fn a_link_copied_on_one_server_stays_a_link() {
    let server = server(Login::Open);
    server.write("/srv/site/a/file", "x");
    server.link("/srv/site/b", "a");
    server.link("/srv/site/dead", "/nowhere");
    server.link("/srv/round", "site");
    server.write("/backup/round", "a file");
    let app = App::new([("web", &server)]);

    let done = app.copy(["web/srv/site", "web/srv/round"], "web/backup", Overwrite);

    assert_eq!(done.await.job.status, CopyStatus::Succeeded);
    for (path, target) in [
        ("/backup/site/b", "a"),
        ("/backup/site/dead", "/nowhere"),
        ("/backup/round", "site"),
    ] {
        let link = server.inode(path).unwrap().target();
        assert_eq!(link.unwrap(), target.as_bytes(), "{path}");
    }
    assert_eq!(server.names("/backup"), ["round", "site"]);
    // How the server takes the two paths is only tried out once.
    assert_eq!(count(&server, "symlink "), 3 + 1);
}

#[tokio::test]
async fn a_link_replaces_one_whose_folder_is_gone() {
    let server = server(Login::Open);
    server.write("/srv/releases/2/file", "x");
    server.link("/srv/latest", "releases/2");
    server.link("/backup/latest", "/gone/releases/1");
    let app = App::new([("web", &server)]);

    let done = app.copy(["web/srv/latest"], "web/backup", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    let link = server.inode("/backup/latest").unwrap();
    assert_eq!(link.target().unwrap(), b"releases/2");
    assert_eq!(server.names("/backup"), ["latest"]);
}

/// It says the same when the person is asked, and nothing is to be done then.
#[tokio::test]
async fn a_link_that_changed_since_the_question_is_not_told_as_copied() {
    let server = server(Login::Open);
    server.link("/srv/latest", "site");
    server.link("/backup/latest", "site");
    let app = App::new([("web", &server)]);
    let request = app.over(["web/srv/latest"], "web/backup");
    let plan = app.plan(request).await.unwrap();
    server.put_a_link("/backup/latest", "other");

    let done = app.start(&plan, Overwrite).await;

    assert_eq!(done.problems(), [("latest", RemoteChanged)]);
    assert_eq!(server.inode("/backup/latest").unwrap().data, b"other");
}

#[tokio::test]
async fn a_link_does_not_replace_what_is_new_there() {
    let server = server(Login::Open);
    server.link("/srv/latest", "site");
    server.write("/backup/latest", "a file");
    let app = App::new([("web", &server)]);
    server.when("symlink ", 1, |server| {
        server.write("/backup/latest", "of somebody else");
    });

    let done = app.copy(["web/srv/latest"], "web/backup", Overwrite).await;

    assert_eq!(done.problems(), [("latest", RemoteChanged)]);
    assert_eq!(server.read("/backup/latest"), b"of somebody else");
    assert_eq!(server.names("/backup"), ["latest"]);
}

#[tokio::test]
async fn a_copy_keeps_mode_and_time() {
    let server = server(Login::Open);
    for (path, mode) in [("/srv/run.sh", 0o104_751), ("/srv/there", 0o100_755)] {
        server.write(path, "#!/bin/sh");
        server.change(path, |file| {
            (file.mode, file.time) = (mode, 1_600_000_000);
        });
    }
    server.write("/srv/closed/file", "x");
    server.make_folder("/srv/closed/deep");
    server.change("/srv/closed/deep", |folder| folder.mode = 0o040_511);
    server.change("/srv/closed", |folder| folder.mode = 0o040_550);
    server.write("/backup/there", "old");
    server.change("/backup/there", |file| file.mode = 0o100_600);
    let app = App::new([("web", &server)]);

    let sources = ["web/srv/run.sh", "web/srv/there", "web/srv/closed"];
    let done = app.copy(sources, "web/backup", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    let run = server.inode("/backup/run.sh").unwrap();
    assert_eq!((run.mode, run.time), (0o100_751, 1_600_000_000));
    let there = server.inode("/backup/there").unwrap();
    assert_eq!((there.mode, there.time), (0o100_600, 1_600_000_000));
    assert_eq!(there.data, b"#!/bin/sh");
    for (folder, mode) in [("closed", 0o040_550), ("closed/deep", 0o040_511)] {
        let there = server.inode(&format!("/backup/{folder}")).unwrap();
        assert_eq!(there.mode, mode);
    }
    assert_eq!(server.read("/backup/closed/file"), b"x");
    // Nobody can go through the one above any more after it is changed.
    let modes: Vec<_> = server.requests();
    let place = |folder: &str| {
        let request = format!("lsetstat {folder}");
        modes.iter().rposition(|it| *it == request).unwrap()
    };
    assert!(place("/backup/closed/deep") < place("/backup/closed"));
}

/// Nobody was asked about it.
#[tokio::test]
async fn a_folder_that_comes_up_after_the_question_is_not_gone_into() {
    let server = server(Login::Open);
    server.write("/srv/site/index.html", "new");
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);
    let there = app.plan(app.over(["web/srv/site"], "web/backup"));
    let there = there.await.unwrap();
    let here = app.plan(app.down(["/srv/site"], "down")).await.unwrap();
    server.make_folder("/backup/site");
    server.change("/backup/site", |folder| folder.mode = 0o040_700);
    fs::create_dir(app.pc("down/site")).unwrap();

    let there = app.start(&there, Overwrite).await;
    let here = app.start(&here, Skip).await;

    for done in [there, here] {
        assert_eq!(done.problems(), [("site", DestinationExists)]);
        assert_eq!(done.job.status, CopyStatus::Failed);
    }
    assert_eq!(server.inode("/backup/site").unwrap().mode, 0o040_700);
    assert_eq!(server.names("/backup/site"), [""; 0]);
    assert_eq!(app.names("down/site"), [""; 0]);
}

/// Some versions of OpenSSH say that a copy has worked when the disk was full.
#[tokio::test]
async fn a_short_copy_is_not_taken_for_a_whole_one() {
    let server = server(Login::Open);
    server.write("/srv/new", large());
    server.write("/srv/there", large());
    server.write("/backup/there", "old");
    server.copy_too_little();
    let app = App::new([("web", &server)]);

    let sources = ["web/srv/new", "web/srv/there"];
    let done = app.copy(sources, "web/backup", Overwrite).await;

    assert_eq!(done.problems(), [("new", IoError), ("there", IoError)]);
    assert_eq!(server.names("/backup"), ["there"]);
    assert_eq!(server.read("/backup/there"), b"old");
}

/// A large file takes several requests, and it can be one in the middle that
/// was not carried out to its end.
#[tokio::test]
async fn a_gap_in_a_copy_is_noticed() {
    let server = server(Login::Open);
    server.write("/srv/a.bin", large().repeat(18));
    server.write("/backup/a.bin", "old");
    server.cut_copy(1);
    let app = App::new([("web", &server)]);

    let done = app.copy(["web/srv/a.bin"], "web/backup", Overwrite).await;

    assert_eq!(done.problems(), [("a.bin", IoError)]);
    assert_eq!(server.names("/backup"), ["a.bin"]);
    assert_eq!(server.read("/backup/a.bin"), b"old");
}

#[tokio::test]
async fn a_copy_into_its_own_folder_gets_a_new_name() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "content");
    server.write("/srv/site/file", "x");
    server.link("/way", "/srv");
    let app = App::new([("web", &server)]);

    for choice in [Overwrite, Skip, NewName] {
        let sources = ["web/srv/a.txt", "web/srv/site"];
        let plan = app.plan(app.over(sources, "web/way")).await.unwrap();
        // There is nothing to ask.
        assert_eq!(plan.conflict_count, 0);
        let done = app.start(&plan, choice).await;
        assert_eq!(done.job.status, CopyStatus::Succeeded);
    }

    assert_eq!(
        server.names("/srv"),
        [
            "a - 복사본 (2).txt",
            "a - 복사본 (3).txt",
            "a - 복사본.txt",
            "a.txt",
            "site",
            "site - 복사본",
            "site - 복사본 (2)",
            "site - 복사본 (3)"
        ]
    );
    assert_eq!(server.read("/srv/a - 복사본 (3).txt"), b"content");
    assert_eq!(server.names("/srv/site - 복사본 (3)"), ["file"]);
}

// --------------------------------------------------------------- the jobs

#[tokio::test]
async fn outcomes_are_read_in_pages() {
    let server = server(Login::Open);
    server.write("/srv/there", "there");
    let app = App::new([("web", &server)]);
    for n in 0..39 {
        app.file(&format!("many/{n}"), "x");
    }
    let sources = [app.file("there", "x"), app.pc("many")];
    let done = app.upload(sources, "/srv", Skip).await;
    assert_eq!((done.job.outcome_count, done.outcomes.len()), (41, 41));
    assert_eq!(done.job.counts.skipped, 1);

    let page = |offset, limit, filter| {
        let page = app.jobs.outcomes(&done.job.id, offset, limit, filter);
        page.unwrap()
    };
    let first = page(0, 16, OutcomeFilter::All);
    assert_eq!(
        (first.items.len(), first.next_offset, first.done),
        (16, 16, false)
    );
    let last = page(32, 16, OutcomeFilter::All);
    assert_eq!(
        (last.items.len(), last.next_offset, last.done),
        (9, 41, true)
    );
    let none = page(0, 16, OutcomeFilter::Problems);
    assert_eq!((none.items.len(), none.done), (0, true));
    let gone = app.jobs.outcomes("gone", 0, 16, OutcomeFilter::All);
    assert_eq!(gone.unwrap_err().code, NotFound);
}

#[tokio::test]
async fn a_plan_can_be_given_up() {
    let server = server(Login::Open);
    server.make_folder("/srv");
    let app = App::new([("web", &server)]);
    let request = app.up([app.file("a.txt", "x")], "/srv");
    let plan = app.plan(request.clone()).await.unwrap();

    app.transfers.cancel(&plan.id);

    let gone = app.begin(&plan, Overwrite).unwrap_err();
    assert_eq!(gone.code, StaleRequest);
    assert_eq!(app.jobs.list().len(), 0);
    // Also before it is complete.
    let before = count(&server, "stat /srv");
    server.hang_at("/srv");
    let planning = app.plan_as("early".into(), request);
    let (plan, ()) = tokio::join!(planning, async {
        until(|| count(&server, "stat /srv") > before).await;
        app.transfers.cancel("early");
    });
    assert_eq!(plan.unwrap_err().code, Cancelled);
}

/// To find out what is chosen can take a while, too.
#[tokio::test]
async fn a_plan_that_is_given_up_while_its_items_are_collected_looks_at_nothing() {
    let server = server(Login::Open);
    server.make_folder("/srv");
    let app = App::new([("web", &server)]);
    let request = app.up([app.file("a.txt", "x")], "/srv");
    let (given, go_on) = (OnceLock::new(), Notify::new());
    let collect = |stop: Stop| {
        let _ = given.set(stop);
        async {
            go_on.notified().await;
            Ok(request)
        }
    };

    let planning = app.transfers.plan("early".into(), collect);
    let (plan, ()) = tokio::join!(planning, async {
        until(|| given.get().is_some()).await;
        app.transfers.cancel("early");
        go_on.notify_one();
    });

    assert_eq!(plan.unwrap_err().code, Cancelled);
    // It is still told to a thread that nobody waits for any more.
    let told = given.get().unwrap().check();
    assert_eq!(told.unwrap_err().code, Cancelled);
    assert_eq!(server.connections(), 0);
    let start = app.transfers.start("early", Skip, NameLanguage::Ko);
    assert_eq!(start.unwrap_err().code, StaleRequest);
}

#[tokio::test]
async fn two_jobs_run_side_by_side_and_keep_the_server_connected() {
    let server = TestServer::start(TestServerOptions {
        rate: Some(4_000_000),
        ..Default::default()
    });
    server.make_folder("/srv");
    server.write("/srv/there", large());
    let app = App::new([("web", &server)]);
    let up = app.up([app.file("large", vec![7; 4 * LARGE])], "/srv");
    let up = app.plan(up).await.unwrap();
    let down = app.plan(app.down(["/srv/there"], "down")).await.unwrap();

    app.begin(&up, Overwrite).unwrap();
    app.begin(&down, Skip).unwrap();
    assert!(app.jobs.is_active());
    let (up, down) = tokio::join!(app.end(&up.id), app.end(&down.id));

    assert_eq!(up.job.status, CopyStatus::Succeeded);
    assert_eq!(down.job.status, CopyStatus::Succeeded);
    assert!(!app.jobs.is_active());
    assert_eq!(app.jobs.list().len(), 2);
    assert!(app.read("down/there") == large());
}

/// Both have a file open there, and no answer comes any more.
async fn two_silent_uploads(server: &TestServer, app: &App) -> [String; 2] {
    server.make_folder("/srv");
    let plan = async |name| {
        let request = app.up([app.file(name, "content")], "/srv");
        app.plan(request).await.unwrap()
    };
    let plans = [plan("one").await, plan("two").await];
    server.when("open /srv/", 2, |server| server.stall());
    for plan in &plans {
        app.begin(plan, Overwrite).unwrap();
    }
    until(|| count(server, "open /srv/") == 2).await;
    plans.map(|plan| plan.id)
}

#[tokio::test]
async fn cancelling_a_job_leaves_the_others_alone() {
    let server = server(Login::Open);
    let app = App::new([("web", &server)]);
    let [one, two] = two_silent_uploads(&server, &app).await;

    app.jobs.cancel(&one);
    time_goes_by(Duration::from_secs(30)).await;
    assert!(app.job(&two).status.active());
    server.go_on();

    assert_eq!(app.end(&one).await.job.status, CopyStatus::Cancelled);
    assert_eq!(app.end(&two).await.job.status, CopyStatus::Succeeded);
    assert_eq!(server.names("/srv"), ["two"]);
}

#[tokio::test]
async fn cancelled_jobs_do_not_wait_for_a_silent_server() {
    let server = server(Login::Open);
    let app = App::new([("web", &server)]);
    let jobs = two_silent_uploads(&server, &app).await;

    for job in &jobs {
        app.jobs.cancel(job);
    }
    time_goes_by(Duration::from_secs(14)).await;

    for job in &jobs {
        assert_eq!(app.end(job).await.job.status, CopyStatus::Cancelled);
    }
    // They are removed over a new connection.
    assert_eq!(server.names("/srv"), [""; 0]);
}

#[tokio::test]
async fn a_job_without_an_answer_does_not_end_the_others() {
    let (server, other) = (server(Login::Open), server(Login::Open));
    server.make_folder("/srv");
    other.write("/data/two", "content");
    let app = App::new([("web", &server), ("db", &other)]);
    let one = app.up([app.file("one", "content")], "/srv");
    let one = app.plan(one).await.unwrap();
    let two = app.over(["db/data/two"], "web/srv");
    let two = app.plan(two).await.unwrap();
    // This one waits for the other server first.
    other.when("read /data/two", 1, |other| other.stall());
    app.begin(&two, Overwrite).unwrap();
    until(|| count(&other, "read /data/two") > 0).await;
    let opened = count(&server, "open /srv/");
    server.when("open /srv/", 1, |server| server.stall());
    app.begin(&one, Overwrite).unwrap();
    until(|| count(&server, "open /srv/") > opened).await;
    time_goes_by(Duration::from_secs(40)).await;
    let before = server.requests().len();
    other.go_on();
    until(|| server.requests().len() > before).await;

    // The first one has waited for a minute, and gives up to clean up as well.
    time_goes_by(Duration::from_secs(45)).await;
    let failure = app.end(&one.id).await.job.failure.unwrap();
    assert_eq!(failure.code, Timeout);
    server.go_on();

    assert_eq!(app.end(&two.id).await.job.status, CopyStatus::Succeeded);
    assert_eq!(server.read("/srv/two"), b"content");
}

/// It closes once the jobs have ended.
#[tokio::test]
async fn closing_the_app_leaves_nothing_half_written() {
    let server = server(Login::Open);
    server.write("/srv/a.bin", "old");
    let app = App::new([("web", &server)]);
    let plan = app.up([app.file("a.bin", large())], "/srv");
    let plan = app.plan(plan).await.unwrap();
    let next = app.up([app.file("b.bin", "new")], "/srv");
    let next = app.plan(next).await.unwrap();
    let jobs = app.jobs.clone();
    server.when("write /srv/", 2, move |_| jobs.close(true));

    app.begin(&plan, Overwrite).unwrap();
    let done = app.end(&plan.id).await;

    assert_eq!(done.job.status, CopyStatus::Cancelled);
    assert!(!app.jobs.is_active());
    assert_eq!(server.names("/srv"), ["a.bin"]);
    assert_eq!(server.read("/srv/a.bin"), b"old");
    assert_eq!(app.begin(&next, Overwrite).unwrap_err().code, Busy);
}

#[tokio::test]
async fn a_search_for_free_names_can_be_cancelled() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "there");
    let app = App::new([("web", &server)]);
    let plan = app.up([app.file("a.txt", "new")], "/srv");
    let plan = app.plan(plan).await.unwrap();
    server.when("opendir /srv", 1, |server| server.stall());
    app.begin(&plan, NewName).unwrap();
    until(|| count(&server, "opendir /srv") == 1).await;

    app.jobs.cancel(&plan.id);

    assert_eq!(app.end(&plan.id).await.job.status, CopyStatus::Cancelled);
    assert_eq!(server.names("/srv"), ["a.txt"]);
}

#[tokio::test]
async fn a_server_that_needs_a_login_is_not_asked_for_it() {
    let server = server(Login::Password("right"));
    let app = App::new([("web", &server)]);
    let request = app.up([app.file("a.txt", "x")], "/srv");

    let refused = app.plan(request).await.unwrap_err();

    assert_eq!(refused.code, LoginNeeded);
    assert_eq!(app.hub.prompts().len(), 0);
}
