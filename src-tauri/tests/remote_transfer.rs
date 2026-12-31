#![cfg(windows)]
//! Copies to, from and between servers. With the ssh.exe of Windows and test
//! servers, and without anything of the user's own.

#[path = "support/credentials.rs"]
mod credentials;
#[path = "support/ssh_client.rs"]
mod ssh_client;
#[path = "support/ssh_server.rs"]
mod ssh_server;

use std::{
    fs::{self, FileTimes},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use FaultCode::*;
use credentials::MemoryCredentials;
use projectpane_core::{
    domain::{
        Fault, FaultCode,
        operations::ItemStatus,
        remote::{RemotePath, ServerName},
    },
    persistence::servers::ServerStore,
    platform::credentials::Secret,
    services::{
        copy_jobs::{CopyStatus, JobKind, NameLanguage, OutcomeFilter, Snapshot},
        remote::{
            ConnectHow, RemoteHub,
            jobs::RemoteJobs,
            logins::LoginAnswer,
            transfer::{
                Choice::{self, NewName, Overwrite, Skip},
                RemoteTransfers, TransferPlan, TransferRequest,
            },
        },
    },
};
use ssh_client::{HELPER, SOON, home, host, run, server, until};
use ssh_server::{Login, Shown, TestServer, TestServerOptions, disk::OTHER};
use tempfile::TempDir;
use tokio::time::timeout;

const FILE: u32 = 0o100_644;
/// More than one request can hold.
const LARGE: usize = 1_000_000;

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
    server.write("/srv/a.txt", "old");
    let app = App::new([("web", &server)]);
    let files = [app.file("a.txt", "new"), app.file("b.txt", "new")];

    let done = app.upload(files, "/srv", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(server.names("/srv"), ["a.txt", "b.txt"]);
    assert_eq!(server.read("/srv/a.txt"), b"new");
    // Known beforehand, so it is sent only once.
    assert_eq!(count(&server, "write "), 2);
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

#[tokio::test]
async fn a_name_that_is_taken_meanwhile_is_not_overwritten() {
    let server = server(Login::Open);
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

#[tokio::test]
async fn skipping_leaves_what_is_there_and_adds_the_rest() {
    let server = server(Login::Open);
    server.write("/srv/site/index.html", "old");
    let app = App::new([("web", &server)]);
    app.file("site/index.html", "new");
    app.file("site/new.txt", "new");

    let done = app.upload([app.pc("site")], "/srv", Skip).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.problems(), [("index.html", DestinationExists)]);
    assert_eq!(done.job.counts.skipped, 1);
    assert_eq!(server.read("/srv/site/index.html"), b"old");
    assert_eq!(server.read("/srv/site/new.txt"), b"new");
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
    let link = app.pc("site/link");
    run(Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&link)
        .arg(app.pc("elsewhere")));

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
    app.jobs.cancel(&plan.id).unwrap();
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
    let evil = [
        r"..\evil",
        "../evil",
        "..",
        r"C:\evil",
        "/evil",
        r"\\pc\evil",
    ];
    let evil = evil.map(|name| Shown::new(name, FILE));
    server.show("/srv/site", evil.into());
    let app = App::new([("web", &server)]);

    let done = app.download(["/srv/site"], "a/down", Skip).await;

    assert_eq!(done.of(ItemStatus::Changed).len(), 1);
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

#[tokio::test]
async fn a_file_that_grows_while_it_is_fetched_is_whole() {
    let server = server(Login::Open);
    server.write("/srv/log", large());
    let app = App::new([("web", &server)]);
    server.when("read /srv/log", 2, |server| {
        server.change("/srv/log", |file| file.data.extend(large()));
    });

    let done = app.download(["/srv/log"], "down", Skip).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert!(app.read("down/log") == large().repeat(2));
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
    assert_eq!((count(&server, "read "), count(&server, "write ")), (0, 0));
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

#[tokio::test]
async fn a_copy_between_servers_leaves_no_file_on_the_pc() {
    let (web, db) = (server(Login::Open), server(Login::Open));
    web.write("/srv/site/large.bin", large());
    web.write("/srv/site/small", "small");
    web.link("/srv/site/link", "small");
    db.write("/data/site/small", "old");
    let app = App::new([("web", &web), ("db", &db)]);
    let request = app.over(["web/srv/site"], "db/data");
    let plan = app.plan(request).await.unwrap();
    let before = app.files();

    let done = app.start(&plan, Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert!(db.read("/data/site/large.bin") == large());
    assert_eq!(db.read("/data/site/small"), b"small");
    // What it leads to need not be on the other one.
    assert_eq!(db.inode("/data/site/link").unwrap().data, b"small");
    assert_eq!(app.files(), before);
}

/// In a file that is written in place nothing would be left to read.
#[tokio::test]
async fn copying_a_file_onto_itself_never_empties_it() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "content");
    server.change("/srv/a.txt", |file| {
        (file.mode, file.uid) = (0o100_666, OTHER);
    });
    server.link("/other/a.txt", "/srv/a.txt");
    // Two names for one server.
    let app = App::new([("web", &server), ("web2", &server)]);

    for (source, target) in [
        ("web/srv/a.txt", "web/other"),
        ("web/other/a.txt", "web/srv"),
        ("web/srv/a.txt", "web2/srv"),
        ("web2/other/a.txt", "web/srv"),
    ] {
        let done = app.copy([source], target, Overwrite).await;
        if done.job.status != CopyStatus::Succeeded {
            assert_eq!(done.problems(), [("a.txt", SameFile)], "{source} {target}");
        }
        assert_eq!(server.read("/srv/a.txt"), b"content", "{source} {target}");
        assert_eq!(count(&server, "write "), 0, "{source} {target}");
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
        let request = format!("setstat {folder}");
        modes.iter().rposition(|it| *it == request).unwrap()
    };
    assert!(place("/backup/closed/deep") < place("/backup/closed"));
}

#[tokio::test]
async fn a_folder_that_comes_up_meanwhile_keeps_its_mode() {
    let server = server(Login::Open);
    server.write("/srv/site/index.html", "new");
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);
    let plan = app.over(["web/srv/site"], "web/backup");
    let plan = app.plan(plan).await.unwrap();
    server.make_folder("/backup/site");
    server.change("/backup/site", |folder| folder.mode = 0o040_700);

    let done = app.start(&plan, Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(server.inode("/backup/site").unwrap().mode, 0o040_700);
    assert_eq!(server.read("/backup/site/index.html"), b"new");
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
    server.make_folder("/srv");
    server.write("/srv/many/7", "there");
    let app = App::new([("web", &server)]);
    for n in 0..40 {
        app.file(&format!("many/{n}"), "x");
    }
    let done = app.upload([app.pc("many")], "/srv", Skip).await;
    assert_eq!((done.job.outcome_count, done.outcomes.len()), (41, 41));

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

    app.transfers.give_up(&plan.id);

    let gone = app.begin(&plan, Overwrite).unwrap_err();
    assert_eq!(gone.code, StaleRequest);
    assert_eq!(app.jobs.list().len(), 0);
    // Also before it is complete.
    server.hang_at("/srv");
    let planning = app.transfers.plan("early".into(), request);
    let (plan, ()) = tokio::join!(planning, async {
        until(|| count(&server, "stat /srv") > 0).await;
        app.transfers.give_up("early");
    });
    assert_eq!(plan.unwrap_err().code, Cancelled);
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

#[tokio::test]
async fn a_server_that_needs_a_login_is_not_asked_for_it() {
    let server = server(Login::Password("right"));
    let app = App::new([("web", &server)]);
    let request = app.up([app.file("a.txt", "x")], "/srv");

    let refused = app.plan(request).await.unwrap_err();

    assert_eq!(refused.code, LoginNeeded);
    assert_eq!(app.hub.prompts().len(), 0);
}

// ----------------------------------------------------------------- helpers

struct App {
    hub: RemoteHub,
    jobs: RemoteJobs,
    transfers: RemoteTransfers,
    plans: AtomicUsize,
    /// A folder on this PC with the files of the test.
    pc: TempDir,
    home: TempDir,
    data: TempDir,
}

struct Done {
    job: Snapshot,
    /// The source, the target, what became of it and why.
    outcomes: Vec<(String, Option<String>, ItemStatus, Option<FaultCode>)>,
}

impl Done {
    /// Where the items with this status are now.
    fn of(&self, status: ItemStatus) -> Vec<&str> {
        let same = self.outcomes.iter().filter(|it| it.2 == status);
        same.map(|it| it.1.as_deref().unwrap()).collect()
    }

    /// The names of all that did not work, in order, and why.
    fn problems(&self) -> Vec<(&str, FaultCode)> {
        let wrong = self
            .outcomes
            .iter()
            .filter(|it| it.2 != ItemStatus::Changed);
        let mut wrong: Vec<_> = wrong
            .map(|(source, _, _, reason)| {
                // On a server a name can have a backslash.
                let is_remote = source.starts_with("sftp://");
                let slash = if is_remote { '/' } else { '\\' };
                let name = source.rsplit(slash).next().unwrap();
                (name, reason.expect("a reason"))
            })
            .collect();
        wrong.sort_by_key(|(name, _)| *name);
        wrong
    }
}

impl App {
    fn new<const N: usize>(servers: [(&str, &TestServer); N]) -> Self {
        let hosts = servers.map(|(name, server)| host(name, server));
        let home = home(&hosts.concat());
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
        let jobs = RemoteJobs::default();
        Self {
            transfers: RemoteTransfers::new(hub.clone(), jobs.clone()),
            jobs,
            hub,
            plans: AtomicUsize::default(),
            pc: tempfile::tempdir().unwrap(),
            home,
            data,
        }
    }

    async fn log_in(&self, password: &str) {
        let hub = self.hub.clone();
        let person = tokio::spawn(async move { hub.connect(&name("web"), ConnectHow::Ask).await });
        until(|| !self.hub.prompts().is_empty()).await;
        let answer = LoginAnswer {
            secret: Secret::new(password),
            save: false,
        };
        let id = self.hub.prompts().remove(0).id;
        self.hub.answer(&id, Some(answer)).unwrap();
        person.await.unwrap().unwrap();
    }

    fn pc(&self, path: &str) -> PathBuf {
        self.pc.path().join(path.replace('/', "\\"))
    }

    /// Writes a file on this PC, with the folders above it.
    fn file(&self, path: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.pc(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    fn read(&self, path: &str) -> Vec<u8> {
        fs::read(self.pc(path)).unwrap()
    }

    fn names(&self, folder: &str) -> Vec<String> {
        names(&self.pc(folder))
    }

    /// All files that belong to this app.
    fn files(&self) -> Vec<PathBuf> {
        let folders = [&self.pc, &self.home, &self.data];
        let mut left: Vec<_> = folders.map(|it| it.path().to_owned()).into();
        let mut files = Vec::new();
        while let Some(path) = left.pop() {
            if path.is_dir() {
                left.extend(names(&path).iter().map(|name| path.join(name)));
            }
            files.push(path);
        }
        files
    }

    fn up<P: AsRef<Path>, const N: usize>(&self, sources: [P; N], target: &str) -> TransferRequest {
        TransferRequest::Upload {
            sources: sources.map(|path| path.as_ref().to_owned()).into(),
            target: on(&format!("web{target}")),
        }
    }

    fn down<const N: usize>(&self, sources: [&str; N], target: &str) -> TransferRequest {
        fs::create_dir_all(self.pc(target)).unwrap();
        TransferRequest::Download {
            sources: sources.map(|path| on(&format!("web{path}"))).into(),
            target: self.pc(target),
        }
    }

    fn over<const N: usize>(&self, sources: [&str; N], target: &str) -> TransferRequest {
        TransferRequest::ServerCopy {
            sources: sources.map(on).into(),
            target: on(target),
        }
    }

    async fn plan(&self, request: TransferRequest) -> Result<TransferPlan, Fault> {
        let id = self.plans.fetch_add(1, Ordering::Relaxed);
        let plan = self.transfers.plan(format!("plan-{id}"), request);
        timeout(SOON, plan).await.expect("a plan soon")
    }

    fn begin(&self, plan: &TransferPlan, choice: Choice) -> Result<(), Fault> {
        self.transfers.start(&plan.id, choice, NameLanguage::Ko)
    }

    fn job(&self, id: &str) -> Snapshot {
        self.jobs.get(id).unwrap().job
    }

    async fn end(&self, id: &str) -> Done {
        until(|| !self.job(id).status.active()).await;
        let mut outcomes = Vec::new();
        loop {
            let offset = outcomes.len() as u64;
            let page = self.jobs.outcomes(id, offset, 128, OutcomeFilter::All);
            let page = page.unwrap();
            for item in page.items {
                outcomes.push((item.source, item.destination, item.status, item.reason));
            }
            if page.done {
                break;
            }
        }
        Done {
            job: self.job(id),
            outcomes,
        }
    }

    async fn start(&self, plan: &TransferPlan, choice: Choice) -> Done {
        self.begin(plan, choice).unwrap();
        self.end(&plan.id).await
    }

    async fn run(&self, request: TransferRequest, choice: Choice) -> Done {
        let plan = self.plan(request).await.unwrap();
        self.start(&plan, choice).await
    }

    async fn upload<P: AsRef<Path>, const N: usize>(
        &self,
        sources: [P; N],
        target: &str,
        choice: Choice,
    ) -> Done {
        self.run(self.up(sources, target), choice).await
    }

    async fn download<const N: usize>(
        &self,
        sources: [&str; N],
        target: &str,
        choice: Choice,
    ) -> Done {
        self.run(self.down(sources, target), choice).await
    }

    async fn copy<const N: usize>(&self, sources: [&str; N], target: &str, choice: Choice) -> Done {
        self.run(self.over(sources, target), choice).await
    }
}

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

fn name(server: &str) -> ServerName {
    ServerName::parse(server).unwrap()
}

/// `web/srv` is `/srv` on the server `web`.
fn on(path: &str) -> RemotePath {
    let path = RemotePath::parse(&format!("sftp://{path}"));
    path.unwrap().unwrap()
}

/// Different in every place, so that no part of it can be somewhere else.
fn large() -> Vec<u8> {
    let numbers = 0..LARGE as u32 / 4;
    numbers.flat_map(u32::to_le_bytes).collect()
}

fn time(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

fn set_time(file: &Path, seconds: u64) {
    let file = fs::File::options().write(true).open(file).unwrap();
    let times = FileTimes::new().set_modified(time(seconds));
    file.set_times(times).unwrap();
}

/// How many requests begin like this.
fn count(server: &TestServer, request: &str) -> usize {
    let requests = server.requests();
    requests.iter().filter(|it| it.starts_with(request)).count()
}
