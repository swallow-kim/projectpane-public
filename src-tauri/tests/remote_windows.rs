#![cfg(windows)]
//! Files on servers with Windows, where junctions look like folders, a mark
//! keeps files from being removed, and names do not differ in case. With the
//! ssh.exe of Windows and test servers, and without anything of the user's own.

#[path = "support/credentials.rs"]
mod credentials;
#[path = "support/remote_app.rs"]
mod remote_app;
#[path = "support/ssh_client.rs"]
mod ssh_client;
#[path = "support/ssh_server.rs"]
mod ssh_server;

use std::{fs, thread, time::Duration};

use FaultCode::*;
use projectpane_core::{
    domain::{Fault, FaultCode, operations::ItemStatus},
    services::{
        copy_jobs::CopyStatus,
        remote::{
            manage::{ModeChange, NewKind},
            transfer::Choice::{Overwrite, Skip},
        },
    },
};
use remote_app::{App, LARGE, count, delete, move_into, on, up_to};
use ssh_client::{server, until};
use ssh_server::{Login, TestServer, TestServerOptions, disk::OTHER};
use tokio::{join, time::sleep};

fn windows() -> TestServer {
    let server = windows_at(b"/C:/Users/tester");
    server.make_folder("/C:/Users/tester");
    server.write("/D:/data/keep.txt", "keep");
    server
}

/// Everybody only sees one folder there, and no drives.
fn windows_without_drives() -> TestServer {
    let server = windows_at(b"/");
    server.write("/data/keep.txt", "keep");
    server
}

fn windows_at(home: &'static [u8]) -> TestServer {
    windows_with(TestServerOptions {
        home,
        ..Default::default()
    })
}

fn windows_with(options: TestServerOptions) -> TestServer {
    let server = TestServer::start(options);
    let mut disk = server.disk();
    disk.has_windows = true;
    disk.ignores_case = true;
    drop(disk);
    server
}

// ------------------------------------------------------------------ removing

#[tokio::test]
async fn a_junction_goes_without_what_it_leads_to() {
    let server = windows();
    server.write("/D:/srv/site/index.html", "x");
    server.junction("/D:/srv/site/data", "/D:/data");
    server.junction("/D:/srv/site/loop", "/D:/srv/site");
    server.junction("/D:/srv/site/dead", "/D:/gone");
    server.junction("/D:/srv/chosen", "/D:/data");
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/D:/srv/site", "web/D:/srv/chosen"]);
    let done = done.await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(server.names("/D:/srv"), [""; 0]);
    assert_eq!(server.read("/D:/data/keep.txt"), b"keep");
}

/// Nobody may remove it, so all that is in the other folder has to stay too.
#[tokio::test]
async fn a_junction_that_cannot_go_is_not_entered() {
    let server = windows();
    server.junction("/D:/srv/site/data", "/D:/data");
    server.change("/D:/srv/site/data", |junction| junction.uid = OTHER);
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/D:/srv/site"]).await.unwrap();

    let why = [("data", AccessDenied), ("site", FolderKept)];
    assert_eq!(done.problems(), why);
    assert_eq!(server.read("/D:/data/keep.txt"), b"keep");
    assert_eq!(count(&server, "opendir /D:/srv/site/data"), 0);
}

#[tokio::test]
async fn a_junction_that_was_a_folder_a_moment_ago_is_not_entered() {
    let server = windows();
    server.write("/D:/srv/site/data/file", "x");
    server.when("opendir /D:/srv/site/data", 1, |server| {
        let mut disk = server.disk();
        disk.remove(b"/D:/srv/site/data/file", false).unwrap();
        disk.put("/D:/srv/site/data", 0o040_707, b"/D:/data");
    });
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/D:/srv/site"]).await.unwrap();

    let why = [("data", RemoteChanged), ("site", FolderKept)];
    assert_eq!(done.problems(), why);
    assert_eq!(server.names("/D:/srv/site"), ["data"]);
    assert_eq!(server.read("/D:/data/keep.txt"), b"keep");
}

/// Others would remove what is behind the junction.
#[tokio::test]
async fn what_may_be_a_junction_is_not_entered_where_nobody_can_tell() {
    let server = windows_with(TestServerOptions {
        home: b"/C:/Users/tester",
        no_readlink: true,
        ..Default::default()
    });
    server.write("/D:/data/keep.txt", "keep");
    server.write("/D:/srv/site/data/file", "x");
    server.write("/D:/srv/a.txt", "x");
    server.make_folder("/D:/srv/empty");
    server.when("opendir /D:/srv/site/data", 1, |server| {
        let mut disk = server.disk();
        disk.remove(b"/D:/srv/site/data/file", false).unwrap();
        disk.put("/D:/srv/site/data", 0o040_707, b"/D:/data");
    });
    let app = App::new([("web", &server)]);

    let paths = ["web/D:/srv/site", "web/D:/srv/a.txt", "web/D:/srv/empty"];
    let done = delete(&app, paths).await.unwrap();

    assert_eq!(done.problems(), [("site", UnsupportedProvider)]);
    assert_eq!(server.names("/D:/srv"), ["site"]);
    assert_eq!(server.read("/D:/data/keep.txt"), b"keep");
}

/// Every profile has such a junction, for old programs.
fn with_a_profile(server: &TestServer) {
    let profile = "/C:/Users/tester";
    server.make_folder(&format!("{profile}/AppData/Roaming"));
    server.junction(
        &format!("{profile}/Application Data"),
        &format!("{profile}/AppData/Roaming"),
    );
}

