#![cfg(windows)]
//! One connection per server for the whole app: who shares it, who is asked,
//! what is remembered and when it ends. With the ssh.exe of Windows and real
//! servers, and without anything of the user's own.

#[path = "support/credentials.rs"]
mod credentials;
#[path = "support/ssh_client.rs"]
mod ssh_client;
#[path = "support/ssh_server.rs"]
mod ssh_server;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use credentials::{MemoryCredentials, Step, password_of};
use projectpane_core::{
    domain::{
        Fault, FaultCode,
        remote::{
            CredentialKey, RemoteFavorite, RemotePath, SavedLogin, SavedServer, ServerAuth,
            ServerName,
        },
    },
    persistence::servers::{ServerStore, ServersChange, ServersDocument},
    platform::{
        credentials::{CredentialStore, Secret},
        ssh::launch::SshTarget,
    },
    services::remote::{
        ConnectHow::{self, Ask, Silent},
        IDLE_CLOSE, LoginNote, RemoteHub, ServerList, ServerRow, ServerState, ServerUse,
        close_after,
        logins::{LoginAnswer, Prompt, PromptKind, Refused},
    },
};
use ssh_client::{
    HELPER, SOON, careful_host, home, host, key_file, server, tester_at, time_goes_by, until,
};
use ssh_server::{Login, TestServer, TestServerOptions};
use tempfile::TempDir;
use tokio::{
    task::JoinHandle,
    time::{self, advance, timeout},
};

const MINUTE: Duration = Duration::from_secs(60);

// ------------------------------------------------------- one login for all

#[tokio::test]
async fn two_connects_share_one_login() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.store(&web(), &server, "right");

    let web = web();
    let (one, two, three) = tokio::join!(
        app.hub.connect(&web, Ask),
        app.hub.browse(&web),
        app.hub.connect(&web, Ask)
    );

    assert_eq!((one, three), (Ok(ENTERED), Ok(ENTERED)));
    assert!(two.is_ok());
    assert_eq!((server.passwords(), server.connections()), (1, 1));
    assert_eq!(app.state(&web).await, ServerState::Connected);
}

#[tokio::test]
async fn a_person_who_connects_is_asked_after_a_silent_try() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));

    let silent = app.connect(&web(), Silent);
    let person = app.connect(&web(), Ask);
    app.answer(password(None), Some(("right", false))).await;

    // The silent one could not know that there would be a person.
    let _ = ended(silent).await;
    assert_eq!(ended(person).await, Ok(ENTERED));
    assert_eq!(server.connections(), 1);
}

#[tokio::test]
async fn transfer_uses_a_second_silent_connection() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&host("web", &server));

    let web = web();
    let (one, two) = tokio::join!(app.hub.transfer(&web), app.hub.transfer(&web));

    let (one, two) = (one.unwrap(), two.unwrap());
    assert!(!one.shared && !two.shared);
    assert_eq!(server.connections(), 2);
    assert!(Arc::ptr_eq(&one.session, &two.session));
    let browse = app.hub.browse(&web).await.unwrap();
    assert!(!Arc::ptr_eq(&one.session, &browse));
    assert!(app.hub.prompts().is_empty());
}

#[tokio::test]
async fn transfer_shares_the_connection_when_a_password_is_not_saved() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.log_in(&web(), "right", false).await;

    let link = app.hub.transfer(&web()).await.unwrap();

    assert!(link.shared);
    let browse = app.hub.browse(&web()).await.unwrap();
    assert!(Arc::ptr_eq(&link.session, &browse));
    assert_eq!((server.passwords(), server.connections()), (1, 1));
}

#[tokio::test]
async fn transfer_gets_its_own_connection_with_a_saved_password() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.log_in(&web(), "right", true).await;

    let link = app.hub.transfer(&web()).await.unwrap();

    assert!(!link.shared);
    assert_eq!((server.passwords(), server.connections()), (2, 2));
}

#[tokio::test]
async fn transfer_shares_the_connection_of_a_server_that_allows_only_one() {
    for turn_down in [
        TestServer::hang_up_on_the_next_password,
        TestServer::refuse_the_next_password,
    ] {
        let (_folder, server) = server(Login::Password("right"));
        let app = App::new(&host("web", &server));
        app.log_in(&web(), "right", true).await;
        turn_down(&server);

        let link = app.hub.transfer(&web()).await.unwrap();
        assert!(link.shared);

        // It is not tried again for every file.
        assert!(app.hub.transfer(&web()).await.unwrap().shared);
        assert_eq!((server.passwords(), server.connections()), (2, 1));
        // The password was good a moment ago, so it is not to blame.
        assert!(app.row(&web()).await.saved_login);
        server.drop_connections();
        app.becomes(ServerState::Lost).await;
        assert_eq!(app.hub.connect(&web(), Silent).await, Ok(ENTERED));
        // With a new connection it is worth another try.
        assert!(!app.hub.transfer(&web()).await.unwrap().shared);
    }
}

// ----------------------------------------------------------- stored passwords

#[tokio::test]
async fn a_refused_saved_password_is_not_sent_again_until_it_changes() {
    let (_folder, server) = server(Login::Password("right"));
    let mut app = App::new(&host("web", &server));
    app.store(&web(), &server, "old");
    app.save_logins(vec![opens_with(&web(), password_of("web"))]);
    // The first time without a person, and then after a restart.
    for _ in 0..2 {
        for _ in 0..3 {
            let refused = app.hub.connect(&web(), Silent).await;
            assert_eq!(code(refused), FaultCode::LoginNeeded);
            assert_eq!(code(app.hub.transfer(&web()).await), FaultCode::LoginNeeded);
        }
        // The person hears that it is the stored one, and it is not lost when
        // they do not know the new one.
        let person = app.connect(&web(), Ask);
        app.answer(password(REFUSED), None).await;
        assert_eq!(code(ended(person).await), FaultCode::Cancelled);
        assert!(app.row(&web()).await.saved_login);
        assert_eq!(server.passwords(), 1);
        app = app.restart();
    }

    let person = app.connect(&web(), Ask);
    app.answer(password(REFUSED), Some(("right", true))).await;
    assert_eq!(ended(person).await, Ok(ENTERED));

    for _ in 0..2 {
        app = app.restart();
        let silent = app.hub.connect(&web(), Silent).await;
        assert_eq!(silent, Ok(ENTERED));
    }
}

#[tokio::test]
async fn a_password_refused_in_front_of_the_person_is_remembered() {
    for closes_the_app in [false, true] {
        let (_folder, server) = server(Login::Password("right"));
        let app = App::new(&host("web", &server));
        app.store(&web(), &server, "old");
        app.save_logins(vec![opens_with(&web(), password_of("web"))]);
        let person = app.connect(&web(), Ask);
        let prompt = app.prompt().await;
        assert_eq!(prompt.kind, password(REFUSED));
        if closes_the_app {
            app.hub.shutdown().await;
        } else {
            app.hub.answer(&prompt.id, None).unwrap();
        }
        assert_eq!(code(ended(person).await), FaultCode::Cancelled);

        let app = app.restart();

        let silent = app.hub.connect(&web(), Silent).await;
        assert_eq!(code(silent), FaultCode::LoginNeeded);
        assert_eq!(server.passwords(), 1);
    }
}

#[tokio::test]
async fn a_server_that_stops_answering_ends_the_login_after_two_minutes() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.store(&web(), &server, "right");
    app.save_logins(vec![opens_with(&web(), password_of("web"))]);
    server.leave_the_next_password_unanswered();
    let silent = app.connect(&web(), Silent);
    until(|| server.passwords() == 1).await;

    time::pause();
    advance(2 * MINUTE).await;
    time::resume();

    assert_eq!(code(ended(silent).await), FaultCode::HostUnreachable);
    // Nobody knows whether the password is right. It stays, and is only given
    // again when the person is there.
    let app = app.restart();
    assert!(app.row(&web()).await.saved_login);
    let silent = app.hub.connect(&web(), Silent).await;
    assert_eq!(code(silent), FaultCode::LoginNeeded);
    assert_eq!(app.hub.connect(&web(), Ask).await, Ok(ENTERED));
}

