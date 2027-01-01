#![cfg(windows)]
//! New, renamed, moved and removed files on servers, and their permissions.
//! With the ssh.exe of Windows and test servers, and without anything of the
//! user's own.

#[path = "support/credentials.rs"]
mod credentials;
#[path = "support/remote_app.rs"]
mod remote_app;
#[path = "support/ssh_client.rs"]
mod ssh_client;
#[path = "support/ssh_server.rs"]
mod ssh_server;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use FaultCode::*;
use projectpane_core::{
    domain::{EntryKind, Fault, FaultCode, operations::ItemStatus},
    services::{
        copy_jobs::{CopyStatus, JobKind},
        remote::manage::{ModeChange, NewKind, Selected},
    },
};
use remote_app::{App, Done, code, count, delete, move_into, on, set_mode};
use russh_sftp::protocol::OpenFlags;
use ssh_client::{both_that_rename, server, time_goes_by, until};
use ssh_server::{Changes, Login, Shown, TestServer, TestServerOptions, disk::OTHER};
use tokio::{join, time::timeout};

// --------------------------------------------------------------- new entries

#[tokio::test]
async fn new_files_and_folders_replace_nothing() {
    let server = server(Login::Open);
    server.write("/srv/taken", "keep me");
    server.link("/srv/nowhere", "/srv/hidden");
    let app = App::new([("web", &server)]);
    let create = async |name: &str, kind| app.files.create(&on("web/srv"), name, kind).await;

    let folder = create("새 폴더", NewKind::Folder).await.unwrap();
    let file = create("새 파일.txt", NewKind::File).await.unwrap();

    assert_eq!(folder, on("web/srv/새 폴더"));
    assert_eq!(file, on("web/srv/새 파일.txt"));
    assert!(server.inode("/srv/새 폴더").unwrap().is_folder());
    assert_eq!(server.read("/srv/새 파일.txt"), b"");
    for name in ["taken", "nowhere", "새 폴더"] {
        for kind in [NewKind::File, NewKind::Folder] {
            assert_eq!(code(create(name, kind).await), DestinationExists, "{name}");
        }
    }
    assert_eq!(server.read("/srv/taken"), b"keep me");
    assert!(server.inode("/srv/hidden").is_none());
}

#[tokio::test]
async fn a_new_name_stays_in_its_folder() {
    let server = server(Login::Open);
    server.write("/srv/site/a.txt", "x");
    let app = App::new([("web", &server)]);
    let (folder, file) = (on("web/srv/site"), on("web/srv/site/a.txt"));

    let long = "x".repeat(256);
    let odd = [
        "",
        ".",
        "..",
        "../out",
        "/out",
        "in/side",
        "nul\0",
        "new\nline",
    ];
    for name in odd.into_iter().chain([&*long]) {
        let made = app.files.create(&folder, name, NewKind::File).await;
        assert_eq!(code(made), NameNotAllowed, "{name}");
        let renamed = app.rename(&file, name).await;
        assert_eq!(code(renamed), NameNotAllowed, "{name}");
    }

    assert_eq!(server.names("/srv"), ["site"]);
    assert_eq!(server.names("/srv/site"), ["a.txt"]);
}

#[tokio::test]
async fn a_folder_of_somebody_else_takes_nothing_new() {
    let server = server(Login::Open);
    server.write("/srv/closed/a.txt", "x");
    server.change("/srv/closed", |folder| folder.uid = OTHER);
    let app = App::new([("web", &server)]);

    let folder = on("web/srv/closed");
    for kind in [NewKind::File, NewKind::Folder] {
        let made = app.files.create(&folder, "new", kind).await;
        assert_eq!(code(made), AccessDenied);
    }
    let file = on("web/srv/closed/a.txt");
    assert_eq!(code(app.rename(&file, "b.txt").await), AccessDenied);
}

/// Whatever the first try has done, a second one would say that the name is
/// taken.
#[tokio::test]
async fn a_connection_that_has_ended_is_made_again_first() {
    let server = server(Login::Open);
    server.make_folder("/srv");
    let app = App::new([("web", &server)]);
    let folder = on("web/srv");
    app.files
        .create(&folder, "one", NewKind::Folder)
        .await
        .unwrap();
    server.drop_connections();

    app.files
        .create(&folder, "two", NewKind::Folder)
        .await
        .unwrap();

    assert_eq!(server.names("/srv"), ["one", "two"]);
    assert_eq!(count(&server, "mkdir /srv/two"), 1);
}

#[tokio::test]
async fn nobody_claims_to_know_what_has_become_of_it_without_an_answer() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "x");
    let app = App::new([("web", &server)]);
    let requests = ["mkdir /srv/new", "open /srv/new.txt", "rename /srv/a.txt"];
    for request in requests {
        server.when(request, 1, |server| server.drop_connections());
    }
    let create = async |name: &str, kind| app.files.create(&on("web/srv"), name, kind).await;

    let folder = create("new", NewKind::Folder).await;
    let file = create("new.txt", NewKind::File).await;
    let renamed = app.rename(&on("web/srv/a.txt"), "b.txt").await;

    assert_eq!(code(folder), OutcomeUnknown);
    assert_eq!(code(file), OutcomeUnknown);
    assert_eq!(code(renamed), OutcomeUnknown);
    assert_eq!(server.names("/srv"), ["b.txt", "new", "new.txt"]);
}

/// Some servers only store a file when it is closed.
#[tokio::test]
async fn a_new_file_that_is_not_closed_for_certain_is_not_told_as_made() {
    let server = server(Login::Open);
    server.make_folder("/srv");
    let app = App::new([("web", &server)]);
    server.answer_strangely("close /srv/new.txt");

    let folder = on("web/srv");
    let made = app.files.create(&folder, "new.txt", NewKind::File).await;

    assert_eq!(code(made), OutcomeUnknown);
}

// ------------------------------------------------------------------ renaming

#[tokio::test]
async fn files_folders_and_links_get_other_names() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "file");
    server.write("/srv/site/index.html", "in it");
    server.link("/srv/current", "site");
    let app = App::new([("web", &server)]);
    let rename = async |from: &str, to| app.rename(&on(from), to).await;

    let renamed = rename("web/srv/a.txt", "새 이름.txt").await.unwrap();
    rename("web/srv/site", "old").await.unwrap();
    rename("web/srv/current", "link").await.unwrap();

    assert_eq!(renamed, on("web/srv/새 이름.txt"));
    assert_eq!(server.names("/srv"), ["link", "old", "새 이름.txt"]);
    assert_eq!(server.read("/srv/새 이름.txt"), b"file");
    assert_eq!(server.read("/srv/old/index.html"), b"in it");
    let link = server.inode("/srv/link").unwrap();
    assert_eq!(link.target().unwrap(), b"site");
    // The same name is no new one.
    rename("web/srv/old", "old").await.unwrap();
    assert_eq!(code(rename("web/srv/gone", "new").await), NotFound);
}

#[tokio::test]
async fn rename_onto_an_existing_name_is_refused() {
    for server in both_that_rename() {
        server.write("/srv/a.txt", "a");
        server.write("/srv/b.txt", "b");
        server.make_folder("/srv/one");
        server.make_folder("/srv/two");
        // OpenSSH takes this one for nothing when a folder is renamed.
        server.link("/srv/nowhere", "/gone");
        let app = App::new([("web", &server)]);
        let before = server.names("/srv");

        for (from, to) in [
            ("web/srv/a.txt", "b.txt"),
            ("web/srv/a.txt", "one"),
            ("web/srv/a.txt", "nowhere"),
            ("web/srv/one", "two"),
            ("web/srv/one", "b.txt"),
            ("web/srv/one", "nowhere"),
            ("web/srv/nowhere", "b.txt"),
        ] {
            let renamed = app.rename(&on(from), to).await;
            assert_eq!(code(renamed), DestinationExists, "{from} to {to}");
        }

        assert_eq!(server.names("/srv"), before);
        assert_eq!(server.read("/srv/b.txt"), b"b");
        assert_eq!(count(&server, "posix-rename"), 0);
    }
}

/// Read as a path of Windows this one would lead to the other file.
#[tokio::test]
async fn a_name_that_looks_like_a_path_of_windows_is_only_a_name() {
    let server = server(Login::Open);
    server.write("/report", "the other one");
    server.write(r"/C:\..\report", "this one");
    let app = App::new([("web", &server)]);

    let new = app.files.rename(&on("web/"), r"C:\..\report", "new").await;

    assert_eq!(new.unwrap(), on("web/new"));
    assert_eq!(server.read("/new"), b"this one");
    assert_eq!(server.read("/report"), b"the other one");
}