/// A server can say the same about both. Then it would look like a full folder.
#[tokio::test]
async fn a_full_folder_stays_where_nobody_has_seen_what_a_junction_looks_like() {
    for (no_openssh, has_profile, junctions_look_like_folders, is_strange) in [
        (false, true, true, false),
        (true, true, true, false),
        (true, false, true, false),
        (true, false, false, false),
        // This is another answer, but not about the junction.
        (true, true, true, true),
    ] {
        let server = windows_with(TestServerOptions {
            home: b"/C:/Users/tester",
            no_openssh,
            junctions_look_like_folders,
            ..Default::default()
        });
        server.make_folder("/C:/Users/tester");
        if has_profile {
            with_a_profile(&server);
        }
        if is_strange {
            server.answer_strangely("readlink /C:/Users/tester/Application Data");
        }
        server.change("/C:/Users/tester", |home| home.time = 1_600_000_000);
        for path in ["/D:/data/keep.txt", "/D:/srv/site/a.txt", "/D:/srv/b.txt"] {
            server.write(path, "keep");
        }
        server.junction("/D:/srv/site/data", "/D:/data");
        server.make_folder("/D:/srv/empty");
        let app = App::new([("web", &server)]);

        let paths = ["web/D:/srv/site", "web/D:/srv/b.txt", "web/D:/srv/empty"];
        let done = delete(&app, paths).await.unwrap();

        let what = (no_openssh, has_profile, junctions_look_like_folders);
        let what = format!("{what:?} {is_strange}");
        let why = [("site", UnsupportedProvider)];
        assert_eq!(done.problems(), why, "{what}");
        assert_eq!(server.names("/D:/srv"), ["site"], "{what}");
        assert_eq!(server.names("/D:/srv/site"), ["a.txt", "data"], "{what}");
        assert_eq!(server.names("/D:/data"), ["keep.txt"], "{what}");
    }
}

#[tokio::test]
async fn a_full_folder_goes_where_the_profile_shows_what_a_junction_looks_like() {
    let server = windows_with(TestServerOptions {
        home: b"/C:/Users/tester",
        no_openssh: true,
        ..Default::default()
    });
    with_a_profile(&server);
    for path in ["/D:/data/keep.txt", "/D:/srv/site/deep/a.txt"] {
        server.write(path, "keep");
    }
    server.junction("/D:/srv/site/data", "/D:/data");
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/D:/srv/site"]).await.unwrap();

    assert_eq!(done.problems(), []);
    assert_eq!(server.names("/D:/srv"), [""; 0]);
    assert_eq!(server.names("/D:/data"), ["keep.txt"]);
}

/// Everybody goes to the newest release by one.
#[tokio::test]
async fn nothing_goes_behind_a_junction_that_leads_elsewhere_meanwhile() {
    let server = windows();
    for release in ["1", "2"] {
        let logs = format!("/D:/releases/{release}/logs");
        server.write(&format!("{logs}/a.txt"), "x");
        // Only the home folder is as new as it.
        server.change(&logs, |folder| folder.time = 1_500_000_000);
    }
    server.junction("/D:/current", "/D:/releases/1");
    server.change("/D:/current", |junction| junction.time = 1_600_000_000);
    let app = App::new([("web", &server)]);
    server.when("readdir /D:/current/logs", 1, |server| {
        server.junction("/D:/current", "/D:/releases/2");
        thread::sleep(Duration::from_millis(600));
    });

    let done = delete(&app, ["web/D:/current/logs"]).await.unwrap();

    assert_eq!(done.problems(), [("logs", RemoteChanged)]);
    for release in ["1", "2"] {
        let logs = server.names(&format!("/D:/releases/{release}/logs"));
        assert_eq!(logs, ["a.txt"], "{release}");
    }
}

/// The folder that they are in can become one at any time.
#[tokio::test]
async fn a_junction_that_comes_up_above_the_chosen_ones_is_noticed_soon() {
    let server = windows();
    let names: Vec<_> = (0..1_000).map(|n| format!("{n:04}")).collect();
    for name in &names {
        server.write(&format!("/D:/srv/current/{name}"), "old");
        server.write(&format!("/D:/new/{name}"), "new");
    }
    // Everybody goes there by one, and that is all right.
    server.junction("/D:/www", "/D:/srv");
    let app = App::new([("web", &server)]);
    server.when("remove /D:/www/current/", 1, |server| {
        let mut disk = server.disk();
        disk.rename(b"/D:/srv/current", b"/D:/srv/old", false)
            .unwrap();
        disk.put("/D:/srv/current", 0o040_707, b"/D:/new");
    });

    let chosen = names.iter().map(|it| format!("web/D:/www/current/{it}"));
    let chosen: Vec<_> = chosen.collect();
    let done = delete(&app, chosen.iter().map(String::as_str)).await;

    // Those that were under way then are gone.
    let left = server.names("/D:/new").len();
    assert!(left > 500, "{left}");
    let done = done.unwrap();
    let why = done.problems();
    assert_eq!(why.len(), left);
    assert!(why.iter().all(|(_, code)| *code == RemoteChanged));
}

#[tokio::test]
async fn links_go_without_what_they_lead_to() {
    let server = windows();
    server.link("/D:/srv/site/folder", "/D:/data");
    server.link("/D:/srv/site/file", "/D:/data/keep.txt");
    server.link("/D:/srv/chosen", "/D:/data");
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/D:/srv/site", "web/D:/srv/chosen"]);
    let done = done.await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(server.names("/D:/srv"), [""; 0]);
    assert_eq!(server.read("/D:/data/keep.txt"), b"keep");
}

/// As when they are removed on this PC. Git marks all that it stores.
#[tokio::test]
async fn read_only_files_and_folders_go_too() {
    let server = windows();
    server.write("/D:/srv/repo/objects/ab/cdef", "x");
    server.make_folder("/D:/srv/repo/empty");
    server.change("/D:/srv/repo/objects/ab/cdef", |file| file.mode = 0o100_405);
    server.change("/D:/srv/repo/objects", |folder| folder.mode = 0o040_505);
    server.change("/D:/srv/repo/empty", |folder| folder.mode = 0o040_505);
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/D:/srv/repo"]).await.unwrap();

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(server.names("/D:/srv"), [""; 0]);
}

#[tokio::test]
async fn what_cannot_go_stays_read_only() {
    let server = windows();
    server.write("/D:/srv/site/file", "x");
    server.change("/D:/srv/site/file", |file| {
        file.mode = 0o100_405;
        file.uid = OTHER;
    });
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/D:/srv/site"]).await.unwrap();

    let why = [("file", AccessDenied), ("site", FolderKept)];
    assert_eq!(done.problems(), why);
    assert_eq!(server.inode("/D:/srv/site/file").unwrap().mode, 0o100_405);
}