#[tokio::test]
async fn a_login_without_the_refused_password_does_not_clear_it() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&host("web", &server));
    app.store(&web(), &server, "old");
    let refused = SavedLogin {
        needs_person: true,
        refused: true,
        ..opens_with(&web(), password_of("web"))
    };
    app.save_logins(vec![refused.clone()]);

    // A key opens it by now, for example.
    assert_eq!(app.hub.connect(&web(), Ask).await, Ok(ENTERED));

    let wanted = SavedLogin {
        needs_person: false,
        ..refused
    };
    assert_eq!(app.document().logins, [wanted]);
    // Somebody removes it in Windows, and then there is nothing left to say.
    app.credentials.remove(&password_of("web")).unwrap();
    app.hub.disconnect(&web());
    assert_eq!(app.hub.connect(&web(), Ask).await, Ok(ENTERED));
    assert_eq!(app.document().logins, []);
}

#[tokio::test]
async fn a_server_that_hangs_up_is_not_tried_silently_after_a_restart() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.log_in(&web(), "right", true).await;
    app.hub.disconnect(&web());
    server.hang_up_on_the_next_password();
    let silent = app.hub.connect(&web(), Silent).await;
    assert_eq!(code(silent), FaultCode::RemoteDisconnected);
    assert_eq!(server.passwords(), 2);

    let app = app.restart();
    let silent = app.hub.connect(&web(), Silent).await;
    assert_eq!(code(silent), FaultCode::LoginNeeded);
    assert_eq!(server.passwords(), 2);

    // Nobody knows whether it is wrong, so the person need not type it yet.
    assert_eq!(app.hub.connect(&web(), Ask).await, Ok(ENTERED));
    app.hub.disconnect(&web());
    assert_eq!(app.hub.connect(&web(), Silent).await, Ok(ENTERED));
}

#[tokio::test]
async fn a_login_that_did_not_need_a_stored_password_does_not_lose_it() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    let passphrase = CredentialKey::key_file(r"C:\keys\id").unwrap();
    app.credentials.set(&passphrase, r"c:\keys\id", "opens it");
    app.store(&web(), &server, "right");
    let both = SavedLogin {
        credentials: vec![passphrase, password_of("web")],
        ..opens_with(&web(), password_of("web"))
    };
    app.save_logins(vec![both.clone()]);

    assert_eq!(app.hub.connect(&web(), Silent).await, Ok(ENTERED));

    assert_eq!(app.document().logins, [both]);
    app.hub.forget_login(&web()).await.unwrap();
    assert_eq!(app.credentials.len(), 0);
}

#[tokio::test]
async fn a_password_that_windows_lost_is_not_in_the_list() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.save_logins(vec![opens_with(&web(), password_of("web"))]);
    assert!(app.row(&web()).await.saved_login);

    app.log_in(&web(), "right", false).await;

    assert!(!app.row(&web()).await.saved_login);
}

#[tokio::test]
async fn a_password_that_windows_loses_during_a_login_was_as_good_as_typed() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.hub.set_tabs(vec![], vec![web()]);
    app.store(&web(), &server, "right");
    app.save_logins(vec![opens_with(&web(), password_of("web"))]);
    app.credentials.loses.store(true, Ordering::SeqCst);

    assert_eq!(app.hub.connect(&web(), Silent).await, Ok(ENTERED));

    assert_eq!(app.credentials.len(), 0);
    let [login] = &app.document().logins[..] else {
        panic!("one login");
    };
    assert!(login.needs_person && login.credentials.is_empty());
    // Another login would take the person.
    app.stays_open_for(24 * 60 * MINUTE).await;
}

#[tokio::test]
async fn a_server_that_needed_the_person_is_not_tried_silently() {
    let (_folder, server) = server(Login::PasswordThenOtp("right", "123456"));
    let app = App::new(&host("web", &server));
    let person = app.connect(&web(), Ask);
    app.answer(password(None), Some(("right", true))).await;
    let code_question = PromptKind::Other { refused: false };
    app.answer(code_question, Some(("123456", false))).await;
    assert_eq!(ended(person).await, Ok(ENTERED));
    assert_eq!(server.passwords(), 1);

    let app = app.restart();

    let silent = app.hub.connect(&web(), Silent).await;
    assert_eq!(code(silent), FaultCode::LoginNeeded);
    assert_eq!(server.passwords(), 1);
    assert!(app.row(&web()).await.saved_login);
}

#[tokio::test]
async fn a_server_that_opens_without_a_question_leaves_no_file() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&host("web", &server));
    app.hub.connect(&web(), Ask).await.unwrap();
    app.hub.transfer(&web()).await.unwrap();
    assert_eq!(fs::read_dir(app.data()).unwrap().count(), 0);
}

#[tokio::test]
async fn saved_file_never_holds_a_secret() {
    let secret = "비밀 p4ssw0rd";
    let (_folder, server) = server(Login::Password(secret));
    let app = App::new("");
    app.hub
        .save_server(saved("web", &server), false)
        .await
        .unwrap();
    app.log_in(&web(), secret, true).await;
    assert!(app.row(&web()).await.saved_login);

    let mut files = 0;
    let mut folders = vec![app.data()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            files += 1;
            let bytes = fs::read(&path).unwrap();
            for part in ["p4ssw0rd".as_bytes(), "비밀".as_bytes()] {
                let found = bytes.windows(part.len()).any(|bytes| bytes == part);
                assert!(!found, "{}", path.display());
            }
        }
    }
    assert!(files > 0);
}

#[tokio::test]
async fn removing_a_server_removes_its_saved_password() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new("");
    app.hub
        .save_server(saved("web", &server), false)
        .await
        .unwrap();
    app.save_favorites(vec![favorite("sftp://web/var"), favorite("sftp://db/var")]);
    app.log_in(&web(), "right", true).await;
    assert_eq!(app.credentials.len(), 1);

    app.hub.remove_server(&web()).await.unwrap();

    assert_eq!(app.credentials.len(), 0);
    let left = app.document();
    assert_eq!((left.servers.len(), left.logins.len()), (0, 0));
    assert_eq!(left.favorites, [favorite("sftp://db/var")]);
    until(|| server.connections() == 0).await;
    assert_eq!(code(app.hub.browse(&web()).await), FaultCode::NotFound);
    let again = app.hub.remove_server(&web()).await;
    assert_eq!(code(again), FaultCode::NotFound);
}

#[tokio::test]
async fn a_passphrase_two_servers_share_stays_until_the_last_is_removed() {
    let keys = tempfile::tempdir().unwrap();
    let file = key_file(keys.path(), "opens it");
    let (_folder, server) = server(Login::Key(file.with_extension("pub")));
    let app = App::new("");
    for name in ["web", "same"] {
        let server = with_key(&file, saved(name, &server));
        app.hub.save_server(server, false).await.unwrap();
    }
    let person = app.connect(&web(), Ask);
    let kind = app.prompt().await.kind;
    app.answer(kind, Some(("opens it", true))).await;
    assert_eq!(ended(person).await, Ok(ENTERED));
    // It is stored for the file, so the other one opens with it as well.
    let same = name("same");
    assert_eq!(app.hub.connect(&same, Ask).await, Ok(ENTERED));

    app.hub.remove_server(&web()).await.unwrap();
    assert_eq!(app.credentials.len(), 1);
    app.hub.disconnect(&same);
    assert_eq!(app.hub.connect(&same, Silent).await, Ok(ENTERED));

    app.hub.remove_server(&same).await.unwrap();
    assert_eq!(app.credentials.len(), 0);
}

#[tokio::test]
async fn a_forgotten_password_is_asked_for_again() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.log_in(&web(), "right", true).await;

    app.hub.forget_login(&web()).await.unwrap();

    assert_eq!(app.credentials.len(), 0);
    let row = app.row(&web()).await;
    assert_eq!(
        (row.state, row.saved_login),
        (ServerState::Connected, false)
    );
    // The connection stays, but there is only this one.
    assert!(app.hub.transfer(&web()).await.unwrap().shared);
    let app = app.restart();
    let silent = app.hub.connect(&web(), Silent).await;
    assert_eq!(code(silent), FaultCode::LoginNeeded);
    app.log_in(&web(), "right", false).await;
}