#[tokio::test]
async fn a_name_changes_in_its_case_also_without_a_way_to_replace_files() {
    let server = TestServer::start(TestServerOptions {
        no_posix_rename: true,
        rename_replaces: true,
        ..Default::default()
    });
    server.disk().ignores_case = true;
    server.write("/srv/readme.md", "text");
    let app = App::new([("web", &server)]);

    let file = on("web/srv/readme.md");
    app.rename(&file, "README.md").await.unwrap();

    assert_eq!(server.names("/srv"), ["README.md"]);
    assert_eq!(server.read("/srv/README.md"), b"text");
}

/// There is nothing in the folder but this one, and its name has only one
/// letter that can be another one.
#[tokio::test]
async fn a_name_of_one_letter_changes_in_its_case_too() {
    for others in [&["b.txt"][..], &["1"], &[]] {
        for hides in [&[][..], &["size", "time"]] {
            let server = TestServer::start(TestServerOptions {
                hides,
                ..Default::default()
            });
            server.disk().ignores_case = true;
            server.write("/srv/a", "text");
            for name in others {
                server.write(&format!("/srv/{name}"), "another");
            }
            let app = App::new([("web", &server)]);

            app.rename(&on("web/srv/a"), "A").await.unwrap();

            assert!(server.names("/srv").contains(&"A".into()));
            assert_eq!(server.names("/srv").len(), 1 + others.len());
            assert_eq!(server.read("/srv/A"), b"text");
        }
    }
}

/// A list can be older than what is there. The other one looks just the same.
#[tokio::test]
async fn a_name_in_other_letters_that_its_folder_did_not_show_is_not_replaced() {
    for hides in [&[][..], &["size", "time"]] {
        let server = TestServer::start(TestServerOptions {
            hides,
            ..Default::default()
        });
        let write = |server: &ssh_server::Shared, name: &str, content: &str| {
            server.write(&format!("/srv/{name}"), content);
            server.change(&format!("/srv/{name}"), |file| file.time = 1_600_000_000);
        };
        write(&server, "readme.md", "one");
        write(&server, "README.md", "two");
        let app = App::new([("web", &server)]);
        server.when("opendir /srv", 1, |server| {
            server.disk().remove(b"/srv/README.md", false).unwrap();
        });
        server.when("readdir /srv", 1, move |server| {
            write(server, "README.md", "two");
        });

        let refused = app.rename(&on("web/srv/readme.md"), "README.md").await;

        assert_eq!(code(refused), DestinationExists);
        assert_eq!(server.read("/srv/readme.md"), b"one");
        assert_eq!(server.read("/srv/README.md"), b"two");
    }
}

// -------------------------------------------------------------------- moving

#[tokio::test]
async fn what_is_moved_stays_as_it_is() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "file");
    server.change("/srv/a.txt", |file| {
        (file.mode, file.time) = (0o100_600, 1_600_000_000);
    });
    server.write("/srv/site/index.html", "in it");
    server.link("/srv/current", "site");
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);

    let sources = ["web/srv/a.txt", "web/srv/site", "web/srv/current"];
    let done = move_into(&app, sources, "web/backup").await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.job.kind, JobKind::ServerMove);
    assert_eq!((done.job.roots_total, done.job.roots_completed), (3, 3));
    let moved = [
        "sftp://web/backup/a.txt",
        "sftp://web/backup/current",
        "sftp://web/backup/site",
    ];
    let mut told = done.of(ItemStatus::Changed);
    told.sort();
    assert_eq!(told, moved);
    assert_eq!(server.names("/srv"), [""; 0]);
    let file = server.inode("/backup/a.txt").unwrap();
    assert_eq!((file.mode, file.time), (0o100_600, 1_600_000_000));
    assert_eq!(server.read("/backup/site/index.html"), b"in it");
    let link = server.inode("/backup/current").unwrap();
    assert_eq!(link.target().unwrap(), b"site");
}

#[tokio::test]
async fn a_name_that_is_taken_is_not_moved_over() {
    for server in both_that_rename() {
        for path in ["/srv/a.txt", "/srv/b.txt", "/srv/site/new", "/backup/b.txt"] {
            server.write(path, path);
        }
        server.make_folder("/backup/site");
        let app = App::new([("web", &server)]);

        let sources = ["web/srv/a.txt", "web/srv/b.txt", "web/srv/site"];
        let done = move_into(&app, sources, "web/backup").await.unwrap();

        let taken = [("b.txt", DestinationExists), ("site", DestinationExists)];
        assert_eq!(done.problems(), taken);
        assert_eq!(done.job.status, CopyStatus::Failed);
        assert_eq!(server.names("/srv"), ["b.txt", "site"]);
        assert_eq!(server.read("/backup/a.txt"), b"/srv/a.txt");
        assert_eq!(server.read("/backup/b.txt"), b"/backup/b.txt");
        assert_eq!(server.names("/backup/site"), [""; 0]);
    }
}

#[tokio::test]
async fn a_folder_cannot_move_into_itself() {
    let server = server(Login::Open);
    server.make_folder("/srv/site/deep");
    server.write("/srv/a.txt", "x");
    server.link("/link", "/srv/site/deep");
    let app = App::new([("web", &server)]);

    for target in ["web/srv/site", "web/srv/site/deep", "web/link"] {
        let done = move_into(&app, ["web/srv/site"], target).await.unwrap();
        assert_eq!(done.problems(), [("site", IntoItself)], "{target}");
    }
    // Where it is already there is nothing to do.
    let done = move_into(&app, ["web/srv/a.txt", "web/srv/site"], "web/srv").await;
    let done = done.unwrap();
    assert_eq!(done.problems(), [("a.txt", SameFile), ("site", SameFile)]);
    assert_eq!(done.job.counts.skipped, 2);

    assert_eq!(server.names("/srv"), ["a.txt", "site"]);
    assert_eq!(server.names("/srv/site"), ["deep"]);
    let sources = ["web/srv/a.txt", "web/srv/site"];
    let done = move_into(&app, sources, "web/link").await.unwrap();
    assert_eq!(done.problems(), [("site", IntoItself)]);
    assert_eq!(server.names("/srv/site/deep"), ["a.txt"]);
}

/// A server only says that it has not worked.
#[tokio::test]
async fn what_cannot_go_to_another_disk_of_the_server_is_told_so() {
    for (no_openssh, reason) in [(false, OtherDisk), (true, IoError)] {
        let server = TestServer::start(TestServerOptions {
            disks: &["/data"],
            no_openssh,
            ..Default::default()
        });
        for path in ["/srv/a.txt", "/srv/site/b.txt", "/data/c.txt"] {
            server.write(path, path);
        }
        server.make_folder("/data/backup");
        let app = App::new([("web", &server)]);

        let sources = ["web/srv/a.txt", "web/srv/site"];
        let done = move_into(&app, sources, "web/data/backup").await.unwrap();
        assert_eq!(done.problems(), [("a.txt", reason), ("site", reason)]);
        // Only the server knows what it can move, so it is asked for that first.
        let requests = server.requests();
        let first = requests.iter().find(|request| {
            let kinds = ["rename ", "hardlink ", "statvfs "];
            kinds.iter().any(|kind| request.starts_with(kind))
        });
        assert!(!first.unwrap().starts_with("statvfs "));
        assert_eq!(server.names("/srv"), ["a.txt", "site"]);
        assert_eq!(server.names("/data/backup"), [""; 0]);

        // That one begins a disk, and the folder that it is in is on this one.
        let done = move_into(&app, ["web/data"], "web/srv").await.unwrap();
        assert_eq!(done.problems(), [("data", IoError)]);
        let done = move_into(&app, ["web/data/c.txt"], "web/data/backup").await;
        assert_eq!(done.unwrap().job.status, CopyStatus::Succeeded);
    }
}

/// To copy it would not work either.
#[tokio::test]
async fn what_is_gone_is_not_said_to_be_for_another_disk() {
    let server = TestServer::start(TestServerOptions {
        disks: &["/data"],
        ..Default::default()
    });
    server.write("/srv/a.txt", "x");
    server.make_folder("/data");
    let app = App::new([("web", &server)]);
    server.when("rename /srv/a.txt", 1, |server| {
        server.disk().remove(b"/srv/a.txt", false).unwrap();
    });

    let done = move_into(&app, ["web/srv/a.txt"], "web/data").await;

    assert_eq!(done.unwrap().problems(), [("a.txt", NotFound)]);
}