/// The mark is off for a moment, and nobody hears whether the file is gone.
#[tokio::test]
async fn a_file_that_may_have_lost_its_mark_is_told() {
    let server = windows();
    server.write("/D:/srv/a.txt", "x");
    server.change("/D:/srv/a.txt", |file| file.mode = 0o100_405);
    let app = App::new([("web", &server)]);
    server.when("remove /D:/srv/a.txt", 2, |server| {
        server.drop_connections();
    });

    let done = delete(&app, ["web/D:/srv/a.txt"]).await.unwrap();

    assert_eq!(done.problems(), [("a.txt", ModeNotRestored)]);
    assert_eq!(done.sources(ItemStatus::Unknown).len(), 1);
}

#[tokio::test]
async fn a_mark_that_is_taken_off_during_a_cancel_comes_back() {
    for is_cut in [false, true] {
        let server = windows();
        server.write("/D:/srv/a.txt", "x");
        server.change("/D:/srv/a.txt", |file| file.mode = 0o100_405);
        let app = App::new([("web", &server)]);
        let id = app.new_id();
        let (jobs, job) = (app.jobs.clone(), id.clone());
        server.when("setstat /D:/srv/a.txt", 1, move |server| {
            jobs.cancel(&job);
            if is_cut {
                server.drop_connections();
            }
        });

        let file = vec![on("web/D:/srv/a.txt")];
        app.files.delete(id.clone(), file).await.unwrap();
        let done = app.end(&id).await;

        assert_eq!(done.job.status, CopyStatus::Cancelled, "{is_cut}");
        let (mode, problems) = match is_cut {
            false => (0o100_405, vec![]),
            // Nobody can do anything about it any more.
            true => (0o100_605, vec![("a.txt", ModeNotRestored)]),
        };
        assert_eq!(done.problems(), problems, "{is_cut}");
        assert_eq!(server.inode("/D:/srv/a.txt").unwrap().mode, mode);
        assert_eq!(count(&server, "remove "), 1, "{is_cut}");
    }
}

/// Whatever is there by then, the mark of the file behind it is not touched.
#[tokio::test]
async fn the_mark_of_something_else_stays_when_a_link_takes_the_place() {
    for (path, other) in [
        ("/D:/srv/a.txt", "/D:/data/keep.txt"),
        ("/D:/srv/folder", "/D:/data"),
    ] {
        let server = windows();
        server.write("/D:/srv/a.txt", "x");
        server.make_folder("/D:/srv/folder");
        server.change(path, |it| it.mode &= !0o200);
        let before = server.inode(other).unwrap().mode;
        let app = App::new([("web", &server)]);
        let first = ["remove ", "rmdir "][usize::from(path.ends_with("folder"))];
        server.when(&format!("{first}{path}"), 1, move |server| {
            match path.ends_with("folder") {
                true => server.junction(path, other),
                false => server.link(path, other),
            }
            server.change(path, |it| (it.uid, it.mode) = (OTHER, it.mode & !0o200));
        });

        let done = delete(&app, [&*format!("web{path}")]).await.unwrap();

        let name = path.rsplit('/').next().unwrap();
        assert_eq!(done.problems(), [(name, AccessDenied)]);
        assert_eq!(server.inode(other).unwrap().mode, before, "{path}");
        assert_eq!(count(&server, "setstat "), 0, "{path}");
    }
}

/// The answer says nothing, and something else is at the path of its folder when
/// the app looks for it.
#[tokio::test]
async fn a_file_is_not_told_as_deleted_when_it_is_missing_in_another_folder() {
    let server = windows();
    server.write("/D:/srv/app/a.txt", "x");
    server.change("/D:/srv/app/a.txt", |file| file.mode = 0o100_405);
    let app = App::new([("web", &server)]);
    server.answer_strangely("remove /D:/srv/app/a.txt");
    server.when("remove /D:/srv/app/a.txt", 2, |server| {
        server.when("lstat /D:/srv/app/a.txt", 1, |server| {
            server.put_a_link("/D:/srv/app", "/D:/data");
        });
    });

    let done = delete(&app, ["web/D:/srv/app/a.txt"]).await.unwrap();

    assert_eq!(done.problems(), [("a.txt", ModeNotRestored)]);
    assert_eq!(done.sources(ItemStatus::Unknown).len(), 1);
}

/// To take the mark off is another request, and the folder can be another one by
/// then.
#[tokio::test]
async fn a_read_only_file_behind_a_junction_that_has_come_up_stays() {
    let server = windows();
    for path in ["/D:/srv/app/a.txt", "/D:/data/a.txt"] {
        server.write(path, "x");
        server.change(path, |file| file.mode = 0o100_405);
    }
    let app = App::new([("web", &server)]);
    server.when("remove /D:/srv/app/a.txt", 1, |server| {
        becomes_a_junction(server, "/D:/srv/app");
    });

    let done = delete(&app, ["web/D:/srv/app/a.txt"]).await.unwrap();

    assert_eq!(done.problems(), [("a.txt", RemoteChanged)]);
    assert_eq!(server.inode("/D:/data/a.txt").unwrap().mode, 0o100_405);
    // Not even for a moment.
    assert_eq!(count(&server, "setstat "), 0);
}

#[tokio::test]
async fn a_whole_drive_or_the_home_folder_cannot_be_removed() {
    let server = windows();
    let app = App::new([("web", &server)]);

    let kept = [
        "web/",
        "web/D:",
        "web/C:",
        "web/c:/users",
        "web/C:/Users/TESTER",
    ];
    for path in kept {
        let done = delete(&app, [path]).await;
        assert_eq!(done.err(), Some(Fault::new(ProtectedFolder)), "{path}");
    }

    assert_eq!(count(&server, "remove") + count(&server, "rmdir"), 0);
    assert_eq!(server.read("/D:/data/keep.txt"), b"keep");
}

/// Everybody only sees one folder there, so no path says that it is Windows.
#[tokio::test]
async fn the_home_folder_is_known_by_its_name_in_any_case() {
    let server = windows_at(b"/Users/tester");
    server.write("/Users/tester/a.txt", "x");
    let app = App::new([("web", &server)]);

    for path in ["web/users", "web/Users/TESTER"] {
        let done = delete(&app, [path]).await;
        assert_eq!(done.err(), Some(Fault::new(ProtectedFolder)), "{path}");
    }

    assert_eq!(server.names("/Users/tester"), ["a.txt"]);
}