#[tokio::test]
async fn forgetting_a_password_ends_a_login_that_would_store_it_again() {
    let (_folder, server) = server(Login::PasswordThenOtp("right", "123456"));
    let app = App::new(&host("web", &server));
    app.store(&web(), &server, "right");
    app.save_logins(vec![SavedLogin {
        needs_person: true,
        ..opens_with(&web(), password_of("web"))
    }]);
    let person = app.connect(&web(), Ask);
    app.prompt().await;

    app.hub.forget_login(&web()).await.unwrap();

    assert_eq!(code(ended(person).await), FaultCode::Cancelled);
    assert_eq!(app.credentials.len(), 0);
    assert!(!app.row(&web()).await.saved_login);
}

#[tokio::test]
async fn a_forgotten_passphrase_is_forgotten_for_every_server_that_uses_it() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&(host("web", &server) + &host("same", &server)));
    let same = name("same");
    let passphrase = CredentialKey::key_file(r"C:\keys\id").unwrap();
    app.credentials.set(&passphrase, r"c:\keys\id", "opens it");
    let mut logins = Vec::new();
    for name in [web(), same.clone()] {
        app.store(&name, &server, "old");
        let password = CredentialKey::Server(name.clone());
        logins.push(SavedLogin {
            credentials: vec![password.clone(), passphrase.clone()],
            refused: true,
            ..opens_with(&name, password)
        });
    }
    app.save_logins(logins);

    app.hub.forget_login(&web()).await.unwrap();

    // Otherwise the next login to `web` would not ask, although it was said.
    assert_eq!(app.credentials.get(&passphrase), None);
    let nothing = SavedLogin {
        server: web(),
        credentials: vec![],
        needs_person: true,
        refused: false,
    };
    // The other one still has its own.
    let own = SavedLogin {
        needs_person: true,
        refused: true,
        ..opens_with(&same, password_of("same"))
    };
    assert_eq!(app.document().logins, [nothing, own]);
    assert_eq!(app.credentials.len(), 1);
    for name in [web(), same] {
        let silent = app.hub.connect(&name, Silent).await;
        assert_eq!(code(silent), FaultCode::LoginNeeded);
    }
}

#[tokio::test]
async fn forgetting_a_passphrase_ends_the_login_of_another_server_that_uses_it() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&(careful_host("web", &server) + &careful_host("same", &server)));
    let same = name("same");
    let passphrase = CredentialKey::key_file(r"C:\keys\id").unwrap();
    app.credentials.set(&passphrase, r"c:\keys\id", "opens it");
    app.save_logins(vec![
        opens_with(&web(), passphrase.clone()),
        opens_with(&same, passphrase),
    ]);
    let person = app.connect(&same, Ask);
    // Whether to trust the server.
    app.prompt().await;

    app.hub.forget_login(&web()).await.unwrap();

    assert_eq!(code(ended(person).await), FaultCode::Cancelled);
    assert!(app.hub.prompts().is_empty());
    assert_eq!(app.credentials.len(), 0);
    assert!(!app.row(&same).await.saved_login);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_passphrase_that_is_forgotten_during_a_login_is_not_written_down_again() {
    let keys = tempfile::tempdir().unwrap();
    let file = key_file(keys.path(), "opens it");
    let (_folder, server) = server(Login::Key(file.with_extension("pub")));
    let app = App::new("");
    let same = name("same");
    app.save_servers(vec![
        with_key(&file, saved("web", &server)),
        with_key(&file, saved("same", &server)),
    ]);
    let person = app.connect(&same, Ask);
    let kind = app.prompt().await.kind;
    app.answer(kind, Some(("opens it", true))).await;
    assert_eq!(ended(person).await, Ok(ENTERED));
    // Nothing says yet that this one opens with it as well.
    let pause = app.credentials.pause_at_the_next(Step::Read);
    let person = app.connect(&web(), Ask);
    until(|| pause.is_reached()).await;

    app.hub.forget_login(&same).await.unwrap();
    drop(pause);

    assert_eq!(ended(person).await, Ok(ENTERED));
    assert_eq!(app.credentials.len(), 0);
    assert!(!app.row(&web()).await.saved_login);
    // Another login would ask, so there is only this connection.
    assert!(app.hub.transfer(&web()).await.unwrap().shared);
    assert!(app.hub.prompts().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_that_begins_while_its_server_is_removed_ends_with_it() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new("");
    app.save_servers(vec![saved("web", &server)]);
    app.store(&web(), &server, "right");
    app.save_logins(vec![opens_with(&web(), password_of("web"))]);
    let pause = app.credentials.pause_at_the_next(Step::Remove);
    let removed = tokio::spawn({
        let hub = app.hub.clone();
        async move { hub.remove_server(&web()).await }
    });
    until(|| pause.is_reached()).await;
    // Such as a tab that is opened at this moment.
    let login = app.connect(&web(), Silent);
    until(|| server.passwords() == 1).await;
    drop(pause);

    assert_eq!(ended(removed).await, Ok(()));

    let _ = ended(login).await;
    until(|| server.connections() == 0).await;
    assert_eq!((app.credentials.len(), app.document().logins.len()), (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_server_waits_for_a_login_that_is_just_ending() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new("");
    app.save_servers(vec![saved("web", &server)]);
    let pause = app.credentials.pause_at_the_next(Step::Write);
    let person = app.connect(&web(), Ask);
    app.answer(password(None), Some(("right", true))).await;
    // The server is open, and the password is on its way into Windows.
    until(|| pause.is_reached()).await;
    let removed = tokio::spawn({
        let hub = app.hub.clone();
        async move { hub.remove_server(&web()).await }
    });
    time::sleep(Duration::from_millis(100)).await;
    drop(pause);

    assert_eq!(ended(removed).await, Ok(()));

    assert_eq!(code(ended(person).await), FaultCode::Cancelled);
    assert_eq!((app.credentials.len(), app.document().logins.len()), (0, 0));
}

#[tokio::test]
async fn a_password_that_windows_does_not_take_is_reported() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.credentials.full.store(true, Ordering::SeqCst);

    let person = app.connect(&web(), Ask);
    app.answer(password(None), Some(("right", true))).await;

    let note = ended(person).await.unwrap();
    assert!(note.not_stored);
    assert!(!app.row(&web()).await.saved_login);
    // Once is enough.
    let later = ended(app.connect(&web(), Ask)).await.unwrap();
    assert!(!later.not_stored);
}

#[tokio::test]
async fn a_password_is_not_stored_when_nothing_can_say_that_it_is() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    // So the list cannot be written, and nobody could find the password again.
    fs::write(app.data().join("servers-v1"), "").unwrap();

    let person = app.connect(&web(), Ask);
    app.answer(password(None), Some(("right", true))).await;

    let note = ended(person).await.unwrap();
    assert!(note.not_stored);
    assert_eq!(app.credentials.len(), 0);
    assert!(app.hub.transfer(&web()).await.unwrap().shared);
}

// ------------------------------------------------------------- the questions

#[tokio::test]
async fn a_question_says_who_logs_in_where() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&careful_host("web", &server));
    let person = app.connect(&web(), Ask);

    let Prompt {
        id,
        server: asks,
        address,
        kind,
        text,
    } = app.prompt().await;

    assert_eq!(asks, web());
    assert_eq!(address, format!("tester@127.0.0.1:{}", server.port));
    let host = format!("[127.0.0.1]:{}", server.port);
    let fingerprint = server.fingerprint.clone();
    let wanted = serde_json::json!({
        "id": id, "server": "web", "address": address, "text": text,
        "kind": "host_key", "host": host, "algorithm": "ED25519", "fingerprint": fingerprint
    });
    let prompt = Prompt {
        id: id.clone(),
        server: asks,
        address,
        kind,
        text,
    };
    assert_eq!(serde_json::to_value(prompt).unwrap(), wanted);
    app.hub.answer(&id, Some(typed("", false))).unwrap();
    assert_eq!(ended(person).await, Ok(ENTERED));
}

#[tokio::test]
async fn an_answer_that_ssh_would_cut_is_not_sent() {
    // It reads 1,023 bytes.
    let longest = "가".repeat(341).leak();
    let (_folder, server) = server(Login::Password(longest));
    let app = App::new(&host("web", &server));
    let person = app.connect(&web(), Ask);
    let prompt = app.prompt().await;

    let longer = typed(&format!("{longest}."), false);
    let refused = app.hub.answer(&prompt.id, Some(longer));

    assert_eq!(code(refused), FaultCode::PayloadLimit);
    assert_eq!(app.hub.prompts(), std::slice::from_ref(&prompt));
    let answer = typed(longest, false);
    app.hub.answer(&prompt.id, Some(answer)).unwrap();
    assert_eq!(ended(person).await, Ok(ENTERED));
}