/// Then nobody has asked for the move yet.
#[tokio::test]
async fn a_look_that_fails_before_a_move_is_not_said_to_be_about_another_disk() {
    let server = TestServer::start(TestServerOptions {
        disks: &["/data"],
        ..Default::default()
    });
    server.write("/srv/a.txt", "x");
    server.make_folder("/data");
    server.fail_to_tell("/data/a.txt");
    let app = App::new([("web", &server)]);

    let done = move_into(&app, ["web/srv/a.txt"], "web/data").await;

    assert_eq!(done.unwrap().problems(), [("a.txt", IoError)]);
    for request in ["rename ", "hardlink "] {
        assert_eq!(count(&server, request), 0, "{request}");
    }
}

#[tokio::test]
async fn a_move_stays_on_its_server() {
    let (web, db) = (server(Login::Open), server(Login::Open));
    web.write("/srv/a.txt", "x");
    db.make_folder("/srv");
    let app = App::new([("web", &web), ("db", &db)]);

    let other = move_into(&app, ["web/srv/a.txt"], "db/srv").await;
    assert_eq!(code(other), InvalidRequest);
    let nothing = move_into(&app, [], "web/srv").await;
    assert_eq!(code(nothing), InvalidRequest);
    let top = move_into(&app, ["web/"], "web/srv").await;
    assert_eq!(code(top), InvalidRequest);
    let gone = move_into(&app, ["web/srv/a.txt"], "web/gone").await;
    assert_eq!(code(gone), NotFound);
    let no_folder = move_into(&app, ["web/srv/a.txt"], "web/srv/a.txt").await;
    assert_eq!(code(no_folder), NotFound);

    assert_eq!(app.jobs.list().len(), 0);
    assert_eq!(web.names("/srv"), ["a.txt"]);
}

// ------------------------------------------------------------------ deleting

#[tokio::test]
async fn a_folder_is_removed_with_everything_in_it() {
    let server = server(Login::Open);
    for path in [
        "/srv/site/a/b/c/deep.txt",
        "/srv/site/한글.txt",
        "/srv/a.txt",
    ] {
        server.write(path, "x");
    }
    for n in 0..250 {
        server.write(&format!("/srv/site/many/{n}"), "");
    }
    server.disk().put("/srv/site/pipe", 0o010_644, b"");
    server.make_folder("/srv/site/empty");
    server.write("/srv/keep", "x");
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/srv/site", "web/srv/a.txt"])
        .await
        .unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.job.kind, JobKind::ServerDelete);
    assert_eq!(server.names("/srv"), ["keep"]);
    // Two that were chosen: the files, the pipe and the folders.
    assert_eq!(done.job.counts.changed, 2);
    assert_eq!(done.job.entries_removed, 3 + 250 + 1 + 6);
    assert!(done.outcomes.iter().all(|it| it.1.is_none()));
}

/// A server can have names that nobody can type.
#[tokio::test]
async fn names_that_are_no_text_are_removed_with_their_folder() {
    let server = server(Login::Open);
    server.write("/srv/site/a.txt", "x");
    {
        let mut disk = server.disk();
        disk.make_folder(b"/srv/site/\xff\n", 0o755).unwrap();
        let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE;
        disk.open(b"/srv/site/\xff\n/\xfe", flags, 0o644).unwrap();
    }
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/srv/site"]).await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(server.names("/srv"), [""; 0]);
}

/// Lets the server tell names in `/srv/site` that lead somewhere else. These
/// files are there.
fn show_names_that_lead_out(server: &TestServer) -> [&'static str; 2] {
    let others = ["/srv/keep.txt", "/data/keep.txt"];
    for path in others {
        server.write(path, "keep");
    }
    server.link("/srv/site/data", "/data");
    let odd = ["../keep.txt", "data/keep.txt", "a\0b"];
    let odd = odd.map(|name| Shown::new(name, 0o100_644));
    server.show("/srv/site", odd.into());
    others
}

/// The names that are told as those which nobody can reach.
fn odd_names(done: &Done) -> Vec<&str> {
    let odd = done.outcomes.iter();
    let odd = odd.filter(|it| (it.2, it.3) == (ItemStatus::Failed, Some(NameNotAllowed)));
    let mut names: Vec<_> = odd
        .map(|it| it.0.strip_prefix("sftp://web/srv/site/").unwrap())
        .collect();
    names.sort_unstable();
    names
}

#[tokio::test]
async fn a_delete_leaves_alone_what_the_names_in_a_folder_lead_to() {
    let server = server(Login::Open);
    server.write("/srv/site/a.txt", "x");
    let others = show_names_that_lead_out(&server);
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/srv/site"]).await.unwrap();

    for path in others {
        let about: Vec<_> = server.requests();
        let about: Vec<_> = about.iter().filter(|it| it.ends_with(path)).collect();
        assert_eq!(about, [""; 0]);
        assert_eq!(server.read(path), b"keep");
    }
    let odd = ["../keep.txt", r"a\x00b", "data/keep.txt"];
    assert_eq!(odd_names(&done), odd);
    assert_eq!(done.problems().last(), Some(&("site", FolderKept)));
    assert_eq!(server.names("/srv/site"), [""; 0]);
}

#[tokio::test]
async fn a_recursive_change_leaves_alone_what_the_names_in_a_folder_lead_to() {
    let server = server(Login::Open);
    server.write("/srv/site/a.txt", "x");
    let others = show_names_that_lead_out(&server);
    let app = App::new([("web", &server)]);

    let done = set_mode(&app, ["web/srv/site"], 0o022, 0, true)
        .await
        .unwrap();

    for path in others {
        assert_eq!(server.inode(path).unwrap().mode, 0o100_644, "{path}");
    }
    assert_eq!(odd_names(&done).len(), 3);
    assert_eq!(server.inode("/srv/site/a.txt").unwrap().mode, 0o100_666);
}

#[tokio::test]
async fn a_folder_with_nothing_but_such_names_is_told_and_changed_once() {
    let server = server(Login::Open);
    server.make_folder("/srv/site");
    let odd = Shown::new("../keep.txt", 0o100_644);
    server.show("/srv/site", vec![odd]);
    let app = App::new([("web", &server)]);

    let done = set_mode(&app, ["web/srv/site"], 0o022, 0, true)
        .await
        .unwrap();
    assert_eq!(odd_names(&done), ["../keep.txt"]);
    assert_eq!(count(&server, "lsetstat /srv/site"), 1);

    let done = delete(&app, ["web/srv/site"]).await.unwrap();
    assert_eq!(odd_names(&done), ["../keep.txt"]);
    assert_eq!(done.outcomes.len(), 2);
    assert_eq!(done.problems().last(), Some(&("site", FolderKept)));
}

/// Some disks take more than 255 bytes for a name.
#[tokio::test]
async fn very_long_names_are_changed_and_removed_like_others() {
    let server = server(Login::Open);
    let long = "긴".repeat(100);
    let (chosen, inside) = (format!("/srv/{long}"), format!("/srv/site/{long}"));
    server.write(&chosen, "x");
    server.write(&inside, "x");
    let app = App::new([("web", &server)]);

    let both = [&*format!("web{chosen}"), "web/srv/site"];
    let changed = set_mode(&app, both, 0o020, 0, true).await.unwrap();
    assert_eq!(changed.problems(), []);
    for path in [&chosen, &inside] {
        assert_eq!(server.inode(path).unwrap().mode, 0o100_664);
    }

    let removed = delete(&app, both).await.unwrap();
    assert_eq!(removed.problems(), []);
    assert_eq!(server.names("/srv"), [""; 0]);
}

#[tokio::test]
async fn deleting_a_link_keeps_its_target() {
    let server = server(Login::Open);
    server.write("/data/a.txt", "keep");
    server.link("/srv/folder", "/data");
    server.link("/srv/file", "/data/a.txt");
    server.link("/srv/nowhere", "/gone");
    let app = App::new([("web", &server)]);

    let links = ["web/srv/folder", "web/srv/file", "web/srv/nowhere"];
    let done = delete(&app, links).await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(server.names("/srv"), [""; 0]);
    assert_eq!(server.read("/data/a.txt"), b"keep");
}

#[tokio::test]
async fn deleting_a_folder_with_a_link_inside_keeps_the_target() {
    let server = server(Login::Open);
    server.write("/data/a.txt", "keep");
    server.link("/srv/site/data", "/data");
    server.link("/srv/site/deep/up", "..");
    server.link("/srv/site/deep/file", "/data/a.txt");
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/srv/site"]).await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(server.names("/srv"), [""; 0]);
    assert_eq!(server.read("/data/a.txt"), b"keep");
}