/// Nobody is told where the junction leads.
#[tokio::test]
async fn the_home_folder_is_kept_also_behind_a_junction() {
    let server = windows_at(b"/C:/Users/tester");
    for name in ["tester", "other"] {
        server.write(&format!("/D:/people/{name}/a.txt"), "x");
    }
    server.junction("/C:/Users", "/D:/people");
    server.change("/D:/people/tester", |folder| folder.time = 1_600_000_000);
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/D:/people/tester"]).await.unwrap();
    assert_eq!(done.problems(), [("tester", ProtectedFolder)]);
    let done = delete(&app, ["web/D:/people"]).await.unwrap();
    let why = [("people", FolderKept), ("tester", ProtectedFolder)];
    assert_eq!(done.problems(), why);

    assert_eq!(server.names("/D:/people"), ["tester"]);
    assert_eq!(server.names("/D:/people/tester"), ["a.txt"]);
}

/// The home folder is behind a junction. An answer about it can be missing, or
/// be out of date a moment later.
#[tokio::test]
async fn the_home_folder_is_kept_when_what_is_told_about_it_changes() {
    let server = windows_at(b"/C:/Users/tester");
    server.write("/D:/people/tester/a.txt", "x");
    server.junction("/C:/Users", "/D:/people");
    let app = App::new([("web", &server)]);

    // Somebody puts the junction there anew.
    server.when("stat /C:/Users/tester", 1, |server| {
        server.disk().remove(b"/C:/Users", true).unwrap();
    });
    server.when("stat /D:/people/tester", 1, |server| {
        server.junction("/C:/Users", "/D:/people");
    });
    let done = delete(&app, ["web/D:/people/tester"]).await.unwrap();
    assert_eq!(done.problems(), [("tester", ProtectedFolder)]);

    // A program makes a file there.
    server.when("stat /D:/people/tester", 1, |server| {
        server.change("/D:/people/tester", |folder| folder.time += 100);
    });
    let done = delete(&app, ["web/D:/people/tester"]).await.unwrap();
    assert_eq!(done.problems(), [("tester", ProtectedFolder)]);

    // So it does between the answer about the chosen one and the last one.
    server.when("stat /C:/Users/tester", 2, |server| {
        server.change("/D:/people/tester", |folder| folder.time += 100);
    });
    let done = delete(&app, ["web/D:/people/tester"]).await.unwrap();
    assert_eq!(done.problems(), [("tester", ProtectedFolder)]);

    server.fail_to_tell("/C:/Users/tester");
    let done = delete(&app, ["web/D:/people/tester"]).await.unwrap();
    assert_eq!(done.problems(), [("tester", IoError)]);

    assert_eq!(server.names("/D:/people/tester"), ["a.txt"]);
    let asked = count(&server, "opendir ") + count(&server, "remove ");
    assert_eq!(asked, 0);
}

#[tokio::test]
async fn no_folder_goes_where_nobody_can_say_which_one_is_the_home_folder() {
    let server = windows_with(TestServerOptions {
        home: b"/C:/Users/tester",
        hides: &["time"],
        ..Default::default()
    });
    server.write("/D:/people/tester/a.txt", "x");
    server.write("/D:/people/b.txt", "x");
    server.junction("/C:/Users", "/D:/people");
    let app = App::new([("web", &server)]);

    let paths = ["web/D:/people/tester", "web/D:/people/b.txt"];
    let done = delete(&app, paths).await.unwrap();

    assert_eq!(done.problems(), [("tester", UnsupportedProvider)]);
    assert_eq!(server.names("/D:/people"), ["tester"]);
    assert_eq!(server.names("/D:/people/tester"), ["a.txt"]);
}

/// The question about the home folder can take longer than anybody goes by what
/// was there before: it is asked again when something goes on there.
#[tokio::test]
async fn a_junction_that_comes_up_during_the_question_about_the_home_folder_is_noticed() {
    // The chosen one, or something in it.
    for (chosen, told) in [("app/logs", "logs"), ("app", "app")] {
        let server = windows();
        for folder in ["/D:/srv/app/logs", "/D:/data/logs"] {
            server.make_folder(folder);
            server.change(folder, |folder| folder.time = 1_600_000_000);
        }
        server.change("/D:/srv/app", |folder| folder.time = 1_500_000_000);
        // Only then the home folder could have another path.
        server.junction("/D:/www", "/D:/srv");
        let app = App::new([("web", &server)]);
        server.when("stat /D:/www/app/logs", 1, |server| {
            server.change("/C:/Users/tester", |home| home.time += 1);
            // All looks at the same time have ended by then.
            server.when("stat /D:/www/app/logs", 1, |server| {
                becomes_a_junction(server, "/D:/srv/app");
            });
        });

        let done = delete(&app, [&*format!("web/D:/www/{chosen}")]).await;

        assert_eq!(done.unwrap().problems(), [(told, RemoteChanged)]);
        assert_eq!(server.names("/D:/data"), ["keep.txt", "logs"]);
    }
}

/// The home folder has the usual path, and another one through a junction.
#[tokio::test]
async fn the_home_folder_is_kept_also_when_the_chosen_ones_are_behind_a_junction() {
    let server = windows();
    for name in ["tester", "other"] {
        server.write(&format!("/C:/Users/{name}/a.txt"), "x");
    }
    server.change("/C:/Users/tester", |folder| folder.time = 1_600_000_000);
    server.junction("/D:/people", "/C:/Users");
    server.junction("/D:/all", "/C:/");
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/D:/people/tester"]).await.unwrap();
    assert_eq!(done.problems(), [("tester", ProtectedFolder)]);
    let done = delete(&app, ["web/D:/all/Users"]).await.unwrap();
    let why = [("Users", FolderKept), ("tester", ProtectedFolder)];
    assert_eq!(done.problems(), why);

    assert_eq!(server.names("/C:/Users"), ["tester"]);
    assert_eq!(server.names("/C:/Users/tester"), ["a.txt"]);
}