#[tokio::test]
async fn questions_of_two_servers_wait_in_the_order_they_came() {
    let (_folder, one) = server(Login::Password("one"));
    let (_other_folder, two) = server(Login::Password("two"));
    let app = App::new(&(host("web", &one) + &host("db", &two)));
    let db = name("db");

    let first = app.connect(&web(), Ask);
    app.prompt().await;
    let second = app.connect(&db, Ask);
    until(|| app.hub.prompts().len() == 2).await;

    let asking: Vec<_> = app.hub.prompts().into_iter().map(|p| p.server).collect();
    assert_eq!(asking, [web(), db]);
    app.answer(password(None), Some(("one", false))).await;
    app.answer(password(None), Some(("two", false))).await;
    assert_eq!(first.await.unwrap(), Ok(ENTERED));
    assert_eq!(second.await.unwrap(), Ok(ENTERED));
}

#[tokio::test]
async fn closing_the_dialog_ends_the_login() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    let person = app.connect(&web(), Ask);
    let id = app.prompt().await.id;

    app.hub.answer(&id, None).unwrap();

    assert_eq!(code(ended(person).await), FaultCode::Cancelled);
    assert_eq!(app.state(&web()).await, ServerState::Idle);
    assert!(app.hub.prompts().is_empty());
    // Too late.
    let late = app.hub.answer(&id, Some(typed("right", false)));
    assert_eq!(code(late), FaultCode::StaleRequest);
}

#[tokio::test]
async fn a_question_that_nobody_answers_ends_the_login_after_ten_minutes() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    let person = app.connect(&web(), Ask);
    app.prompt().await;

    time::pause();
    advance(10 * MINUTE).await;
    time::resume();

    // Not as if the person had closed the dialog, and without asking again.
    assert_eq!(code(ended(person).await), FaultCode::LoginNeeded);
    assert!(app.hub.prompts().is_empty());
    let row = app.row(&web()).await;
    assert_eq!(
        (row.state, row.fault),
        (ServerState::Idle, Some(FaultCode::LoginNeeded))
    );
    app.log_in(&web(), "right", false).await;
}

#[tokio::test]
async fn disconnecting_ends_a_login_and_takes_its_question_away() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    let person = app.connect(&web(), Ask);
    app.prompt().await;

    app.hub.disconnect(&web());

    assert_eq!(code(ended(person).await), FaultCode::Cancelled);
    assert!(app.hub.prompts().is_empty());
    until(|| server.connections() == 0).await;
    // The person wanted it, so nothing connects it by itself.
    let next = app.hub.browse(&web()).await;
    assert_eq!(code(next), FaultCode::RemoteDisconnected);
    assert_eq!(app.state(&web()).await, ServerState::Idle);
}

#[tokio::test]
async fn every_change_is_told() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    let told = async || {
        let told = timeout(SOON, app.hub.changed()).await;
        told.expect("it is told");
    };
    let person = app.connect(&web(), Ask);
    told().await;
    assert_eq!(app.state(&web()).await, ServerState::Connecting);
    while app.hub.prompts().is_empty() {
        told().await;
    }
    app.answer(password(None), Some(("right", false))).await;
    told().await;
    ended(person).await.unwrap();
    while app.state(&web()).await != ServerState::Connected {
        told().await;
    }
    server.drop_connections();
    while app.state(&web()).await != ServerState::Lost {
        told().await;
    }
}

#[tokio::test]
async fn a_server_opens_at_its_first_folder() {
    let homes: [&'static [u8]; 3] = [b"/home/tester", b"/home/\xFF", b"nowhere"];
    let servers = homes.map(|home| {
        let root = tempfile::tempdir().unwrap();
        let options = TestServerOptions {
            home,
            ..TestServerOptions::new(root.path())
        };
        (TestServer::start(options), root)
    });
    let hosts = ["web", "odd", "broken"].iter().zip(&servers);
    let hosts: String = hosts.map(|(name, server)| host(name, &server.0)).collect();
    let app = App::new(&hosts);
    let wanted = SavedServer {
        start_path: "/srv/www".into(),
        ..saved("own", &servers[0].0)
    };
    app.hub.save_server(wanted, false).await.unwrap();
    let start = async |server| {
        let folder = app.hub.start_folder(&name(server)).await;
        folder.map(String::from).map_err(|fault| fault.code)
    };

    assert_eq!(start("web").await, Ok("sftp://web/home/tester".into()));
    // No path can say where these are.
    assert_eq!(start("odd").await, Ok("sftp://odd/".into()));
    assert_eq!(start("broken").await, Ok("sftp://broken/".into()));
    // Where the person wants, and that takes no connection.
    assert_eq!(start("own").await, Ok("sftp://own/srv/www".into()));
    assert_eq!(app.state(&name("own")).await, ServerState::Idle);
    assert_eq!(start("gone").await, Err(FaultCode::NotFound));
}

#[tokio::test]
async fn a_server_is_connected_again_to_find_its_first_folder() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&host("web", &server));
    app.hub.browse(&web()).await.unwrap();

    // The app has not noticed it yet.
    server.drop_connections();
    let folder = app.hub.start_folder(&web()).await;

    assert_eq!(folder.map(String::from), Ok("sftp://web/".into()));
    assert_eq!(server.visits(), 2);
}