/// Something else on the server puts a link in the place of a folder that was
/// in the list.
#[tokio::test]
async fn a_link_that_was_a_folder_a_moment_ago_is_not_followed() {
    let server = server(Login::Open);
    server.write("/data/a.txt", "keep");
    server.write("/srv/site/data/b.txt", "x");
    let app = App::new([("web", &server)]);
    server.when("opendir /srv/site/data", 1, |server| {
        let mut disk = server.disk();
        disk.remove(b"/srv/site/data/b.txt", false).unwrap();
        disk.remove(b"/srv/site/data", true).unwrap();
        disk.make_link(b"/srv/site/data", b"/data").unwrap();
    });

    let done = delete(&app, ["web/srv/site"]).await.unwrap();

    let why = [("data", RemoteChanged), ("site", FolderKept)];
    assert_eq!(done.problems(), why);
    assert_eq!(server.read("/data/a.txt"), b"keep");
}

/// Somebody puts a link in the place of `folder`, and what was there elsewhere.
/// The folder itself still looks like one then.
#[tokio::test]
async fn a_link_that_comes_up_above_a_folder_is_not_followed() {
    let server = server(Login::Open);
    for path in ["/data/logs/a.txt", "/srv/site/app/logs/a.txt"] {
        server.write(path, "keep");
    }
    server.make_folder("/data/empty");
    server.make_folder("/srv/site/app/empty");
    let app = App::new([("web", &server)]);
    server.when("opendir /srv/site/app/logs", 1, |server| {
        server.put_a_link("/srv/site/app", "/data");
    });

    let done = delete(&app, ["web/srv/site"]).await.unwrap();

    let why = done.problems();
    assert!(why.contains(&("logs", RemoteChanged)), "{why:?}");
    assert!(why.contains(&("site", FolderKept)), "{why:?}");
    assert_eq!(server.names("/data"), ["empty", "logs"]);
    assert_eq!(server.names("/data/logs"), ["a.txt"]);

    server.when("opendir /srv/site/app.old/logs", 1, |server| {
        server.put_a_link("/srv/site/app.old", "/data");
    });
    let done = set_mode(&app, ["web/srv/site"], 0, 0o044, true).await;
    let done = done.unwrap();
    let why = done.problems();
    assert!(why.contains(&("logs", RemoteChanged)), "{why:?}");
    assert_eq!(server.inode("/data/logs").unwrap().mode, 0o040_755);
    assert_eq!(server.inode("/data/logs/a.txt").unwrap().mode, 0o100_644);
}

/// So a new version often comes into the place of the old one.
#[tokio::test]
async fn a_link_that_comes_up_while_a_small_folder_is_read_is_not_followed() {
    let server = server(Login::Open);
    for path in ["/srv/current/index.html", "/data/index.html"] {
        server.write(path, "keep");
    }
    let app = App::new([("web", &server)]);
    server.when("readdir /srv/current", 1, |server| {
        server.put_a_link("/srv/current", "/data");
    });

    let done = delete(&app, ["web/srv/current"]).await.unwrap();

    assert_eq!(done.problems(), [("current", RemoteChanged)]);
    assert_eq!(server.names("/data"), ["index.html"]);
}

/// Most servers take upper and lower case for two names.
#[tokio::test]
async fn a_link_to_a_folder_whose_name_differs_only_in_case_is_not_followed() {
    let server = server(Login::Open);
    for path in ["/srv/Site/logs/a.txt", "/srv/site/logs/a.txt"] {
        server.write(path, "keep");
    }
    let app = App::new([("web", &server)]);
    server.when("readdir /srv/Site/logs", 1, |server| {
        server.put_a_link("/srv/Site", "/srv/site");
    });

    let done = delete(&app, ["web/srv/Site"]).await.unwrap();

    let why = done.problems();
    assert!(why.contains(&("logs", RemoteChanged)), "{why:?}");
    assert_eq!(server.names("/srv/site/logs"), ["a.txt"]);
}

/// They are removed one after another, and the folder that they are in can go
/// another way at any time.
#[tokio::test]
async fn a_link_that_comes_up_above_the_chosen_ones_is_noticed_soon() {
    let server = server(Login::Open);
    let names: Vec<_> = (0..2_000).map(|n| format!("{n:04}")).collect();
    for name in &names {
        server.write(&format!("/srv/current/{name}"), "old");
        server.write(&format!("/data/{name}"), "new");
    }
    let app = App::new([("web", &server)]);
    server.when("remove /srv/current/", 1, |server| {
        server.put_a_link("/srv/current", "/data");
    });

    let chosen: Vec<_> = names
        .iter()
        .map(|it| format!("web/srv/current/{it}"))
        .collect();
    let done = delete(&app, chosen.iter().map(String::as_str))
        .await
        .unwrap();

    // Those that were under way then are gone.
    let left = server.names("/data").len();
    assert!(left > 1_000, "{left}");
    let why = done.problems();
    assert_eq!(why.len(), left);
    assert!(why.iter().all(|(_, code)| *code == RemoteChanged));
}

/// So a new version often comes into the place of the old one. Not every server
/// tells where a path really leads, but then what it is.
#[tokio::test]
async fn a_link_that_comes_up_while_a_folder_is_emptied_is_noticed() {
    for (real_is_text, request) in [(false, "realpath"), (true, "lstat")] {
        let server = TestServer::start(TestServerOptions {
            latency: Duration::from_millis(50),
            ..Default::default()
        });
        server.disk().real_is_text = real_is_text;
        let files = 0..3_000;
        for n in files.clone() {
            server.write(&format!("/srv/current/{n}"), "old");
            server.write(&format!("/data/{n}"), "new");
        }
        let app = App::new([("web", &server)]);
        server.when("remove /srv/current/", 1, move |server| {
            server.when(&format!("{request} /srv/current"), 1, |server| {
                server.put_a_link("/srv/current", "/data");
            });
        });

        let done = delete(&app, ["web/srv/current"]).await.unwrap();

        assert_eq!(done.problems(), [("current", RemoteChanged)]);
        assert_eq!(server.names("/data").len(), files.len());
    }
}

/// The path that was chosen is the one that people know.
#[tokio::test]
async fn a_folder_behind_a_link_is_emptied_and_told_by_its_known_path() {
    let server = server(Login::Open);
    for path in ["/data/www/site/a.txt", "/data/www/site/closed/b.txt"] {
        server.write(path, "x");
    }
    server.change("/data/www/site/closed", |folder| folder.mode = 0o040_555);
    server.link("/srv", "/data/www");
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/srv/site"]).await.unwrap();

    let mut failed = done.sources(ItemStatus::Failed);
    failed.sort();
    let known = ["sftp://web/srv/site", "sftp://web/srv/site/closed/b.txt"];
    assert_eq!(failed, known);
    assert_eq!(server.names("/data/www/site"), ["closed"]);
}

#[tokio::test]
async fn deleting_the_root_or_home_is_refused() {
    let server = TestServer::start(TestServerOptions {
        home: b"/home/deploy",
        ..Default::default()
    });
    server.write("/home/deploy/a.txt", "x");
    server.write("/home/other/b.txt", "x");
    server.link("/srv/homes", "/home");
    server.link("/srv/mine", "/home/deploy");
    let app = App::new([("web", &server)]);

    for path in [
        "web/",
        "web/home",
        "web/home/deploy",
        "web/srv/homes/deploy",
    ] {
        let refused = delete(&app, ["web/home/other/b.txt", path]).await;
        assert_eq!(code(refused), ProtectedFolder, "{path}");
    }

    assert_eq!(app.jobs.list().len(), 0);
    assert_eq!(count(&server, "remove") + count(&server, "rmdir"), 0);
    // The links to them can go, and whatever is in them.
    let paths = ["web/srv/homes", "web/srv/mine", "web/home/deploy/a.txt"];
    let done = delete(&app, paths).await.unwrap();
    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(server.names("/home/deploy"), [""; 0]);
    assert_eq!(server.names("/srv"), [""; 0]);
}