#[tokio::test]
async fn a_junction_that_comes_up_above_a_folder_is_not_entered() {
    let server = windows();
    server.write("/D:/data/logs/keep.txt", "keep");
    server.write("/D:/srv/site/app/logs/keep.txt", "x");
    server.when("opendir /D:/srv/site/app/logs", 1, |server| {
        let mut disk = server.disk();
        disk.rename(b"/D:/srv/site/app", b"/D:/srv/app", false)
            .unwrap();
        disk.put("/D:/srv/site/app", 0o040_707, b"/D:/data");
    });
    let app = App::new([("web", &server)]);

    let done = delete(&app, ["web/D:/srv/site"]).await.unwrap();

    let why = [("logs", RemoteChanged), ("site", FolderKept)];
    assert_eq!(done.problems(), why);
    assert_eq!(server.names("/D:/data/logs"), ["keep.txt"]);
}

// --------------------------------------------------------------------- names

/// Windows leaves out dots and spaces at the end, so another file would go.
#[tokio::test]
async fn what_has_a_name_that_stands_for_another_one_is_left_alone() {
    let server = windows();
    let linux = server_with_a_backup();
    for (path, content) in [
        ("/D:/srv/foo", "foo"),
        ("/D:/srv/foo.", "odd"),
        ("/D:/srv/site/foo ", "odd"),
        ("/D:/srv/site/other", "x"),
    ] {
        server.write(path, content);
    }
    let app = App::new([("web", &server), ("db", &linux)]);
    let odd = on("web/D:/srv/foo.");

    let done = delete(&app, ["web/D:/srv/foo.", "web/D:/srv/site"]);
    let why = [
        ("foo ", NameNotAllowed),
        ("foo.", NameNotAllowed),
        ("site", FolderKept),
    ];
    assert_eq!(done.await.unwrap().problems(), why);
    let renamed = app.rename(&odd, "bar").await;
    assert_eq!(renamed.unwrap_err().code, NameNotAllowed);
    let id = app.new_id();
    app.files
        .move_into(id.clone(), vec![odd], on("web/D:/data"))
        .await
        .unwrap();
    let done = app.end(&id).await;
    assert_eq!(done.problems(), [("foo.", NameNotAllowed)]);
    let done = app.copy(["web/D:/srv"], "db/backup", Skip).await;
    let why = [("foo ", NameNotAllowed), ("foo.", NameNotAllowed)];
    assert_eq!(done.problems(), why);

    assert_eq!(server.read("/D:/srv/foo"), b"foo");
    assert_eq!(server.names("/D:/srv"), ["foo", "foo.", "site"]);
    assert_eq!(server.names("/D:/srv/site"), ["foo "]);
    assert_eq!(linux.names("/backup/srv"), ["foo", "site"]);
}

#[tokio::test]
async fn names_that_windows_cannot_hold_are_not_given() {
    for (server, folder) in [(windows(), "/D:/data"), (windows_without_drives(), "/data")] {
        let app = App::new([("web", &server)]);
        let place = on(&format!("web{folder}"));
        let file = on(&format!("web{folder}/keep.txt"));

        for name in ["a:b", "CON", "dot.", "space ", "a\\b"] {
            for kind in [NewKind::File, NewKind::Folder] {
                let made = app.files.create(&place, name, kind).await;
                assert_eq!(made.unwrap_err().code, NameNotAllowed, "{name}");
            }
            let renamed = app.rename(&file, name).await;
            assert_eq!(renamed.unwrap_err().code, NameNotAllowed, "{name}");
        }

        assert_eq!(server.names(folder), ["keep.txt"]);
    }
}

/// It says nothing about the top folder, and that is where the app asks first.
#[tokio::test]
async fn windows_is_known_also_where_the_top_is_closed() {
    let there = |home: &'static [u8], has_windows| {
        let server = TestServer::start(TestServerOptions {
            home,
            closed_top: true,
            ..Default::default()
        });
        server.disk().has_windows = has_windows;
        server.make_folder(str::from_utf8(home).unwrap());
        server
    };
    for (home, has_windows) in [
        (&b"/C:/Users/tester"[..], true),
        (b"/Users/tester", true),
        (b"/", true),
        (b"/home/tester", false),
        (b"/", false),
    ] {
        let server = there(home, has_windows);
        server.make_folder("/data/srv");
        let app = App::new([("web", &server)]);
        let folder = on("web/data/srv");

        let made = app.files.create(&folder, "a:b", NewKind::File).await;

        let refusal = made.err().map(|fault| fault.code);
        let wanted = has_windows.then_some(NameNotAllowed);
        assert_eq!(refusal, wanted, "{home:?} {has_windows}");
    }
}

#[tokio::test]
async fn a_name_can_change_only_in_its_case() {
    // Also other systems than Windows take such names for one.
    let other = server(Login::Open);
    other.disk().ignores_case = true;
    for (server, folder) in [(windows(), "/D:/srv"), (other, "/srv")] {
        server.write(&format!("{folder}/readme.md"), "text");
        server.write(&format!("{folder}/site/index.html"), "in it");
        server.write(&format!("{folder}/taken"), "taken");
        let app = App::new([("web", &server)]);
        let path = |name: &str| on(&format!("web{folder}/{name}"));

        app.rename(&path("readme.md"), "README.md").await.unwrap();
        app.rename(&path("site"), "Site").await.unwrap();
        let refused = app.rename(&path("README.md"), "TAKEN").await;

        assert_eq!(refused.unwrap_err().code, DestinationExists);
        assert_eq!(server.names(folder), ["README.md", "Site", "taken"]);
        assert_eq!(server.names(&format!("{folder}/Site")), ["index.html"]);
    }
}

#[tokio::test]
async fn names_that_differ_in_case_are_two_elsewhere() {
    let server = server(Login::Open);
    server.write("/srv/readme.md", "one");
    server.write("/srv/README.md", "two");
    let app = App::new([("web", &server)]);

    let file = on("web/srv/readme.md");
    let refused = app.rename(&file, "README.md").await;

    assert_eq!(refused.unwrap_err().code, DestinationExists);
    assert_eq!(server.read("/srv/README.md"), b"two");
}

// ------------------------------------------------------------------- copying

