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

use FaultCode::*;
use projectpane_core::{
    domain::{Fault, FaultCode, operations::ItemStatus},
    services::{
        copy_jobs::CopyStatus,
        remote::{
            manage::ModeChange,
            transfer::Choice::{Overwrite, Skip},
        },
    },
};
use remote_app::{App, Done, count, on};
use ssh_client::server;
use ssh_server::{Login, TestServer, TestServerOptions, disk::OTHER};

fn windows() -> TestServer {
    let server = TestServer::start(TestServerOptions {
        home: b"/C:/Users/tester",
        ..Default::default()
    });
    let mut disk = server.disk();
    disk.has_windows = true;
    disk.ignores_case = true;
    drop(disk);
    server.make_folder("/C:/Users/tester");
    server.write("/D:/data/keep.txt", "keep");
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

    assert_eq!(done.problems(), [("data", AccessDenied)]);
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

    assert_eq!(done.job.status, CopyStatus::Succeeded);
    assert_eq!(server.names("/D:/srv"), [""; 0]);
    assert_eq!(server.read("/D:/data/keep.txt"), b"keep");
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

    assert_eq!(done.problems(), [("file", AccessDenied)]);
    assert_eq!(server.inode("/D:/srv/site/file").unwrap().mode, 0o100_405);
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

// --------------------------------------------------------------------- names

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

        app.files
            .rename(&path("readme.md"), "README.md")
            .await
            .unwrap();
        app.files.rename(&path("site"), "Site").await.unwrap();
        let refused = app.files.rename(&path("README.md"), "TAKEN").await;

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
    let refused = app.files.rename(&file, "README.md").await;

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

// --------------------------------------------------------------- permissions

/// It has other ones.
#[tokio::test]
async fn there_are_no_permissions_to_change() {
    let server = windows();
    let app = App::new([("web", &server)]);

    let change = ModeChange {
        set: 0o020,
        clear: 0,
    };
    let paths = vec![on("web/D:/data")];
    let changed = app.files.set_mode(app.new_id(), paths, change, true).await;

    assert_eq!(changed.unwrap_err().code, UnsupportedProvider);
    assert_eq!(count(&server, "setstat"), 0);
}

async fn delete<const N: usize>(app: &App, paths: [&str; N]) -> Result<Done, Fault> {
    let id = app.new_id();
    let paths = paths.map(on).into();
    app.files.delete(id.clone(), paths).await?;
    Ok(app.end(&id).await)
}