#[tokio::test]
async fn a_failed_item_does_not_stop_the_rest() {
    let server = server(Login::Open);
    for path in ["/srv/site/a.txt", "/srv/site/closed/b.txt", "/srv/z.txt"] {
        server.write(path, "x");
    }
    server.write("/srv/site/hidden/c.txt", "x");
    // Nothing in the first can be removed, and the second cannot be read.
    server.change("/srv/site/closed", |folder| folder.mode = 0o040_555);
    server.change("/srv/site/hidden", |folder| {
        (folder.uid, folder.mode) = (OTHER, 0o040_700);
    });
    let app = App::new([("web", &server)]);

    let paths = ["web/srv/gone", "web/srv/site", "web/srv/z.txt"];
    let done = delete(&app, paths).await.unwrap();

    let why = [
        ("b.txt", AccessDenied),
        ("gone", NotFound),
        ("hidden", AccessDenied),
        ("site", FolderKept),
    ];
    assert_eq!(done.problems(), why);
    assert_eq!(done.job.status, CopyStatus::Failed);
    assert_eq!(done.job.failure, None);
    assert_eq!(done.job.roots_completed, 3);
    assert_eq!(done.sources(ItemStatus::Changed), ["sftp://web/srv/z.txt"]);
    assert_eq!(server.names("/srv"), ["site"]);
    assert_eq!(server.names("/srv/site"), ["closed", "hidden"]);
}

/// `rm` removes it as well.
#[tokio::test]
async fn an_empty_folder_that_cannot_be_read_is_removed() {
    let server = server(Login::Open);
    server.make_folder("/srv/site/hidden");
    server.change("/srv/site/hidden", |folder| folder.uid = OTHER);
    server.change("/srv/site/hidden", |folder| folder.mode = 0o040_700);
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/srv/site"]).await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(server.names("/srv"), [""; 0]);
}

#[tokio::test]
async fn a_delete_can_be_stopped() {
    let server = TestServer::start(TestServerOptions {
        latency: Duration::from_millis(20),
        ..Default::default()
    });
    for n in 0..2_000 {
        server.write(&format!("/srv/site/{n}"), "");
    }
    let app = App::new([("web", &server)]);
    let id = app.new_id();

    let site = vec![on("web/srv/site")];
    app.files.delete(id.clone(), site).await.unwrap();
    until(|| app.job(&id).entries_removed > 0).await;
    app.jobs.cancel(&id);
    let done = app.end(&id).await;

    assert_eq!(done.job.status, CopyStatus::Cancelled);
    assert_eq!(done.outcomes.len(), 0);
    let left = server.names("/srv/site").len();
    assert_eq!(left as u64, 2_000 - done.job.entries_removed);
}

/// What is asked for with an id.
#[derive(Clone, Copy, Debug)]
enum Change {
    Move,
    Delete,
    Mode,
}

const CHANGES: [Change; 3] = [Change::Move, Change::Delete, Change::Mode];

async fn ask_for(app: &App, change: Change, id: &str) -> Result<(), Fault> {
    let (id, chosen) = (id.to_owned(), vec![on("web/srv/a.txt")]);
    let files = &app.files;
    match change {
        Change::Move => files.move_into(id, chosen, on("web/backup")).await,
        Change::Delete => files.delete(id, chosen).await,
        Change::Mode => {
            let (set, clear) = (0o222, 0);
            let change = ModeChange { set, clear };
            files.set_mode(id, chosen, change, false).await
        }
    }
}

/// Removes something in `/srv`, or lets everybody write into it and all that is
/// in it. It was shown as `kind`.
async fn change_what_was(app: &App, kind: EntryKind, name: &str, change: Change) -> Done {
    let id = app.new_id();
    let items = Selected {
        paths: vec![on(&format!("web/srv/{name}"))],
        kinds: Some(vec![kind]),
    };
    let asked = match change {
        Change::Mode => {
            let mode = ModeChange {
                set: 0o022,
                clear: 0,
            };
            app.files.set_mode(id.clone(), items, mode, true).await
        }
        _ => app.files.delete(id.clone(), items).await,
    };
    asked.unwrap();
    app.end(&id).await
}

/// Everything in a folder, and the folder itself.
fn all_in(server: &TestServer, folder: &str) -> Vec<(String, u32, Vec<u8>)> {
    let all = server.disk().all().into_iter();
    let all = all.filter(|(path, ..)| path.starts_with(folder));
    all.map(|(path, _, it)| (path, it.mode, it.data)).collect()
}

/// The list on the screen can be old.
#[tokio::test]
async fn what_is_something_else_than_it_was_shown_as_stays_as_it_is() {
    use EntryKind::{File, Folder, Link, Unknown};
    for change in [Change::Delete, Change::Mode] {
        let server = server(Login::Open);
        for path in ["/data/keep.txt", "/srv/file", "/srv/folder/keep.txt"] {
            server.write(path, "keep");
        }
        server.write("/srv/odd", "x");
        server.link("/srv/link", "/data");
        server.link("/srv/link to a file", "/data/keep.txt");
        let app = App::new([("web", &server)]);
        let before = all_in(&server, "/");

        for (name, kind) in [
            ("file", Folder),
            ("file", Link),
            ("folder", File),
            ("folder", Link),
            ("link", Folder),
            ("link to a file", File),
        ] {
            let done = change_what_was(&app, kind, name, change).await;
            let what = format!("{change:?} {name} {kind:?}");
            assert_eq!(done.problems(), [(name, RemoteChanged)], "{what}");
            assert_eq!(all_in(&server, "/"), before, "{what}");
        }

        for (name, kind) in [
            ("file", File),
            ("folder", Folder),
            ("link", Link),
            ("odd", Unknown),
        ] {
            let done = change_what_was(&app, kind, name, change).await;
            assert_eq!(done.problems(), [], "{change:?} {name}");
            assert_eq!(done.job.counts.changed, 1, "{change:?} {name}");
        }
        assert_eq!(server.read("/data/keep.txt"), b"keep");
    }
}

/// The folder that it is in is looked at after it, and that can take long.
#[tokio::test]
async fn what_has_become_something_else_before_it_is_removed_stays() {
    for kind in [EntryKind::File, EntryKind::Link] {
        let server = server(Login::Open);
        server.write("/data/keep.txt", "keep");
        match kind {
            EntryKind::File => server.write("/srv/it", "mine"),
            _ => server.link("/srv/it", "/data/keep.txt"),
        }
        let app = App::new([("web", &server)]);
        server.when("lstat /srv", 2, move |server| {
            match kind {
                EntryKind::File => server.link("/srv/it", "/data/keep.txt"),
                _ => server.write("/srv/it", "theirs"),
            }
            thread::sleep(Duration::from_millis(600));
        });

        let done = change_what_was(&app, kind, "it", Change::Delete).await;

        assert_eq!(done.problems(), [("it", RemoteChanged)], "{kind:?}");
        assert_eq!(server.names("/srv"), ["it"], "{kind:?}");
        let has_come = server.inode("/srv/it").unwrap().target().is_some();
        assert_eq!(has_come, kind == EntryKind::File);
    }
}

/// Somebody puts a link in the place of a folder that was chosen. What it leads
/// to looks the same. Tells whether there was this moment at all.
async fn what_was_chosen_becomes_a_link_at(number: usize, change: Change) -> bool {
    let server = server(Login::Open);
    for folder in ["/srv/site", "/data"] {
        server.write(&format!("{folder}/deep/a.txt"), "x");
    }
    let app = App::new([("web", &server)]);
    let theirs = all_in(&server, "/data");
    let has_come = Arc::new(AtomicBool::new(false));
    let comes = has_come.clone();
    server.when("", number, move |server| {
        comes.store(true, SeqCst);
        // This one would be about the other folder by itself. Nobody can notice
        // what comes between a look and the next request.
        let request = server.requests().pop().unwrap();
        let changes = ["lsetstat ", "setstat ", "remove ", "rmdir ", "close "];
        if !changes.iter().any(|it| request.starts_with(it)) {
            server.put_a_link("/srv/site", "/data");
            // Longer than anybody goes by what was there before.
            thread::sleep(Duration::from_millis(600));
        }
    });

    let done = change_what_was(&app, EntryKind::Folder, "site", change).await;

    let what = format!("{change:?} {number}: {:?}", done.outcomes);
    assert_eq!(all_in(&server, "/data"), theirs, "{what}");
    has_come.load(SeqCst)
}

#[tokio::test]
async fn nothing_changes_behind_a_link_that_takes_the_place_of_what_was_chosen() {
    for change in [Change::Delete, Change::Mode] {
        for number in (1..).step_by(4) {
            let at = |number| what_was_chosen_becomes_a_link_at(number, change);
            let (one, two, three, four) =
                join!(at(number), at(number + 1), at(number + 2), at(number + 3));
            if !(one && two && three && four) {
                assert!(number > 8, "{change:?}");
                break;
            }
        }
    }
}