#[tokio::test]
async fn a_server_with_windows_is_known_by_its_drives() {
    let homes: [&'static [u8]; 3] = [b"/C:/Users/tester", b"/home/tester", b"/home/\xFF"];
    let servers = homes.map(|home| {
        let root = tempfile::tempdir().unwrap();
        let options = TestServerOptions {
            home,
            ..TestServerOptions::new(root.path())
        };
        (TestServer::start(options), root)
    });
    let names = ["windows", "linux", "odd"].map(name);
    let hosts = names.iter().zip(&servers);
    let hosts = hosts.map(|(name, server)| host(&name.to_string(), &server.0));
    let app = App::new(&hosts.collect::<String>());
    let has_windows = async |server: &ServerName, path| {
        let folder = RemotePath::new(server.clone(), path).unwrap();
        app.hub.has_windows(&folder).await
    };

    for (server, wanted) in names.iter().zip([true, false, false]) {
        assert!(has_windows(server, "/c:/Users").await);
        assert!(!has_windows(server, "/c:x").await);
        // At the top it takes a connection, but it is not worth one.
        assert!(!has_windows(server, "/").await);
        assert_eq!(app.state(server).await, ServerState::Idle);
        app.hub.browse(server).await.unwrap();
        assert_eq!(has_windows(server, "/").await, wanted, "{server}");
    }
}

#[tokio::test]
async fn a_terminal_can_ask_where_a_server_is_without_a_connection() {
    let root = tempfile::tempdir().unwrap();
    let server = TestServer::start(TestServerOptions::new(root.path()));
    let app = App::new(&host("web", &server));
    let own = saved("own", &server);
    app.hub.save_server(own.clone(), false).await.unwrap();

    let target = async |server| app.hub.target(&name(server)).await;
    assert_eq!(target("web").await, Ok(SshTarget::ConfigHost(web())));
    assert_eq!(target("own").await, Ok(SshTarget::Saved(own)));
    let gone = target("gone").await.unwrap_err();
    assert_eq!(gone.code, FaultCode::NotFound);
    for server in ["web", "own"] {
        assert_eq!(app.state(&name(server)).await, ServerState::Idle);
    }
}

#[tokio::test]
async fn favorites_are_added_changed_and_removed_one_by_one() {
    let app = App::new("Host web\n");
    let shown = async || app.hub.servers().await.favorites;
    let save = async |favorite: &RemoteFavorite, replaces: Option<&RemoteFavorite>| {
        let replaces = replaces.map(|old| old.path.clone());
        let saved = app.hub.save_favorite(favorite.clone(), replaces).await;
        saved.map_err(|fault| fault.code)
    };
    let (www, logs) = (
        named("Web", "sftp://web/var/www"),
        named("로그", "sftp://web/var/log"),
    );
    // Upper and lower case are two folders on a server.
    let other = named("Web", "sftp://web/var/WWW");
    assert_eq!(shown().await, []);

    for favorite in [&www, &logs, &other] {
        assert_eq!(save(favorite, None).await, Ok(()));
    }
    let told = timeout(SOON, app.hub.changed()).await;
    assert!(told.is_ok(), "the window is told");
    assert_eq!(shown().await, [&www, &logs, &other].map(Clone::clone));

    let again = named("Again", "sftp://web/var/www");
    assert_eq!(save(&again, None).await, Err(FaultCode::DestinationExists));
    assert_eq!(
        save(&again, Some(&logs)).await,
        Err(FaultCode::DestinationExists)
    );
    let moved = named("Logs", "sftp://db/var/log");
    assert_eq!(save(&moved, Some(&logs)).await, Ok(()));
    assert_eq!(save(&again, Some(&www)).await, Ok(()));
    assert_eq!(save(&logs, Some(&logs)).await, Err(FaultCode::NotFound));
    let bad = named("  ", "sftp://web/srv");
    assert_eq!(save(&bad, None).await, Err(FaultCode::InvalidRequest));
    assert_eq!(shown().await, [&again, &moved, &other].map(Clone::clone));

    app.hub.remove_favorite(&moved.path).await.unwrap();
    // It is not there any more, and that is what was asked for.
    app.hub.remove_favorite(&moved.path).await.unwrap();
    assert_eq!(shown().await, [&again, &other].map(Clone::clone));
    assert_eq!(app.restart().hub.servers().await.favorites, [again, other]);
}

// ---------------------------------------------------- how long it stays open

#[test]
fn close_after_knows_who_still_needs_a_server() {
    for n in 0..16 {
        let used = ServerUse {
            active: n & 8 != 0,
            parked: n & 4 != 0,
            held: n & 2 != 0,
            typed: n & 1 != 0,
        };
        let stays = match (used.active, used.parked, used.held, used.typed) {
            // Its tab is on the screen, or work is going on.
            (true, _, _, _) | (_, _, true, _) => true,
            // Another login would bother the person.
            (false, true, false, true) => true,
            (false, true, false, false) | (false, false, false, _) => false,
        };
        let wanted = (!stays).then_some(Duration::from_secs(1800));
        assert_eq!(close_after(used), wanted, "{used:?}");
    }
    assert_eq!(IDLE_CLOSE, 30 * MINUTE);
}

#[tokio::test]
async fn a_server_without_tabs_closes_after_thirty_minutes() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.log_in(&web(), "right", false).await;
    app.hub.set_tabs(vec![web()], vec![]);
    app.stays_open_for(120 * MINUTE).await;

    app.hub.set_tabs(vec![], vec![]);

    app.stays_open_for(29 * MINUTE).await;
    app.closes_within(2 * MINUTE).await;
    until(|| server.connections() == 0).await;
}

#[tokio::test]
async fn a_server_only_in_another_project_closes_after_thirty_minutes() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&host("web", &server));
    app.hub.set_tabs(vec![web()], vec![]);
    app.hub.connect(&web(), Silent).await.unwrap();

    app.hub.set_tabs(vec![], vec![web()]);

    app.stays_open_for(29 * MINUTE).await;
    // The clock does not begin again when the other project is closed.
    app.hub.set_tabs(vec![], vec![]);
    app.closes_within(2 * MINUTE).await;
}

#[tokio::test]
async fn switching_back_within_thirty_minutes_keeps_the_connection() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&host("web", &server));
    let session = app.hub.browse(&web()).await.unwrap();
    app.hub.set_tabs(vec![], vec![web()]);
    app.stays_open_for(29 * MINUTE).await;

    app.hub.set_tabs(vec![web()], vec![]);

    app.stays_open_for(120 * MINUTE).await;
    let same = app.hub.browse(&web()).await.unwrap();
    assert!(Arc::ptr_eq(&session, &same));
    // The next time begins with thirty new minutes.
    app.hub.set_tabs(vec![], vec![web()]);
    app.stays_open_for(29 * MINUTE).await;
    app.closes_within(2 * MINUTE).await;
}

#[tokio::test]
async fn a_server_that_is_used_without_a_tab_stays_open() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&host("web", &server));
    app.hub.connect(&web(), Silent).await.unwrap();
    for _ in 0..3 {
        app.stays_open_for(29 * MINUTE).await;
        app.hub.browse(&web()).await.unwrap();
    }
    app.closes_within(31 * MINUTE).await;
}

#[tokio::test]
async fn coming_back_later_reconnects_without_a_prompt() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.log_in(&web(), "right", true).await;
    app.hub.set_tabs(vec![], vec![web()]);
    app.closes_within(31 * MINUTE).await;

    app.hub.set_tabs(vec![web()], vec![]);
    let session = app.hub.browse(&web()).await.unwrap();

    session.sftp.stat("/").await.unwrap();
    assert!(app.hub.prompts().is_empty());
    assert_eq!(server.passwords(), 2);
    app.stays_open_for(31 * MINUTE).await;
}

#[tokio::test]
async fn a_typed_password_keeps_a_parked_server_open() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.hub.set_tabs(vec![], vec![web()]);
    app.log_in(&web(), "right", false).await;
    app.stays_open_for(24 * 60 * MINUTE).await;

    // With a stored password it is like any other one.
    app.hub.disconnect(&web());
    app.log_in(&web(), "right", true).await;
    app.stays_open_for(29 * MINUTE).await;
    app.closes_within(2 * MINUTE).await;
}

#[tokio::test]
async fn a_parked_server_stays_open_when_its_password_is_forgotten() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.hub.set_tabs(vec![], vec![web()]);
    app.log_in(&web(), "right", true).await;

    app.hub.forget_login(&web()).await.unwrap();

    // Another login would take the person.
    app.stays_open_for(24 * 60 * MINUTE).await;
}

#[tokio::test]
async fn an_edit_or_a_transfer_keeps_a_parked_server_open() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&host("web", &server));
    app.hub.set_tabs(vec![], vec![web()]);
    app.hub.connect(&web(), Silent).await.unwrap();
    let edits = [app.hub.hold(&web()), app.hub.hold(&web())];
    app.stays_open_for(31 * MINUTE).await;
    let link = app.hub.transfer(&web()).await.unwrap();
    let [first, second] = edits;
    drop(first);
    app.stays_open_for(31 * MINUTE).await;
    drop(second);
    app.stays_open_for(31 * MINUTE).await;
    assert_eq!(server.connections(), 2);

    drop(link);

    app.stays_open_for(29 * MINUTE).await;
    app.closes_within(2 * MINUTE).await;
    until(|| server.connections() == 0).await;
}

#[tokio::test]
async fn the_connection_for_transfers_does_not_wait_for_the_tabs() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&host("web", &server));
    app.hub.set_tabs(vec![web()], vec![]);
    drop(app.hub.transfer(&web()).await.unwrap());
    assert_eq!(server.connections(), 2);

    app.stays_open_for(31 * MINUTE).await;

    until(|| server.connections() == 1).await;
}

#[tokio::test]
async fn dropped_connection_becomes_lost_and_reconnects() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&host("web", &server));
    let session = app.hub.browse(&web()).await.unwrap();

    server.drop_connections();

    app.becomes(ServerState::Lost).await;
    assert!(session.sftp.stat("/").await.is_err());
    let session = app.hub.browse(&web()).await.unwrap();
    session.sftp.stat("/").await.unwrap();
    assert_eq!(app.state(&web()).await, ServerState::Connected);
}

#[tokio::test]
async fn a_failed_reconnect_waits_for_the_person() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.log_in(&web(), "right", false).await;
    server.drop_connections();
    app.becomes(ServerState::Lost).await;

    for _ in 0..3 {
        let next = app.hub.browse(&web()).await;
        assert_eq!(code(next), FaultCode::LoginNeeded);
        let row = app.row(&web()).await;
        let wanted = (ServerState::Lost, Some(FaultCode::LoginNeeded));
        assert_eq!((row.state, row.fault), wanted);
    }
    assert!(app.hub.prompts().is_empty());

    app.log_in(&web(), "right", false).await;
    app.hub.browse(&web()).await.unwrap();
}

