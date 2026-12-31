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
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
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
                TransferRequest,
            },
        },
    },
};
use remote_app::{App, Done, LARGE, count, move_into, on};
use ssh_client::{both_that_rename, server, until};
use ssh_server::{
    Login, TestServer, TestServerOptions,
    disk::{Inode, OTHER},
};
use tokio::{join, time::sleep};

/// Long ago, so that everything that is written now has another time.
const BEFORE: u32 = 1_600_000_000;

/// A file that looks like every other one with a content of the same size.
fn write(server: &ssh_server::Shared, path: &str, content: &str) {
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
        let request = TransferRequest::Upload {
            sources: vec![source],
            target: on(&format!("{name}/srv")),
        };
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
            let request = TransferRequest::Upload {
                sources: vec![source],
                target: on(&format!("{name}/srv")),
            };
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

        let changed = [("a.txt", RemoteChanged), ("b.txt", RemoteChanged)];
        assert_eq!(done.problems(), changed, "{link:?}");
        assert_eq!(server.read("/srv/a.txt"), b"old");
        assert!(server.inode("/srv/b.txt").is_none());
        assert_eq!(server.read("/data/theirs"), b"bad");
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

// ------------------------------------------- a server that does not tell much

/// Two servers of the list can be one. Then the file that is written is the one
/// that is read.
#[tokio::test]
async fn a_file_is_not_emptied_when_nobody_tells_how_large_it_is() {
    let nothing: &[&str] = &[];
    for (from, to) in [
        (nothing, &["size"][..]),
        (&["size"], nothing),
        (&["size"], &["size"]),
        (&["size", "time"], &["size", "time"]),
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
        assert_eq!(done.problems(), [("a.txt", UnsupportedProvider)]);
        assert_eq!(count(&server, "truncate "), 0);
    }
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

// ---------------------------------------------------------- after a cancel

/// Everything on the server but the files that are not whole yet, and the names
/// on this PC.
fn all(server: &TestServer, app: &App) -> (Vec<(String, usize, Inode)>, Vec<PathBuf>) {
    let mut there = server.disk().all();
    there.retain(|(path, ..)| !path.contains("/.projectpane-"));
    // Some servers move a file by a second name. It loses the old one also after
    // a cancel, as it would be at both places otherwise.
    let is_new = |(path, ..): &&(String, usize, _)| path.starts_with("/backup/");
    let moved: Vec<_> = there.iter().filter(is_new).map(|it| it.1).collect();
    there.retain(|(path, number, _)| !path.starts_with("/srv/") || !moved.contains(number));
    for (.., inode) in &mut there {
        if inode.is_folder() {
            inode.time = 0;
        }
    }
    let mut here = app.all_files();
    here.retain(|path| !path.to_string_lossy().contains(".projectpane-"));
    here.sort();
    (there, here)
}

/// Cancels what `begin` begins at its first request, then at its second and so
/// on, while the answer to that is on its way. Nothing changes after that.
/// `begin` calls the other function right before the requests that count.
async fn cancel_at_each_request(
    server: &TestServer,
    app: &App,
    reset: impl Fn(),
    begin: impl AsyncFn(String, &dyn Fn()),
) {
    for number in 1.. {
        let cancel = async |patience| {
            reset();
            cancel_at(number, Duration::from_millis(patience), server, app, &begin).await
        };
        let mut done = cancel(30).await;
        // On a PC that is busy what was sent before may only arrive after that.
        if done.is_err() {
            done = cancel(1_000).await;
        }
        let has_come = done.unwrap_or_else(|requests| {
            panic!("{number}: {requests:?} after the cancel");
        });
        if !has_come {
            assert!(number > 5);
            return;
        }
    }
}

/// Whether there were so many requests. Those that came after the cancel if
/// something has changed after it. What goes out without waiting for the answer
/// that is held has arrived after `patience`.
async fn cancel_at(
    number: usize,
    patience: Duration,
    server: &TestServer,
    app: &App,
    begin: &impl AsyncFn(String, &dyn Fn()),
) -> Result<bool, Vec<String>> {
    let is_held = Arc::<AtomicBool>::default();
    let arm = || {
        let is_held = is_held.clone();
        server.when("", number, move |server| {
            server.stall();
            is_held.store(true, SeqCst);
        });
    };
    let id = app.new_id();
    let has_ended = || {
        let job = app.jobs.get(&id);
        job.is_ok_and(|job| !job.job.status.active())
    };
    let cancel = async {
        until(|| is_held.load(SeqCst) || has_ended()).await;
        sleep(patience).await;
        let before = all(server, app);
        let is_cancelled = !has_ended() && app.jobs.cancel(&id).is_ok();
        let sent = server.requests().len();
        server.go_on();
        is_cancelled.then_some((before, sent))
    };
    let ((), cancelled) = join!(begin(id.clone(), &arm), cancel);
    app.end(&id).await;
    match cancelled {
        Some((before, sent)) if all(server, app) != before => {
            Err(server.requests().split_off(sent))
        }
        _ => Ok(is_held.load(SeqCst)),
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
    cancel_at_each_request(&server, &app, reset, async |id, arm| {
        let request = app.up([&sources[0], &sources[1]], "/srv");
        let plan = app.transfers.plan(id, request).await.unwrap();
        arm();
        app.begin(&plan, Overwrite).unwrap();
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
    app.jobs.cancel(&plan.id).unwrap();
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
    cancel_at_each_request(&server, &app, reset, async |id, arm| {
        let sources = ["web/srv/a.txt", "web/srv/site", "web/srv/latest"];
        let request = app.over(sources, "web/backup");
        let plan = app.transfers.plan(id, request).await.unwrap();
        arm();
        app.begin(&plan, Overwrite).unwrap();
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
    cancel_at_each_request(&server, &app, reset, async |id, arm| {
        let request = app.down(["/srv/a.bin", "/srv/site"], "down");
        let plan = app.transfers.plan(id, request).await.unwrap();
        arm();
        app.begin(&plan, Skip).unwrap();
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
        cancel_at_each_request(&server, &app, reset, async |id, arm| {
            let sources = ["a.txt", "b.txt", "site"].map(|name| on(&format!("web/srv/{name}")));
            arm();
            let moved = app.files.move_into(id, sources.into(), on("web/backup"));
            moved.await.unwrap();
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
    cancel_at_each_request(&server, &app, reset, async |id, arm| {
        arm();
        app.files.delete(id, site()).await.unwrap();
    })
    .await;
    let change = ModeChange {
        set: 0o020,
        clear: 0o004,
    };
    cancel_at_each_request(&server, &app, reset, async |id, arm| {
        arm();
        app.files.set_mode(id, site(), change, true).await.unwrap();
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
        server.when(&format!("{request} /backup/"), 1, |server| {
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
    app.jobs.cancel(&plan.id).unwrap();
    let done = app.end(&plan.id).await;

    assert_eq!(server.read("/srv/a.txt"), b"new");
    assert_eq!(done.of(ItemStatus::Changed), ["sftp://web/srv/a.txt"]);
}