/// Before it begins the app asks the server something. That can take long, and
/// there is no job yet.
#[tokio::test]
async fn nothing_begins_that_is_cancelled_while_the_server_is_silent() {
    for change in CHANGES {
        let server = server(Login::Open);
        server.write("/srv/a.txt", "x");
        server.make_folder("/backup");
        // A folder has another time when something was in it.
        let files = || {
            let mut all = server.disk().all();
            all.retain(|(_, _, inode)| !inode.is_folder());
            all
        };
        let before = files();
        let app = App::new([("web", &server)]);
        let first = match change {
            Change::Move => "realpath /backup",
            Change::Delete => "realpath /srv",
            Change::Mode => "realpath",
        };
        server.stall_at(first, 1);

        let asked = timeout(Duration::from_secs(10), ask_for(&app, change, "job"));
        let (asked, ()) = join!(asked, async {
            until(|| count(&server, first) > 0).await;
            app.transfers.cancel("job");
        });

        let asked = asked.expect("an answer, although the server is silent");
        assert_eq!(code(asked), Cancelled, "{change:?}");
        server.go_on();
        app.files
            .create(&on("web/backup"), "later", NewKind::File)
            .await
            .unwrap();
        assert!(app.jobs.list().is_empty(), "{change:?}");
        let mut after = files();
        after.retain(|(path, ..)| path != "/backup/later");
        assert_eq!(after, before, "{change:?}");
    }
}

/// The window asks for both one right after the other.
#[tokio::test]
async fn nothing_begins_whose_cancel_arrives_first() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "x");
    server.make_folder("/backup");
    let app = App::new([("web", &server)]);

    for change in CHANGES {
        let id = app.new_id();
        app.transfers.cancel(&id);
        let asked = ask_for(&app, change, &id).await;
        assert_eq!(code(asked), Cancelled, "{change:?}");
    }
    let id = app.new_id();
    app.transfers.cancel(&id);
    let plan = app.up([app.file("b.txt", "x")], "/srv");
    assert_eq!(code(app.plan_as(id, plan).await), Cancelled);

    assert_eq!(server.connections(), 0);
    assert!(app.jobs.list().is_empty());
}

#[tokio::test]
async fn a_cut_connection_ends_a_delete() {
    let server = server(Login::Open);
    for n in 0..500 {
        server.write(&format!("/srv/site/{n}"), "");
    }
    let app = App::new([("web", &server)]);
    server.when("remove", 100, |server| server.drop_connections());

    let done = delete(&app, ["web/srv/site"]).await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Failed);
    let why = done.job.failure.as_ref().map(|fault| fault.code);
    assert_eq!(why, Some(RemoteDisconnected));
    assert_eq!(done.job.roots_completed, 0);
    // Nobody knows whether these are gone.
    let unknown = done.sources(ItemStatus::Unknown);
    assert_eq!(done.outcomes.len(), unknown.len());
    assert!(
        done.outcomes
            .iter()
            .all(|it| it.3 == Some(RemoteDisconnected))
    );
    let left = server.names("/srv/site");
    let gone = |path: &&&str| !left.iter().any(|name| path.ends_with(&format!("/{name}")));
    let gone = unknown.iter().filter(gone).count() as u64;
    assert_eq!(500 - left.len() as u64, done.job.entries_removed + gone);
}

/// The server still does what it was asked last, but nobody hears of it.
#[tokio::test]
async fn a_cut_connection_ends_a_move_and_loses_nothing() {
    use ItemStatus::{Failed, Unknown};
    let (here, there) = ("/srv/a.txt", "/backup/a.txt");
    for (rename_replaces, request, status, places) in [
        (false, "lstat /backup/a.txt", Failed, &[here][..]),
        (false, "rename", Unknown, &[there]),
        (true, "lstat /backup/a.txt", Failed, &[here]),
        (true, "hardlink", Unknown, &[there, here]),
        (true, "remove", Unknown, &[there]),
    ] {
        let server = TestServer::start(TestServerOptions {
            rename_replaces,
            ..Default::default()
        });
        server.write(here, "content");
        server.write("/backup/b.txt", "other");
        let app = App::new([("web", &server)]);
        server.when(request, 1, |server| server.drop_connections());

        let done = move_into(&app, ["web/srv/a.txt"], "web/backup").await;

        let done = done.unwrap();
        assert_eq!(done.sources(status), ["sftp://web/srv/a.txt"], "{request}");
        assert_eq!(done.problems(), [("a.txt", RemoteDisconnected)]);
        assert_eq!(done.job.status, CopyStatus::Failed);
        let with = |content: &[u8]| -> Vec<_> {
            let files = server.disk().all().into_iter();
            let files = files.filter(|(_, _, file)| !file.is_folder() && file.data == content);
            files.map(|(path, ..)| path).collect()
        };
        assert_eq!(with(b"content"), places, "{request}");
        assert_eq!(with(b"other"), ["/backup/b.txt"]);
    }
}

#[tokio::test]
async fn many_small_folders_are_removed_in_two_seconds_at_30ms() {
    let most = Duration::from_secs(if std::env::var_os("CI").is_some() {
        5
    } else {
        2
    });
    let mut times: Vec<Duration> = Vec::new();
    // The PC can be busy with other tests, but not each time.
    while times.len() < 3 && times.last().is_none_or(|took| *took >= most) {
        let server = TestServer::start(TestServerOptions {
            latency: Duration::from_millis(30),
            ..Default::default()
        });
        for folder in 0..200 {
            for file in 0..3 {
                server.write(&format!("/srv/site/{folder}/lib/{file}"), "");
            }
        }
        let app = App::new([("web", &server)]);
        drop(app.hub.transfer(on("web/").server()).await.unwrap());
        let start = Instant::now();

        let done = delete(&app, ["web/srv/site"]).await.unwrap();

        times.push(start.elapsed());
        assert_eq!(done.job.entries_removed, 1 + 200 * (2 + 3));
    }
    assert!(times.iter().any(|took| *took < most), "{times:?}");
}

// --------------------------------------------------------------- permissions

#[tokio::test]
async fn untouched_bits_stay_as_they_were() {
    let server = server(Login::Open);
    server.write("/srv/tool", "x");
    server.change("/srv/tool", |file| file.mode = 0o104_750);
    server.make_folder("/srv/shared");
    server.change("/srv/shared", |folder| folder.mode = 0o043_770);
    server.write("/srv/shared/inside", "x");
    let app = App::new([("web", &server)]);

    // Others may read, and the group may not run it any more.
    let paths = ["web/srv/tool", "web/srv/shared"];
    let done = set_mode(&app, paths, 0o004, 0o010, false).await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.job.kind, JobKind::ServerMode);
    assert_eq!(server.inode("/srv/tool").unwrap().mode, 0o104_744);
    assert_eq!(server.inode("/srv/shared").unwrap().mode, 0o043_764);
    // Only what was chosen.
    assert_eq!(server.inode("/srv/shared/inside").unwrap().mode, 0o100_644);
}

/// Somebody puts a link to a file that nobody else may read in the place of one
/// that everybody shall be able to read.
#[tokio::test]
async fn a_file_that_becomes_a_link_does_not_open_the_one_it_leads_to() {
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
        server.write("/srv/public/report", "x");
        server.write("/home/key", "secret");
        server.change("/home/key", |file| file.mode = 0o100_600);
        let app = App::new([("web", &server)]);
        server.when(&format!("{last} /srv/public/report"), 1, |server| {
            server.put_a_link("/srv/public/report", "/home/key");
        });

        let paths = ["web/srv/public"];
        let done = set_mode(&app, paths, 0o066, 0, true).await.unwrap();

        assert_eq!(done.problems(), [("report", RemoteChanged)], "{last}");
        assert_eq!(server.inode("/home/key").unwrap().mode, 0o100_600);
        assert_eq!(server.inode("/srv/public").unwrap().mode, 0o040_777);
    }
}

/// An old system says no to the way that does not follow links. So it is asked in
/// another way, and the folder can be another one by then.
#[tokio::test]
async fn a_link_that_comes_up_between_two_ways_to_change_permissions_is_not_followed() {
    let server = TestServer::start(TestServerOptions {
        is_old: true,
        ..Default::default()
    });
    for folder in ["/srv/site", "/data"] {
        server.write(&format!("{folder}/a.txt"), "x");
    }
    let app = App::new([("web", &server)]);
    let theirs = all_in(&server, "/data");
    server.when("lsetstat /srv/site/a.txt", 1, |server| {
        server.put_a_link("/srv/site", "/data");
        thread::sleep(Duration::from_millis(600));
    });

    let done = set_mode(&app, ["web/srv/site/a.txt"], 0o066, 0, false).await;

    assert_eq!(done.unwrap().problems(), [("a.txt", RemoteChanged)]);
    assert_eq!(all_in(&server, "/data"), theirs);
}