#[tokio::test]
async fn a_lost_connection_is_not_tried_silently_when_that_cannot_work() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.log_in(&web(), "right", false).await;
    let session = app.hub.browse(&web()).await.unwrap();

    server.drop_connections();
    app.becomes(ServerState::Lost).await;

    // The window can say so before anybody opens a folder.
    let row = app.row(&web()).await;
    assert_eq!(row.fault, Some(FaultCode::LoginNeeded));
    let next = app.hub.browse(&web()).await;
    assert_eq!(code(next), FaultCode::LoginNeeded);
    assert_eq!(server.visits(), 1);

    // The same when a folder is the first to notice.
    app.log_in(&web(), "right", false).await;
    assert_eq!(server.visits(), 2);
    let renewed = app.hub.renew(&web(), &session).await;
    assert!(renewed.is_ok(), "it was about another connection");
    let session = app.hub.browse(&web()).await.unwrap();
    while timeout(Duration::from_millis(50), app.hub.changed())
        .await
        .is_ok()
    {}
    let renewed = app.hub.renew(&web(), &session).await;
    assert_eq!(code(renewed), FaultCode::LoginNeeded);
    assert_eq!(server.visits(), 2);
    let told = timeout(SOON, app.hub.changed()).await;
    told.expect("the window can offer to log in");
}

#[tokio::test]
async fn a_server_that_is_stuck_is_connected_again_if_that_costs_nothing() {
    let (free, by_password) = (server(Login::Open), server(Login::Password("right")));
    let app = App::new(&(host("free", &free.1) + &host("typed", &by_password.1)));
    let (web, typed) = (name("free"), name("typed"));
    app.log_in(&typed, "right", false).await;
    let revive = async |server: &ServerName| {
        let session = app.hub.browse(server).await.unwrap();
        let time = time_goes_by(Duration::from_secs(5));
        tokio::join!(app.hub.revive(server, &session), time);
        assert_eq!(app.state(server).await, ServerState::Connected);
    };

    // There was something else about the one question.
    let session = app.hub.browse(&web).await.unwrap();
    app.hub.revive(&web, &session).await;
    assert_eq!(free.1.visits(), 1);

    free.1.stall();
    by_password.1.stall();
    let hold = app.hub.hold(&web);
    revive(&web).await;
    assert_eq!(free.1.visits(), 1);
    drop(hold);
    revive(&web).await;
    assert_eq!(free.1.visits(), 2);
    // Another login would ask the person.
    revive(&typed).await;
    assert_eq!(by_password.1.visits(), 1);
}

#[tokio::test]
async fn a_question_without_an_answer_ends_the_connection() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("web", &server));
    app.log_in(&web(), "right", false).await;
    server.stall();
    let ask = async || {
        let (web, time) = (web(), time_goes_by(Duration::from_secs(60)));
        let (folder, ()) = tokio::join!(app.hub.start_folder(&web), time);
        assert_eq!(code(folder), FaultCode::Timeout);
    };

    // Not while something else goes on there.
    let hold = app.hub.hold(&web());
    ask().await;
    assert_eq!(app.state(&web()).await, ServerState::Connected);
    drop(hold);
    ask().await;

    let row = app.row(&web()).await;
    let wanted = (ServerState::Lost, Some(FaultCode::LoginNeeded));
    assert_eq!((row.state, row.fault), wanted);
}

#[tokio::test]
async fn a_server_that_cannot_be_reached_is_not_tried_by_itself() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&host("web", &server));
    drop(server);
    let first = app.hub.browse(&web()).await;
    assert_eq!(code(first), FaultCode::HostUnreachable);
    let row = app.row(&web()).await;
    let wanted = (ServerState::Idle, Some(FaultCode::HostUnreachable));
    assert_eq!((row.state, row.fault), wanted);

    // Nothing is listening, which takes ssh.exe two seconds to find out.
    let again = timeout(Duration::from_millis(100), app.hub.browse(&web())).await;

    assert_eq!(code(again.unwrap()), FaultCode::HostUnreachable);
}

#[tokio::test]
async fn after_the_shutdown_nothing_runs_or_starts() {
    let (_folder, open) = server(Login::Open);
    let (_other_folder, asking) = server(Login::Password("right"));
    let app = App::new(&(host("web", &open) + &host("db", &asking)));
    let link = app.hub.transfer(&web()).await.unwrap();
    let person = app.connect(&name("db"), Ask);
    app.prompt().await;

    timeout(SOON, app.hub.shutdown()).await.expect("it ends");

    assert_eq!(code(ended(person).await), FaultCode::Cancelled);
    assert!(app.hub.prompts().is_empty());
    until(|| open.connections() + asking.connections() == 0).await;
    assert!(link.session.sftp.stat("/").await.is_err());
    let next = app.hub.connect(&web(), Ask).await;
    assert_eq!(code(next), FaultCode::WorkerUnavailable);
}

// --------------------------------------------------------- the list of servers

#[tokio::test]
async fn the_list_has_saved_servers_and_those_of_the_config() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&(host("db", &server) + &host("web", &server)));
    // Kept over the one of the config, if both have come to exist.
    app.save_servers(vec![saved("extra", &server), saved("web", &server)]);

    let list = app.hub.servers().await;

    assert_eq!(list.fault, None);
    let rows: Vec<_> = list
        .servers
        .iter()
        .map(|row| (row.name.as_str(), row.saved.is_some(), row.state))
        .collect();
    let idle = ServerState::Idle;
    assert_eq!(
        rows,
        [
            ("extra", true, idle),
            ("web", true, idle),
            ("db", false, idle)
        ]
    );
    let row = serde_json::to_value(&list.servers[2]).unwrap();
    let wanted = serde_json::json!({
        "name": "db", "saved": null, "state": "idle", "fault": null, "savedLogin": false
    });
    assert_eq!(row, wanted);
}

#[tokio::test]
async fn a_damaged_list_leaves_the_servers_of_the_config() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&host("web", &server));
    app.save_servers(vec![saved("extra", &server)]);
    let file = app.data().join(r"servers-v1\servers.json");
    fs::write(&file, "{").unwrap();

    let list = app.hub.servers().await;

    assert_eq!(list.fault, Some(FaultCode::InvalidState));
    let names: Vec<_> = list.servers.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["web"]);
    app.hub.browse(&web()).await.unwrap();
    let extra = app.hub.browse(&name("extra")).await;
    assert_eq!(code(extra), FaultCode::InvalidState);
    let more = app.hub.save_server(saved("more", &server), false).await;
    assert_eq!(code(more), FaultCode::InvalidState);
    assert_eq!(fs::read_to_string(file).unwrap(), "{");
}

#[tokio::test]
async fn a_name_is_added_once() {
    let (_folder, server) = server(Login::Open);
    let app = App::new(&host("web", &server));
    app.hub
        .save_server(saved("db", &server), false)
        .await
        .unwrap();
    for name in ["db", "DB", "web", "Web"] {
        let again = app.hub.save_server(saved(name, &server), false).await;
        assert_eq!(code(again), FaultCode::DestinationExists, "{name}");
    }
    let unknown = app.hub.save_server(saved("other", &server), true).await;
    assert_eq!(code(unknown), FaultCode::NotFound);
    let wrong = SavedServer {
        port: 0,
        ..saved("other", &server)
    };
    let wrong = app.hub.save_server(wrong, false).await;
    assert_eq!(code(wrong), FaultCode::InvalidRequest);
    assert_eq!(app.document().servers.len(), 1);
}

#[tokio::test]
async fn a_changed_address_begins_anew() {
    let (_folder, old) = server(Login::Password("right"));
    let (_other_folder, new) = server(Login::Password("right"));
    let app = App::new("");
    app.hub
        .save_server(saved("web", &old), false)
        .await
        .unwrap();
    app.log_in(&web(), "right", true).await;

    // Another first folder changes nothing about the connection.
    let start = SavedServer {
        start_path: "/var/www".into(),
        ..saved("web", &old)
    };
    app.hub.save_server(start.clone(), true).await.unwrap();
    let row = app.row(&web()).await;
    assert_eq!(
        (row.saved, row.state),
        (Some(start), ServerState::Connected)
    );
    assert_eq!(app.credentials.len(), 1);

    app.hub.save_server(saved("web", &new), true).await.unwrap();

    assert_eq!(app.state(&web()).await, ServerState::Idle);
    assert_eq!((app.credentials.len(), app.document().logins.len()), (0, 0));
    until(|| old.connections() == 0).await;
    app.log_in(&web(), "right", false).await;
    assert_eq!(new.connections(), 1);
}