/// Nobody can see there whether they lead back.
#[tokio::test]
async fn folders_elsewhere_are_left_out_of_a_download() {
    let server = windows();
    server.write("/D:/srv/site/index.html", "x");
    server.junction("/D:/srv/site/loop", "/D:/srv/site");
    server.link("/D:/srv/site/link", "/D:/srv/site");
    server.link("/D:/srv/site/file", "/D:/data/keep.txt");
    let app = App::new([("web", &server)]);

    let done = app.download(["/D:/srv/site"], "down", Skip).await;

    let left_out = [("link", LinkSkipped), ("loop", LinkSkipped)];
    assert_eq!(done.problems(), left_out);
    assert_eq!(app.names("down/site"), ["file", "index.html"]);
    assert_eq!(app.read("down/site/file"), b"keep");
}

#[tokio::test]
async fn a_junction_is_left_out_of_a_copy_there() {
    let server = windows();
    server.write("/D:/srv/site/index.html", "x");
    server.junction("/D:/srv/site/loop", "/D:/srv/site");
    server.make_folder("/D:/backup");
    let app = App::new([("web", &server)]);

    let done = app.copy(["web/D:/srv/site"], "web/D:/backup", Skip).await;

    assert_eq!(done.problems(), [("loop", LinkSkipped)]);
    assert_eq!(server.names("/D:/backup/site"), ["index.html"]);
}

/// Somebody puts a junction to `/D:/data` in the place of a folder. That takes
/// longer than anybody goes by what was there before, also on a busy PC.
fn becomes_a_junction(server: &ssh_server::Shared, folder: &str) {
    let old = format!("{folder}.old");
    let mut disk = server.disk();
    disk.rename(folder.as_bytes(), old.as_bytes(), false)
        .unwrap();
    drop(disk);
    server.junction(folder, "/D:/data");
    thread::sleep(Duration::from_millis(600));
}

/// It looks like the folder that was there, and what goes into it belongs
/// somewhere else.
#[tokio::test]
async fn nothing_goes_into_a_folder_that_has_become_a_junction_since_the_question() {
    for folder in ["/D:/srv/drop/site", "/D:/srv/drop", "/D:/srv"] {
        let server = windows();
        server.make_folder("/D:/srv/drop/site");
        let app = App::new([("web", &server)]);
        app.file("site/a.txt", "mine");
        fs::create_dir(app.pc("site/deep")).unwrap();
        let plan = app.plan(app.up([app.pc("site")], "/D:/srv/drop"));
        let plan = plan.await.unwrap();
        for there in ["/D:/data/drop/site", "/D:/data/site"] {
            server.make_folder(there);
        }
        becomes_a_junction(&server, folder);

        let done = app.start(&plan, Overwrite).await;

        assert_eq!(done.job.status, CopyStatus::Failed, "{folder}");
        for there in ["/D:/data/drop/site", "/D:/data/site"] {
            assert_eq!(server.names(there), [""; 0], "{folder}");
        }
        assert_eq!(count(&server, "write "), 0, "{folder}");
        assert_eq!(count(&server, "mkdir "), 0, "{folder}");
    }
}

#[tokio::test]
async fn nothing_goes_into_a_folder_that_becomes_a_junction_while_a_job_goes_on() {
    for folder in ["/D:/srv/site", "/D:/srv"] {
        let server = windows();
        server.make_folder("/D:/srv");
        server.make_folder("/D:/data/site");
        let app = App::new([("web", &server)]);
        app.file("site/a.txt", "mine");
        fs::create_dir(app.pc("site/deep")).unwrap();
        // They are made after the first one, and nothing goes into that yet.
        let mut sources = vec![app.pc("site")];
        for n in 0..10 {
            fs::create_dir(app.pc(&n.to_string())).unwrap();
            sources.push(app.pc(&n.to_string()));
        }
        server.when("mkdir /D:/srv/", 9, move |server| {
            becomes_a_junction(server, folder);
        });

        let done = app.run(up_to("web/D:/srv", sources), Overwrite).await;

        let problems = done.problems();
        for name in ["a.txt", "deep"] {
            assert!(problems.contains(&(name, RemoteChanged)), "{problems:?}");
        }
        assert_eq!(server.names("/D:/data/site"), [""; 0], "{folder}");
        assert_eq!(count(&server, "write "), 0, "{folder}");
    }
}

/// A junction looks like the folder that was there.
#[tokio::test]
async fn nothing_is_copied_there_from_a_folder_that_has_become_a_junction_meanwhile() {
    for (source, folder) in [
        ("web/D:/srv/site", "/D:/srv/site/config"),
        ("web/D:/srv/site", "/D:/srv/site"),
        ("web/D:/srv/site/config/a.txt", "/D:/srv/site/config"),
        ("web/D:/srv/site/config/a.txt", "/D:/srv/site"),
    ] {
        let server = windows();
        server.write("/D:/srv/site/config/a.txt", "mine");
        for file in ["/D:/data/a.txt", "/D:/data/config/a.txt"] {
            server.write(file, "theirs");
        }
        server.make_folder("/D:/backup");
        let app = App::new([("web", &server)]);
        let plan = app.plan(app.over([source], "web/D:/backup"));
        let plan = plan.await.unwrap();
        becomes_a_junction(&server, folder);

        let done = app.start(&plan, Overwrite).await;

        let what = format!("{source}, {folder}");
        assert_eq!(done.problems(), [("a.txt", RemoteChanged)], "{what}");
        for (path, _, file) in server.disk().all() {
            let is_mine = !path.starts_with("/D:/backup/") || file.data != b"theirs";
            assert!(is_mine, "{what}: {path}");
        }
    }
}

/// Whoever looks at the folder sees what is in the other one, and wants it there.
#[tokio::test]
async fn nothing_goes_through_a_junction_that_leads_elsewhere_since_the_question() {
    let server = windows();
    for release in ["/D:/releases/1", "/D:/releases/2"] {
        server.write(&format!("{release}/site/b.txt"), "theirs");
    }
    server.junction("/D:/current", "/D:/releases/1");
    server.change("/D:/current", |junction| junction.time = 1_600_000_000);
    let app = App::new([("web", &server)]);
    app.file("site/a.txt", "mine");
    // The target itself, a folder in it, and the one above it.
    for (target, source) in [
        ("/D:/current", "site/a.txt"),
        ("/D:/current", "site"),
        ("/D:/current/site", "site/a.txt"),
    ] {
        let request = app.up([app.pc(source)], target);
        let plan = app.plan(request).await.unwrap();
        server.junction("/D:/current", "/D:/releases/2");

        let done = app.start(&plan, Overwrite).await;

        assert_eq!(done.job.status, CopyStatus::Failed, "{source} to {target}");
        assert_eq!(server.names("/D:/releases/2"), ["site"]);
        assert_eq!(server.names("/D:/releases/2/site"), ["b.txt"]);
        server.junction("/D:/current", "/D:/releases/1");
        server.change("/D:/current", |junction| junction.time = 1_600_000_000);
    }
}