/// Linux takes it away when somebody changes a file of a group that they are not
/// in. Whoever wants to change something else would not know.
#[tokio::test]
async fn marks_that_do_not_stay_are_told() {
    let server = server(Login::Open);
    for path in ["/srv/tool", "/srv/site/tool", "/srv/site/other"] {
        server.write(path, "x");
    }
    for path in ["/srv/tool", "/srv/site/tool"] {
        server.change(path, |file| (file.mode, file.gid) = (0o102_750, OTHER));
    }
    let app = App::new([("web", &server)]);

    let paths = ["web/srv/tool", "web/srv/site"];
    let done = set_mode(&app, paths, 0o020, 0, true).await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    let mut told: Vec<_> = done
        .outcomes
        .iter()
        .map(|it| (&*it.0, it.2, it.3))
        .collect();
    told.sort_by_key(|it| it.0);
    let changed = ItemStatus::Changed;
    let wanted = [
        ("sftp://web/srv/site", changed, None),
        ("sftp://web/srv/site/tool", changed, Some(NotAllKept)),
        ("sftp://web/srv/tool", changed, Some(NotAllKept)),
    ];
    assert_eq!(told, wanted);
    assert_eq!(done.job.entries_removed, 4);
    assert_eq!(server.inode("/srv/tool").unwrap().mode, 0o100_770);
}

/// It has said yes, but that proves nothing.
#[tokio::test]
async fn permissions_that_nobody_can_see_afterwards_are_not_told_as_changed() {
    for request in ["lsetstat", "setstat"] {
        let server = TestServer::start(TestServerOptions {
            no_openssh: request == "setstat",
            ..Default::default()
        });
        server.write("/srv/a.txt", "x");
        let app = App::new([("web", &server)]);
        server.when(&format!("{request} /srv/a.txt"), 1, |server| {
            server.fail_to_tell("/srv/a.txt");
        });

        let done = set_mode(&app, ["web/srv/a.txt"], 0o020, 0, false).await;

        let done = done.unwrap();
        assert_eq!(done.problems(), [("a.txt", OutcomeUnknown)], "{request}");
        assert_eq!(done.sources(ItemStatus::Unknown).len(), 1, "{request}");
    }
}

/// There can be very many before it, so the list is old when its turn comes.
#[tokio::test]
async fn permissions_that_were_right_some_time_ago_are_asked_for_again() {
    let server = server(Login::Open);
    server.write("/srv/site/a.txt", "x");
    server.change("/srv/site/a.txt", |file| file.mode = 0o100_664);
    let app = App::new([("web", &server)]);
    server.stall_at("readdir /srv/site", 1);

    let id = app.new_id();
    let (site, change) = (vec![on("web/srv/site")], (0o020, 0));
    let (set, clear) = change;
    let change = ModeChange { set, clear };
    let asked = app.files.set_mode(id.clone(), site, change, true);
    asked.await.unwrap();
    until(|| count(&server, "readdir /srv/site") > 0).await;
    time_goes_by(Duration::from_secs(6)).await;
    server.change("/srv/site/a.txt", |file| file.mode = 0o100_644);
    server.go_on();
    let done = app.end(&id).await;

    assert_eq!(done.problems(), []);
    assert_eq!(server.inode("/srv/site/a.txt").unwrap().mode, 0o100_664);
}

/// Nobody has changed anything about it.
#[tokio::test]
async fn what_has_vanished_meanwhile_is_told_when_permissions_change() {
    let server = server(Login::Open);
    for path in ["/srv/site/a.txt", "/srv/site/b.txt"] {
        server.write(path, "x");
    }
    let app = App::new([("web", &server)]);
    server.when("lstat /srv/site/a.txt", 1, |server| {
        server.disk().remove(b"/srv/site/a.txt", false).unwrap();
    });

    let done = set_mode(&app, ["web/srv/site"], 0o020, 0, true).await;

    assert_eq!(done.unwrap().problems(), [("a.txt", NotFound)]);
    assert_eq!(server.inode("/srv/site/b.txt").unwrap().mode, 0o100_664);
}

/// That one has them, and not the file that was chosen.
#[tokio::test]
async fn a_file_behind_a_link_that_has_come_up_is_not_told_as_right_already() {
    let server = server(Login::Open);
    for (folder, mode) in [("/srv/site", 0o100_600), ("/data", 0o100_640)] {
        let path = format!("{folder}/a.txt");
        server.write(&path, "x");
        server.change(&path, |file| file.mode = mode);
    }
    let app = App::new([("web", &server)]);
    // The first time it is only looked at.
    server.when("lstat /srv/site/a.txt", 2, |server| {
        server.put_a_link("/srv/site", "/data");
        thread::sleep(Duration::from_millis(600));
    });

    let done = set_mode(&app, ["web/srv/site/a.txt"], 0o040, 0, false).await;

    assert_eq!(done.unwrap().problems(), [("a.txt", RemoteChanged)]);
}

/// The person would look for a change that nobody has made.
#[tokio::test]
async fn what_had_these_permissions_already_is_told_so() {
    let server = server(Login::Open);
    for path in ["/srv/a.txt", "/srv/site/b.txt", "/srv/other/c.txt"] {
        server.write(path, "x");
    }
    server.change("/srv/other/c.txt", |file| file.mode = 0o100_600);
    let app = App::new([("web", &server)]);

    let paths = ["web/srv/a.txt", "web/srv/site", "web/srv/other"];
    let done = set_mode(&app, paths, 0o040, 0, true).await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.problems(), [("a.txt", AlreadySo), ("site", AlreadySo)]);
    let same = ["sftp://web/srv/a.txt", "sftp://web/srv/site"];
    assert_eq!(done.sources(ItemStatus::Skipped), same);
    let changed = ["sftp://web/srv/other"];
    assert_eq!(done.sources(ItemStatus::Changed), changed);
    assert_eq!(done.job.entries_removed, 1);
}

#[tokio::test]
async fn permissions_change_from_what_they_are_at_that_moment() {
    let server = server(Login::Open);
    server.write("/srv/site/a.txt", "x");
    server.write("/srv/b.txt", "x");
    let app = App::new([("web", &server)]);
    // Somebody takes away what was in the list, or what was told of it.
    server.when("readdir /srv/site", 1, |server| {
        server.change("/srv/site/a.txt", |file| file.mode = 0o100_600);
    });
    server.when("lstat /srv/b.txt", 2, |server| {
        server.change("/srv/b.txt", |file| file.mode = 0o104_700);
    });

    let paths = ["web/srv/site", "web/srv/b.txt"];
    let done = set_mode(&app, paths, 0o020, 0, true).await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(server.inode("/srv/site/a.txt").unwrap().mode, 0o100_620);
    assert_eq!(server.inode("/srv/b.txt").unwrap().mode, 0o104_720);
}

/// Some systems only do it for what a path leads to, whatever they offer.
#[tokio::test]
async fn permissions_change_also_on_old_systems() {
    let server = TestServer::start(TestServerOptions {
        is_old: true,
        ..Default::default()
    });
    for n in 0..300 {
        server.write(&format!("/srv/site/{n}"), "x");
    }
    let app = App::new([("web", &server)]);

    let done = set_mode(&app, ["web/srv/site"], 0o020, 0, true).await;

    let done = done.unwrap();
    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.job.entries_removed, 301);
    assert_eq!(server.inode("/srv/site/299").unwrap().mode, 0o100_664);
    // It is not asked again and again for what it cannot do.
    assert!(count(&server, "lsetstat ") <= 64);
}

#[tokio::test]
async fn permissions_that_a_server_does_not_change_are_not_told_as_changed() {
    for no_openssh in [false, true] {
        let server = TestServer::start(TestServerOptions {
            changes: Changes::Ignored,
            no_openssh,
            ..Default::default()
        });
        server.write("/srv/a.txt", "x");
        let app = App::new([("web", &server)]);

        let done = set_mode(&app, ["web/srv/a.txt"], 0o020, 0, false).await;

        let done = done.unwrap();
        assert_eq!(done.problems(), [("a.txt", UnsupportedProvider)]);
        assert_eq!(done.job.entries_removed, 0);
    }
}

#[tokio::test]
async fn only_what_gets_other_permissions_is_counted() {
    let server = server(Login::Open);
    for n in 0..100 {
        server.write(&format!("/srv/site/{n}"), "x");
    }
    server.change("/srv/site/7", |file| file.mode = 0o100_600);
    let app = App::new([("web", &server)]);

    let done = set_mode(&app, ["web/srv/site"], 0o040, 0, true).await;

    let done = done.unwrap();
    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.job.entries_removed, 1);
    let asked = count(&server, "lsetstat ") + count(&server, "setstat ");
    assert_eq!(asked, 1);
}