// ---------------------------------------------- trying a server before adding

#[tokio::test]
async fn a_tried_server_is_kept_when_it_is_added() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new("");
    let trial = app.try_server(saved("web", &server));
    app.answer(password(None), Some(("right", true))).await;
    assert_eq!(ended(trial).await, Ok(ENTERED));
    assert!(app.hub.servers().await.servers.is_empty());

    // The first folder does not matter for the login.
    let added = SavedServer {
        start_path: "/var".into(),
        ..saved("web", &server)
    };
    app.hub.save_server(added, false).await.unwrap();
    app.hub.end_trial().await.unwrap();

    let row = app.row(&web()).await;
    assert_eq!((row.state, row.saved_login), (ServerState::Connected, true));
    app.hub.browse(&web()).await.unwrap();
    assert_eq!((server.passwords(), app.credentials.len()), (1, 1));
}

#[tokio::test]
async fn a_tried_server_keeps_its_password_when_it_is_added_with_another_name() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new("");
    let trial = app.try_server(saved("web", &server));
    app.answer(password(None), Some(("right", true))).await;
    assert_eq!(ended(trial).await, Ok(ENTERED));

    app.hub
        .save_server(saved("shop", &server), false)
        .await
        .unwrap();
    app.hub.end_trial().await.unwrap();

    let shop = name("shop");
    assert!(app.row(&shop).await.saved_login);
    let kept = app.credentials.get(&password_of("shop"));
    assert_eq!(kept, Some((tester_at(&server), "right".into())));
    assert_eq!(app.credentials.len(), 1);
    assert_eq!(
        app.document().logins,
        [opens_with(&shop, password_of("shop"))]
    );
    assert_eq!(app.hub.connect(&shop, Silent).await, Ok(ENTERED));
    until(|| server.connections() == 1).await;
}

#[tokio::test]
async fn a_new_server_is_not_blamed_for_the_one_that_had_its_name() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new("");
    let shop = name("shop");
    app.save_servers(vec![saved("shop", &server)]);
    app.store(&shop, &server, "old");
    app.save_logins(vec![opens_with(&shop, password_of("shop"))]);
    let refused = app.hub.connect(&shop, Silent).await;
    assert_eq!(code(refused), FaultCode::LoginNeeded);
    app.hub.remove_server(&shop).await.unwrap();
    let trial = app.try_server(saved("web", &server));
    app.answer(password(None), Some(("right", true))).await;
    assert_eq!(ended(trial).await, Ok(ENTERED));

    app.hub
        .save_server(saved("shop", &server), false)
        .await
        .unwrap();

    assert_eq!(app.hub.connect(&shop, Silent).await, Ok(ENTERED));
}

#[tokio::test]
async fn a_tried_password_that_cannot_get_the_new_name_is_not_left_behind() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new("");
    let trial = app.try_server(saved("web", &server));
    app.answer(password(None), Some(("right", true))).await;
    assert_eq!(ended(trial).await, Ok(ENTERED));
    app.credentials.full.store(true, Ordering::SeqCst);

    app.hub
        .save_server(saved("shop", &server), false)
        .await
        .unwrap();

    assert_eq!((app.credentials.len(), app.document().logins.len()), (0, 0));
    app.log_in(&name("shop"), "right", false).await;
}

#[tokio::test]
async fn a_tried_server_that_is_not_added_leaves_nothing() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new("");
    let trial = app.try_server(saved("web", &server));
    app.answer(password(None), Some(("right", true))).await;
    assert_eq!(ended(trial).await, Ok(ENTERED));
    assert_eq!(app.credentials.len(), 1);

    app.hub.end_trial().await.unwrap();

    until(|| server.connections() == 0).await;
    assert_eq!((app.credentials.len(), app.document().logins.len()), (0, 0));
    assert_eq!(code(app.hub.browse(&web()).await), FaultCode::NotFound);
}

#[tokio::test]
async fn closing_the_app_leaves_nothing_of_a_tried_server() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("db", &server));
    let db = name("db");
    app.log_in(&db, "right", true).await;
    let trial = app.try_server(saved("web", &server));
    app.answer(password(None), Some(("right", true))).await;
    assert_eq!(ended(trial).await, Ok(ENTERED));
    assert_eq!(app.credentials.len(), 2);

    app.hub.shutdown().await;

    assert_eq!(app.document().logins, [opens_with(&db, password_of("db"))]);
    assert_eq!(app.credentials.len(), 1);
}

#[tokio::test]
async fn another_server_than_the_tried_one_begins_anew() {
    let (_folder, tried) = server(Login::Password("right"));
    let (_other_folder, added) = server(Login::Password("right"));
    let app = App::new("");
    let trial = app.try_server(saved("web", &tried));
    app.answer(password(None), Some(("right", true))).await;
    ended(trial).await.unwrap();

    app.hub
        .save_server(saved("web", &added), false)
        .await
        .unwrap();

    let row = app.row(&web()).await;
    assert_eq!((row.state, row.saved_login), (ServerState::Idle, false));
    assert_eq!(app.credentials.len(), 0);
    until(|| tried.connections() == 0).await;
}

#[tokio::test]
async fn a_new_server_does_not_get_what_was_known_under_its_name() {
    let (_folder, server) = server(Login::Password("right"));
    // Such as when the app ended while a server was tried.
    for is_known in [true, false] {
        let app = App::new("");
        app.store(&web(), &server, "right");
        if is_known {
            app.save_logins(vec![opens_with(&web(), password_of("web"))]);
        }

        app.hub
            .save_server(saved("web", &server), false)
            .await
            .unwrap();

        assert!(!app.row(&web()).await.saved_login);
        assert_eq!((app.credentials.len(), app.document().logins.len()), (0, 0));
    }
}

#[tokio::test]
async fn closing_the_dialog_for_a_new_server_ends_the_trial() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new(&host("db", &server));
    let trial = app.try_server(saved("web", &server));
    app.prompt().await;

    app.hub.end_trial().await.unwrap();

    assert_eq!(code(ended(trial).await), FaultCode::Cancelled);
    assert!(app.hub.prompts().is_empty());
    // A server that is there already cannot be tried under its name.
    let known = app.try_server(saved("db", &server)).await.unwrap();
    assert_eq!(code(known), FaultCode::DestinationExists);
}

#[tokio::test]
async fn a_trial_that_is_ended_at_once_never_logs_in() {
    let (_folder, server) = server(Login::Password("right"));
    let app = App::new("");
    let trial = app.try_server(saved("web", &server));
    // It looks for the name in the list now.
    tokio::task::yield_now().await;

    app.hub.end_trial().await.unwrap();

    assert_eq!(code(ended(trial).await), FaultCode::Cancelled);
    assert_eq!(server.connections(), 0);
}

// ---------------------------------------------------------- for the window