/// What a folder on the screen asks for has to wait for all that.
#[tokio::test]
async fn a_server_is_not_asked_about_all_folders_above_at_once() {
    let server = windows();
    let folder = format!("/D:{}", "/deep".repeat(100));
    server.write(&format!("{folder}/a.txt"), "x");
    let app = App::new([("web", &server)]);
    server.when("readlink /D:/deep", 1, |server| server.stall());

    let (id, path) = (app.new_id(), on(&format!("web{folder}/a.txt")));
    let begin = app.files.delete(id.clone(), vec![path]);
    let asked = async {
        until(|| count(&server, "readlink /D:/deep") > 0).await;
        sleep(Duration::from_millis(300)).await;
        let asked = count(&server, "readlink ");
        server.go_on();
        asked
    };
    let (begun, asked) = join!(begin, asked);
    begun.unwrap();
    let done = app.end(&id).await;

    assert_eq!(done.problems(), []);
    assert!(asked <= 20, "{asked}");
}

#[tokio::test]
async fn files_go_into_a_junction_that_was_there_at_the_question() {
    for target in ["/D:/srv", "/D:/srv/site"] {
        let server = windows();
        server.junction("/D:/srv/site", "/D:/data");
        let app = App::new([("web", &server)]);
        let source = match target {
            "/D:/srv" => "site",
            _ => "deep",
        };
        app.file(&format!("{source}/a.txt"), "mine");

        let done = app.upload([app.pc(source)], target, Overwrite).await;

        assert_eq!(done.problems(), [], "{target}");
        let there = match target {
            "/D:/srv" => "/D:/data/a.txt",
            _ => "/D:/data/deep/a.txt",
        };
        assert_eq!(server.read(there), b"mine");
    }
}

/// Then it can only be hoped for, as with every other program.
#[tokio::test]
async fn files_go_to_a_server_where_nobody_can_tell_junctions() {
    let server = windows_with(TestServerOptions {
        home: b"/C:/Users/tester",
        no_readlink: true,
        ..Default::default()
    });
    server.make_folder("/C:/Users/tester");
    server.make_folder("/D:/srv/site");
    let app = App::new([("web", &server)]);
    app.file("site/deep/a.txt", "mine");

    let done = app.upload([app.pc("site")], "/D:/srv", Overwrite).await;

    assert_eq!(done.problems(), []);
    assert_eq!(server.read("/D:/srv/site/deep/a.txt"), b"mine");
}

#[tokio::test]
async fn nothing_moves_out_of_or_into_a_folder_that_has_become_a_junction() {
    for folder in ["/D:/srv/in", "/D:/srv/out"] {
        let server = windows();
        server.make_folder("/D:/srv/out");
        server.write("/D:/srv/in/a.txt", "mine");
        if folder == "/D:/srv/in" {
            server.write("/D:/data/a.txt", "theirs");
        }
        let app = App::new([("web", &server)]);
        let theirs = server.names("/D:/data");
        server.when("lstat /D:/srv/out/", 1, move |server| {
            becomes_a_junction(server, folder);
        });

        let moved = move_into(&app, ["web/D:/srv/in/a.txt"], "web/D:/srv/out");
        let done = moved.await.unwrap();

        assert_eq!(done.problems(), [("a.txt", RemoteChanged)], "{folder}");
        assert_eq!(server.names("/D:/data"), theirs, "{folder}");
    }
}

#[tokio::test]
async fn a_junction_that_was_chosen_is_copied_as_a_folder() {
    let server = windows();
    server.junction("/D:/srv/data", "/D:/data");
    let app = App::new([("web", &server)]);

    let done = app.download(["/D:/srv/data"], "down", Skip).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(app.read("down/data/keep.txt"), b"keep");
}

/// The server does not tell the path of the file itself.
#[tokio::test]
async fn a_file_behind_a_link_is_replaced_and_the_link_stays() {
    let server = windows();
    server.link("/D:/srv/a.txt", "/D:/data/keep.txt");
    let app = App::new([("web", &server)]);
    let file = app.file("a.txt", "new content");

    let done = app.upload([file], "/D:/srv", Overwrite).await;

    assert_eq!(done.of(ItemStatus::Changed), ["sftp://web/D:/srv/a.txt"]);
    let link = server.inode("/D:/srv/a.txt").unwrap();
    assert_eq!(link.target().unwrap(), b"/D:/data/keep.txt");
    assert_eq!(server.read("/D:/data/keep.txt"), b"new content");
    assert_eq!(server.names("/D:/data"), ["keep.txt"]);
}

#[tokio::test]
async fn a_link_that_leads_to_another_file_since_the_question_is_not_followed() {
    let server = windows();
    for release in ["1", "2"] {
        let path = format!("/D:/releases/{release}");
        server.write(&path, "old");
        server.change(&path, |file| file.time = 1_600_000_000);
    }
    server.link("/D:/srv/a.txt", "/D:/releases/1");
    let app = App::new([("web", &server)]);
    let request = app.up([app.file("a.txt", "new")], "/D:/srv");
    let plan = app.plan(request).await.unwrap();
    server.link("/D:/srv/a.txt", "/D:/releases/2");

    let done = app.start(&plan, Overwrite).await;

    assert_eq!(done.problems(), [("a.txt", RemoteChanged)]);
    for release in ["1", "2"] {
        let path = format!("/D:/releases/{release}");
        assert_eq!(server.read(&path), b"old", "{release}");
    }
}