#[tokio::test]
async fn a_recursive_change_skips_links() {
    let server = server(Login::Open);
    server.write("/data/a.txt", "x");
    server.write("/srv/site/b.txt", "x");
    server.link("/srv/site/data", "/data");
    server.link("/srv/site/file", "/data/a.txt");
    server.link("/srv/site/nowhere", "/gone");
    let app = App::new([("web", &server)]);

    let done = set_mode(&app, ["web/srv/site"], 0, 0o044, true)
        .await
        .unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.job.entries_removed, 2);
    assert_eq!(server.inode("/srv/site").unwrap().mode, 0o040_711);
    assert_eq!(server.inode("/srv/site/b.txt").unwrap().mode, 0o100_600);
    assert_eq!(server.inode("/data").unwrap().mode, 0o040_755);
    assert_eq!(server.inode("/data/a.txt").unwrap().mode, 0o100_644);
}

/// As with `chmod`: a link has no permissions of its own.
#[tokio::test]
async fn a_link_that_was_chosen_stands_for_its_target() {
    let server = server(Login::Open);
    server.write("/data/a.txt", "x");
    server.link("/srv/data", "/data");
    server.link("/srv/nowhere", "/gone");
    let app = App::new([("web", &server)]);

    let paths = ["web/srv/data", "web/srv/nowhere"];
    let done = set_mode(&app, paths, 0, 0o044, true).await.unwrap();

    assert_eq!(done.problems(), [("nowhere", NotFound)]);
    assert_eq!(server.inode("/data").unwrap().mode, 0o040_711);
    assert_eq!(server.inode("/data/a.txt").unwrap().mode, 0o100_600);
}

#[tokio::test]
async fn nobody_changes_the_permissions_of_a_whole_server() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "x");
    server.link("/srv/all", "/");
    let app = App::new([("web", &server)]);

    // No folder has a row for it.
    let refused = set_mode(&app, ["web/"], 0, 0o004, true).await;
    assert_eq!(code(refused), InvalidRequest);
    let done = set_mode(&app, ["web/srv/all"], 0, 0o004, true)
        .await
        .unwrap();
    assert_eq!(done.problems(), [("all", InvalidRequest)]);

    assert_eq!(count(&server, "opendir "), 0);
    let asked = count(&server, "lsetstat ") + count(&server, "setstat ");
    assert_eq!(asked, 0);
}

#[tokio::test]
async fn removing_execute_from_a_folder_still_reaches_what_is_inside() {
    let server = server(Login::Open);
    for path in ["/srv/site/a", "/srv/site/one/b", "/srv/site/one/two/c"] {
        server.write(path, "x");
        server.change(path, |file| file.mode = 0o100_755);
    }
    let app = App::new([("web", &server)]);

    let done = set_mode(&app, ["web/srv/site"], 0, 0o111, true)
        .await
        .unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    for path in ["/srv/site/a", "/srv/site/one/b", "/srv/site/one/two/c"] {
        assert_eq!(server.inode(path).unwrap().mode, 0o100_644, "{path}");
    }
    for path in ["/srv/site", "/srv/site/one", "/srv/site/one/two"] {
        assert_eq!(server.inode(path).unwrap().mode, 0o040_644, "{path}");
    }
}

#[tokio::test]
async fn a_folder_that_cannot_be_read_is_changed_first_and_read_again() {
    let server = server(Login::Open);
    server.write("/srv/site/one/a.txt", "x");
    server.change("/srv/site/one/a.txt", |file| file.mode = 0o100_000);
    server.change("/srv/site/one", |folder| folder.mode = 0o040_000);
    server.change("/srv/site", |folder| folder.mode = 0o040_000);
    let app = App::new([("web", &server)]);

    let site = ["web/srv/site"];
    let done = set_mode(&app, site, 0o700, 0, true).await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(done.job.entries_removed, 3);
    for (path, mode) in [
        ("/srv/site", 0o040_700),
        ("/srv/site/one", 0o040_700),
        ("/srv/site/one/a.txt", 0o100_700),
    ] {
        assert_eq!(server.inode(path).unwrap().mode, mode, "{path}");
    }
}

/// It can be read, but nobody is told what is in it.
#[tokio::test]
async fn a_folder_that_cannot_be_entered_is_changed_first_and_read_again() {
    let server = server(Login::Open);
    server.write("/srv/site/one/a.txt", "x");
    server.change("/srv/site/one", |folder| folder.mode = 0o040_600);
    server.change("/srv/site", |folder| folder.mode = 0o040_600);
    let app = App::new([("web", &server)]);

    let site = ["web/srv/site"];
    let done = set_mode(&app, site, 0o020, 0, true).await.unwrap();
    assert_eq!(done.problems(), [("site", AccessDenied)]);
    let done = set_mode(&app, site, 0o110, 0, true).await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    for (path, mode) in [
        ("/srv/site", 0o040_730),
        ("/srv/site/one", 0o040_710),
        ("/srv/site/one/a.txt", 0o100_754),
    ] {
        assert_eq!(server.inode(path).unwrap().mode, mode, "{path}");
    }
}

#[tokio::test]
async fn what_belongs_to_somebody_else_is_told_and_the_rest_is_changed() {
    let server = server(Login::Open);
    for path in ["/srv/site/mine", "/srv/site/other", "/srv/site/hidden/a"] {
        server.write(path, "x");
    }
    server.change("/srv/site/other", |file| file.uid = OTHER);
    server.change("/srv/site/hidden", |folder| {
        (folder.uid, folder.mode) = (OTHER, 0o040_700);
    });
    let app = App::new([("web", &server)]);

    let done = set_mode(&app, ["web/srv/site"], 0o020, 0, true)
        .await
        .unwrap();

    let why = [("hidden", AccessDenied), ("other", AccessDenied)];
    assert_eq!(done.problems(), why);
    assert_eq!(done.job.status, CopyStatus::Failed);
    assert_eq!(server.inode("/srv/site/mine").unwrap().mode, 0o100_664);
    assert_eq!(server.inode("/srv/site").unwrap().mode, 0o040_775);
}

/// Some servers do not tell them.
#[tokio::test]
async fn permissions_that_are_not_known_are_not_guessed() {
    let server = server(Login::Open);
    server.write("/srv/site/a.txt", "x");
    server.show("/srv/site", vec![Shown::new("untold", 0)]);
    let app = App::new([("web", &server)]);

    let done = set_mode(&app, ["web/srv/site"], 0o020, 0, true)
        .await
        .unwrap();

    assert_eq!(done.problems(), [("untold", UnsupportedProvider)]);
    for change in ["setstat", "lsetstat"] {
        assert_eq!(count(&server, &format!("{change} /srv/site/untold")), 0);
    }
    assert_eq!(server.inode("/srv/site/a.txt").unwrap().mode, 0o100_664);
}

#[tokio::test]
async fn permissions_that_the_list_does_not_tell_are_asked_for() {
    let server = TestServer::start(TestServerOptions {
        bare_lists: true,
        ..Default::default()
    });
    server.write("/srv/site/one/a.txt", "x");
    server.write("/srv/site/closed/b.txt", "x");
    server.change("/srv/site/closed", |folder| folder.mode = 0o040_000);
    let app = App::new([("web", &server)]);

    let done = set_mode(&app, ["web/srv/site"], 0o720, 0, true).await;

    assert_eq!(done.unwrap().job.status, CopyStatus::Succeeded);
    for (path, mode) in [
        ("/srv/site/one", 0o040_775),
        ("/srv/site/one/a.txt", 0o100_764),
        ("/srv/site/closed", 0o040_720),
        ("/srv/site/closed/b.txt", 0o100_764),
    ] {
        assert_eq!(server.inode(path).unwrap().mode, mode, "{path}");
    }
}

#[tokio::test]
async fn a_change_without_sense_is_refused() {
    let server = server(Login::Open);
    server.write("/srv/a.txt", "x");
    let app = App::new([("web", &server)]);

    for (set, clear) in [(0o4_000, 0), (0, 0o1_000), (0o100, 0o100), (0, 0)] {
        let refused = set_mode(&app, ["web/srv/a.txt"], set, clear, false).await;
        assert_eq!(code(refused), InvalidRequest, "{set:o} {clear:o}");
    }

    assert_eq!(app.jobs.list().len(), 0);
    assert_eq!(server.inode("/srv/a.txt").unwrap().mode, 0o100_644);
}