/// `remote-ipc.test.ts` reads the same file.
#[test]
fn the_window_reads_what_it_gets() {
    let replies = include_str!("../../tests/fixtures/remote-replies.json");
    let replies: serde_json::Value = serde_json::from_str(replies).unwrap();
    let saved = |name, host: &str, auth| SavedServer {
        name: self::name(name),
        host: host.into(),
        port: 22,
        user: "deploy".into(),
        start_path: String::new(),
        auth,
    };
    let row = |name, saved, state| ServerRow {
        name: self::name(name),
        saved,
        state,
        fault: None,
        saved_login: false,
    };
    let key = r"C:\keys\id";
    let with_all = SavedServer {
        port: 2222,
        start_path: "/var/www".into(),
        ..saved(
            "by-key-file",
            "web.example.com",
            ServerAuth::KeyFile { path: key.into() },
        )
    };
    let by_password = saved("by-password", "192.0.2.10", ServerAuth::Password);
    let by_agent = saved("by-agent", "2001:db8::1", ServerAuth::Auto);
    let list = ServerList {
        servers: vec![
            ServerRow {
                fault: Some(FaultCode::HostUnreachable),
                saved_login: true,
                ..row("by-key-file", Some(with_all), ServerState::Lost)
            },
            row("by-password", Some(by_password), ServerState::Connecting),
            row("by-agent", Some(by_agent), ServerState::Connected),
            row("from-config", None, ServerState::Idle),
        ],
        favorites: vec![named("Web", "sftp://by-key-file/var/www")],
        fault: Some(FaultCode::InvalidState),
    };
    assert_eq!(serde_json::to_value(&list).unwrap(), replies["list"]);
    // And the other way round, as the window saves a server.
    for (row, reply) in list
        .servers
        .iter()
        .zip(replies["list"]["servers"].as_array().unwrap())
    {
        let sent: Option<SavedServer> = serde_json::from_value(reply["saved"].clone()).unwrap();
        assert_eq!(sent, row.saved);
    }

    let note = LoginNote { not_stored: true };
    assert_eq!(serde_json::to_value(note).unwrap(), replies["note"]);

    let prompt = |id: &str, text: &str, kind| Prompt {
        id: id.into(),
        server: name("test-server"),
        address: "deploy@web.example.com".into(),
        kind,
        text: text.into(),
    };
    let new_key = PromptKind::HostKey {
        host: "web.example.com".into(),
        algorithm: "ED25519".into(),
        fingerprint: "SHA256:example".into(),
    };
    let passphrase = PromptKind::Passphrase {
        file: key.into(),
        refused: None,
    };
    let prompts = [
        prompt("1", "Are you sure?", new_key),
        prompt("2", "Password: ", password(REFUSED)),
        prompt("3", "Enter passphrase: ", passphrase),
        prompt("4", "Code: ", PromptKind::Other { refused: false }),
    ];
    assert_eq!(serde_json::to_value(prompts).unwrap(), replies["prompts"]);

    for (text, how) in [("silent", Silent), ("ask", Ask)] {
        assert_eq!(
            serde_json::from_value::<ConnectHow>(text.into()).unwrap(),
            how
        );
    }
}

// ------------------------------------------------------------------ helpers

const ENTERED: LoginNote = LoginNote { not_stored: false };
/// What was stored did not work.
const REFUSED: Option<Refused> = Some(Refused {
    stored: true,
    save: true,
});

/// Waits for a login that has to come to its end.
async fn ended<T>(login: JoinHandle<T>) -> T {
    timeout(SOON, login).await.expect("it ends soon").unwrap()
}

/// The hub as the app has it, with a home, data and stored passwords of its own.
struct App {
    hub: RemoteHub,
    home: TempDir,
    data: TempDir,
    credentials: Arc<MemoryCredentials>,
}

impl App {
    fn new(hosts: &str) -> Self {
        let data = tempfile::tempdir().unwrap();
        Self::open(home(hosts), data, Arc::default())
    }

    fn open(home: TempDir, data: TempDir, credentials: Arc<MemoryCredentials>) -> Self {
        let ssh = {
            let home = home.path().to_owned();
            move || Ok(ssh_client::client(&home, HELPER.into()))
        };
        Self {
            hub: RemoteHub::new(
                ssh,
                home.path().to_owned(),
                ServerStore::open(data.path()),
                credentials.clone(),
            ),
            home,
            data,
            credentials,
        }
    }

    /// The app is closed and started again.
    fn restart(self) -> Self {
        Self::open(self.home, self.data, self.credentials)
    }

    fn data(&self) -> PathBuf {
        self.data.path().to_owned()
    }

    /// Only the password. Nothing says yet that it is there.
    fn store(&self, name: &ServerName, server: &TestServer, secret: &str) {
        let key = password_of(name.as_str());
        self.credentials.set(&key, &tester_at(server), secret);
    }

    fn connect(
        &self,
        server: &ServerName,
        how: ConnectHow,
    ) -> JoinHandle<Result<LoginNote, Fault>> {
        let (hub, server) = (self.hub.clone(), server.clone());
        tokio::spawn(async move { hub.connect(&server, how).await })
    }

    fn try_server(&self, server: SavedServer) -> JoinHandle<Result<LoginNote, Fault>> {
        let hub = self.hub.clone();
        tokio::spawn(async move { hub.try_server(server).await })
    }

    /// The question that is shown now.
    async fn prompt(&self) -> Prompt {
        until(|| !self.hub.prompts().is_empty()).await;
        self.hub.prompts().remove(0)
    }

    async fn answer(&self, wanted: PromptKind, says: Option<(&str, bool)>) {
        let prompt = self.prompt().await;
        assert_eq!(prompt.kind, wanted);
        let answer = says.map(|(secret, save)| typed(secret, save));
        self.hub.answer(&prompt.id, answer).unwrap();
    }

    async fn log_in(&self, server: &ServerName, secret: &str, save: bool) {
        let person = self.connect(server, Ask);
        self.answer(password(None), Some((secret, save))).await;
        assert_eq!(ended(person).await, Ok(ENTERED));
    }

    async fn row(&self, server: &ServerName) -> ServerRow {
        let list = self.hub.servers().await;
        let mut rows = list.servers.into_iter();
        rows.find(|row| &row.name == server).expect("in the list")
    }

    async fn state(&self, server: &ServerName) -> ServerState {
        self.row(server).await.state
    }

    async fn becomes(&self, state: ServerState) {
        let wait = async {
            while self.state(&web()).await != state {
                time::sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(SOON, wait).await.expect("it happens soon");
    }

    /// Lets the time go by. Everything outside the app does not notice.
    async fn stays_open_for(&self, time: Duration) {
        time::pause();
        advance(time).await;
        time::resume();
        assert_eq!(self.state(&web()).await, ServerState::Connected);
    }

    async fn closes_within(&self, time: Duration) {
        time::pause();
        advance(time).await;
        time::resume();
        self.becomes(ServerState::Idle).await;
        assert_eq!(self.row(&web()).await.fault, None);
    }

    fn document(&self) -> ServersDocument {
        ServerStore::open(self.data.path()).load().unwrap()
    }

    fn save(&self, change: impl FnOnce(&mut ServersChange)) {
        let now = self.document();
        let mut next = ServersChange {
            servers: now.servers,
            favorites: now.favorites,
            logins: now.logins,
        };
        change(&mut next);
        let store = ServerStore::open(self.data.path());
        store.save(now.revision, next).unwrap();
    }

    fn save_servers(&self, servers: Vec<SavedServer>) {
        self.save(|next| next.servers = servers);
    }

    fn save_logins(&self, logins: Vec<SavedLogin>) {
        self.save(|next| next.logins = logins);
    }

    fn save_favorites(&self, favorites: Vec<RemoteFavorite>) {
        self.save(|next| next.favorites = favorites);
    }
}

fn name(text: &str) -> ServerName {
    ServerName::parse(text).unwrap()
}

fn web() -> ServerName {
    name("web")
}

fn saved(name: &str, server: &TestServer) -> SavedServer {
    SavedServer {
        name: self::name(name),
        host: "127.0.0.1".into(),
        port: server.port,
        user: "tester".into(),
        start_path: String::new(),
        auth: ServerAuth::Auto,
    }
}

fn with_key(file: &Path, server: SavedServer) -> SavedServer {
    let path = file.to_str().unwrap().to_owned();
    SavedServer {
        auth: ServerAuth::KeyFile { path },
        ..server
    }
}

/// What is known about a server that opens with this.
fn opens_with(server: &ServerName, key: CredentialKey) -> SavedLogin {
    SavedLogin {
        server: server.clone(),
        credentials: vec![key],
        needs_person: false,
        refused: false,
    }
}

fn favorite(path: &str) -> RemoteFavorite {
    named("폴더", path)
}

fn named(name: &str, path: &str) -> RemoteFavorite {
    RemoteFavorite {
        name: name.into(),
        path: RemotePath::parse(path).unwrap().unwrap(),
    }
}

fn password(refused: Option<Refused>) -> PromptKind {
    PromptKind::Password { refused }
}

fn typed(secret: &str, save: bool) -> LoginAnswer {
    LoginAnswer {
        secret: Secret::new(secret),
        save,
    }
}

fn code<T>(result: Result<T, Fault>) -> FaultCode {
    result.err().expect("a fault").code
}