/// Nobody is told what these are, so another file in its place could be open to
/// more people.
#[tokio::test]
async fn a_file_that_is_there_keeps_its_access_rights() {
    let server = windows();
    for (name, mode) in [("a.txt", 0o100_607), ("secret.txt", 0o100_600)] {
        let path = format!("/D:/srv/{name}");
        server.write(&path, "old");
        // It can also be another group that may read it.
        server.change(&path, |file| (file.mode, file.gid) = (mode, OTHER));
    }
    let app = App::new([("web", &server)]);
    let files = ["a.txt", "secret.txt"].map(|name| app.file(name, "new content"));

    let done = app.upload(files, "/D:/srv", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    for (name, mode) in [("a.txt", 0o100_607), ("secret.txt", 0o100_600)] {
        let file = server.inode(&format!("/D:/srv/{name}")).unwrap();
        assert_eq!((file.mode, file.gid), (mode, OTHER), "{name}");
        assert_eq!(file.data, b"new content", "{name}");
    }
    assert_eq!(server.names("/D:/srv"), ["a.txt", "secret.txt"]);
}

#[tokio::test]
async fn a_read_only_file_is_not_replaced_and_nothing_else_stays() {
    let server = windows();
    server.write("/D:/srv/a.txt", "old");
    server.change("/D:/srv/a.txt", |file| file.mode = 0o100_405);
    let app = App::new([("web", &server)]);

    let done = app.upload([app.file("a.txt", "new content")], "/D:/srv", Overwrite);

    assert_eq!(done.await.problems(), [("a.txt", AccessDenied)]);
    assert_eq!(server.read("/D:/srv/a.txt"), b"old");
    assert_eq!(server.names("/D:/srv"), ["a.txt"]);
}

/// The source is not told to be where it goes.
#[tokio::test]
async fn a_file_copied_onto_itself_through_a_junction_stays_whole() {
    let server = windows();
    server.change("/D:/data/keep.txt", |file| file.mode = 0o100_600);
    server.write("/D:/data/other.txt", "other");
    server.junction("/D:/way", "/D:/data");
    let app = App::new([("web", &server)]);

    let sources = ["web/D:/data/keep.txt", "web/D:/data/other.txt"];
    app.copy(sources, "web/D:/way", Overwrite).await;

    assert_eq!(server.names("/D:/data"), ["keep.txt", "other.txt"]);
    assert_eq!(server.read("/D:/data/keep.txt"), b"keep");
    assert_eq!(server.read("/D:/data/other.txt"), b"other");
}

/// The server only knows what the link says, and that need not be the way there
/// without junctions.
#[tokio::test]
async fn a_link_does_not_replace_the_file_it_leads_to() {
    for (says, why) in [
        ("/D:/data/keep.txt", SameFile),
        ("/D:/way/keep.txt", DestinationExists),
    ] {
        let server = windows();
        server.junction("/D:/way", "/D:/data");
        server.link("/D:/srv/keep.txt", says);
        let app = App::new([("web", &server)]);

        let done = app.copy(["web/D:/srv/keep.txt"], "web/D:/data", Overwrite);

        assert_eq!(done.await.problems(), [("keep.txt", why)]);
        assert_eq!(server.read("/D:/data/keep.txt"), b"keep");
        assert_eq!(server.names("/D:/data"), ["keep.txt"]);
    }
}

// --------------------------------------------------------------- permissions

/// Windows makes them up, and with these ones everybody could write there.
#[tokio::test]
async fn what_is_copied_from_there_gets_the_usual_permissions() {
    for (windows, site) in [
        (windows(), "/D:/srv/site"),
        (windows_without_drives(), "/srv/site"),
    ] {
        let linux = server(Login::Open);
        windows.write(&format!("{site}/index.html"), "x");
        windows.write(&format!("{site}/large"), vec![7; LARGE]);
        windows.make_folder(&format!("{site}/empty"));
        for (path, mode) in [
            ("", 0o040_707),
            ("/empty", 0o040_707),
            ("/index.html", 0o100_607),
            ("/large", 0o100_607),
        ] {
            windows.change(&format!("{site}{path}"), |it| it.mode = mode);
        }
        linux.make_folder("/backup");
        let app = App::new([("web", &windows), ("db", &linux)]);

        let site = format!("web{site}");
        let done = app.copy([&*site], "db/backup", Overwrite).await;

        assert_eq!(done.job.status, CopyStatus::Succeeded);
        for (path, mode) in [
            ("/backup/site", 0o040_755),
            ("/backup/site/empty", 0o040_755),
            ("/backup/site/index.html", 0o100_644),
            ("/backup/site/large", 0o100_644),
        ] {
            let there = linux.inode(path).unwrap().mode;
            assert_eq!(there, mode, "{site} {path} {there:o}");
        }
    }
}

/// Without the right to write it would be marked as read-only.
#[tokio::test]
async fn what_is_copied_to_there_can_be_changed() {
    let (windows, linux) = (windows(), server(Login::Open));
    linux.write("/srv/site/index.html", "x");
    linux.change("/srv/site/index.html", |file| file.mode = 0o100_444);
    linux.change("/srv/site", |folder| folder.mode = 0o040_555);
    windows.make_folder("/D:/backup");
    let app = App::new([("web", &linux), ("pc", &windows)]);

    let done = app.copy(["web/srv/site"], "pc/D:/backup", Overwrite).await;

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    for path in ["/D:/backup/site", "/D:/backup/site/index.html"] {
        let there = windows.inode(path).unwrap().mode;
        assert_eq!(there & 0o200, 0o200, "{path} {there:o}");
    }
}

/// It has other ones.
#[tokio::test]
async fn there_are_no_permissions_to_change() {
    for (server, path) in [
        (windows(), "web/D:/data"),
        (windows_without_drives(), "web/data"),
    ] {
        let app = App::new([("web", &server)]);

        let change = ModeChange {
            set: 0o020,
            clear: 0,
        };
        let paths = vec![on(path)];
        let changed = app.files.set_mode(app.new_id(), paths, change, true).await;

        assert_eq!(changed.unwrap_err().code, UnsupportedProvider);
        assert_eq!(count(&server, "setstat"), 0);
    }
}

fn server_with_a_backup() -> TestServer {
    let server = server(Login::Open);
    server.make_folder("/backup");
    server
}
