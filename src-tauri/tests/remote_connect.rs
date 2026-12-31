#![cfg(windows)]
//! Logs in to real SSH servers the way the app does, with the ssh.exe that
//! comes with Windows. Nothing of the user's own takes part: no ~/.ssh, no
//! agent and no stored password.

#[path = "support/credentials.rs"]
mod credentials;
#[path = "support/ssh_client.rs"]
mod ssh_client;
#[path = "support/ssh_server.rs"]
mod ssh_server;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use credentials::{MemoryCredentials, password_of};
use projectpane_core::{
    domain::{
        FaultCode,
        remote::{CredentialKey, SavedServer, ServerAuth, ServerName},
    },
    platform::{
        credentials::Secret,
        ssh::launch::{LoginMode, SshClient, SshTarget},
    },
    services::remote::logins::{
        Connection, Failure, LoginAnswer, LoginPrompt, LoginRecord, Logins, PromptKind,
        PromptSender, Refused,
    },
};
use russh::keys::ssh_key::{LineEnding, PrivateKey, private, public};
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use ssh_client::{
    HELPER, SOON, careful_host, home, host, key_file, keygen, run, server, tester_at, until,
};
use ssh_server::{Login, TestServer, TestServerOptions, new_key};
use tempfile::TempDir;
use tokio::{sync::mpsc, time::timeout};

const SILENT: LoginMode = LoginMode::Silent { saved: false };
const WITH_SAVED: LoginMode = LoginMode::Silent { saved: true };

/// The answer that did not work: what was stored, or what the person typed.
const STORED: Option<Refused> = Some(Refused {
    stored: true,
    save: true,
});
const TYPED: Option<Refused> = Some(Refused {
    stored: false,
    save: false,
});
const TYPED_TO_SAVE: Option<Refused> = Some(Refused {
    stored: false,
    save: true,
});

// ---------------------------------------------------------------- questions

#[tokio::test]
async fn password_goes_through_the_prompt() {
    let password = r#"비밀 p"w'%PATH%^&"#;
    let (_folder, server) = server(Login::Password(password));
    let mut client = Client::new(&host("web", &server));

    let (connection, asked) = client
        .log_in(&web(), LoginMode::Ask, [Type(password)])
        .await;

    let connection = connection.unwrap();
    assert_eq!(asked, [password_question(None)]);
    connection.session.sftp.stat("/").await.unwrap();
    assert_eq!(connection.login, typed());
    assert_eq!(server.passwords(), 1);
    assert_eq!(client.credentials.len(), 0);
}

#[tokio::test]
async fn wrong_password_asks_again() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));

    let says = [Type("wrong"), Type("right")];
    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, says).await;

    assert!(connection.is_ok());
    assert_eq!(asked, [password_question(None), password_question(TYPED)]);
    assert_eq!(server.passwords(), 2);
}

#[tokio::test]
async fn password_then_otp_asks_twice_with_the_servers_text() {
    let (_folder, server) = server(Login::PasswordThenOtp("right", "123456"));
    let mut client = Client::new(&host("web", &server));

    let says = [Type("right"), Type("123456")];
    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, says).await;

    assert_eq!(asked, [password_question(None), code_question(false)]);
    assert_eq!(connection.unwrap().login, typed());
}

#[tokio::test]
async fn silent_login_reports_login_needed() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));
    // Nothing is stored for the second one either.
    for mode in [SILENT, WITH_SAVED] {
        let (connection, _) = client.log_in(&web(), mode, []).await;
        assert_eq!(code(connection), FaultCode::LoginNeeded);
    }
    assert_eq!(server.passwords(), 0);
}

#[tokio::test]
async fn cancel_ends_ssh_at_once() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));

    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, [Cancel]).await;

    let start = Instant::now();
    assert_eq!(code(connection), FaultCode::Cancelled);
    assert_eq!(asked, [password_question(None)]);
    until(|| server.connections() == 0).await;
    let took = start.elapsed();
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert_eq!(server.passwords(), 0);
}

#[tokio::test]
async fn a_login_nobody_waits_for_ends_ssh() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));
    let web = web();
    let login = client
        .logins
        .connect(&client.ssh, &web, LoginMode::Ask, &client.prompts);
    let prompt = tokio::select! {
        _ = login => panic!("it is not asked"),
        prompt = client.asked.recv() => prompt.unwrap(),
    };
    until(|| server.connections() == 0).await;
    assert!(prompt.answer.is_closed());
    assert_eq!(server.passwords(), 0);
}

#[tokio::test]
async fn the_prompt_works_from_a_korean_folder() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));
    let folder = client.own.path().join("한글 폴더 é");
    let helper = folder.join(Path::new(HELPER).file_name().unwrap());
    fs::create_dir(&folder).unwrap();
    fs::copy(HELPER, &helper).unwrap();
    client.ssh = ssh_client::client(client.own.path(), helper);

    let (connection, _) = client.log_in(&web(), LoginMode::Ask, [Type("right")]).await;

    assert!(connection.is_ok());
}

#[test]
fn the_helper_says_nothing_when_nothing_is_asked() {
    let ask = |more: &[(&str, &str)]| {
        Command::new(HELPER)
            .arg("Confirm user presence for key")
            .env(
                "PROJECTPANE_ASKPASS_PIPE",
                r"\\.\pipe\projectpane-no-such-pipe",
            )
            .envs(more.iter().copied())
            .output()
            .unwrap()
    };
    // A security key waits for a touch, and Windows shows a window for that.
    let touch = ask(&[("SSH_ASKPASS_PROMPT", "none")]);
    assert_eq!((touch.status.code(), touch.stdout.len()), (Some(0), 0));
    // The app is gone.
    let question = ask(&[]);
    assert_eq!(
        (question.status.code(), question.stdout.len()),
        (Some(1), 0)
    );
}

// ---------------------------------------------------------------- host keys

#[tokio::test]
async fn first_host_shows_its_fingerprint() {
    let (_folder, server) = server(Login::Open);
    let mut client = Client::new(&careful_host("web", &server));

    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, [Type("")]).await;

    assert!(connection.is_ok());
    let [(kind, text)] = &asked[..] else {
        panic!("not one question: {asked:?}");
    };
    let wanted = PromptKind::HostKey {
        host: format!("[127.0.0.1]:{}", server.port),
        algorithm: "ED25519".into(),
        fingerprint: server.fingerprint.clone(),
    };
    assert_eq!(kind, &wanted);
    assert!(text.starts_with("The authenticity of host "), "{text}");
    // ssh.exe wrote it down.
    let (connection, _) = client.log_in(&web(), SILENT, []).await;
    assert_eq!(connection.unwrap().login, LoginRecord::default());
}

#[tokio::test]
async fn an_unknown_host_key_is_never_accepted_silently() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&careful_host("web", &server));
    client.store(&server, "right");
    for mode in [SILENT, WITH_SAVED] {
        let (connection, _) = client.log_in(&web(), mode, []).await;
        assert_eq!(code(connection), FaultCode::LoginNeeded);
    }
    let (connection, _) = client.log_in(&web(), LoginMode::Ask, [Cancel]).await;
    assert_eq!(code(connection), FaultCode::Cancelled);
    assert_eq!(server.passwords(), 0);
}

#[tokio::test]
async fn changed_host_key_is_refused_without_a_prompt() {
    let (_folder, server) = server(Login::Open);
    let mut client = Client::new(&host("web", &server));
    client.log_in(&web(), SILENT, []).await.0.unwrap();

    server.rotate_host_key();

    for mode in [SILENT, WITH_SAVED, LoginMode::Ask] {
        let (connection, _) = client.log_in(&web(), mode, []).await;
        assert_eq!(code(connection), FaultCode::HostKeyChanged);
    }
}

#[tokio::test]
async fn a_changed_host_key_gets_no_password() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));
    // Learns the key without giving the password.
    let (connection, _) = client.log_in(&web(), SILENT, []).await;
    assert_eq!(code(connection), FaultCode::LoginNeeded);
    client.store(&server, "right");

    server.rotate_host_key();

    for mode in [WITH_SAVED, LoginMode::Ask] {
        let (connection, _) = client.log_in(&web(), mode, []).await;
        assert_eq!(code(connection), FaultCode::HostKeyChanged);
    }
    assert_eq!(server.passwords(), 0);
}

// ---------------------------------------------------------- stored passwords

#[tokio::test]
async fn a_saved_password_logs_in_without_a_prompt() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));
    client.store(&server, "right");
    for mode in [WITH_SAVED, LoginMode::Ask] {
        let (connection, _) = client.log_in(&web(), mode, []).await;
        assert_eq!(connection.unwrap().login, stored(password_of("web")));
    }
    assert_eq!(server.passwords(), 2);
}

#[tokio::test]
async fn a_refused_saved_password_is_sent_once() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));
    client.store(&server, "old");

    let (connection, _) = client.log_in(&web(), WITH_SAVED, []).await;

    assert_eq!(failure(connection), (FaultCode::LoginNeeded, true));
    assert!(client.is_refused());
    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, [Type("right")]).await;
    assert_eq!(asked, [password_question(STORED)]);
    assert_eq!(connection.unwrap().login, typed());
    assert_eq!(server.passwords(), 2);
    // The old one is of no use any more, and this one was not to be stored.
    assert_eq!(client.credentials.len(), 0);
    assert!(!client.is_refused());
}

#[tokio::test]
async fn a_refused_saved_password_stays_until_another_one_works() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));
    client.store(&server, "old");
    let old = client.credentials.get(&password_of("web"));

    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, [Cancel]).await;

    assert_eq!(asked, [password_question(STORED)]);
    assert_eq!(failure(connection), (FaultCode::Cancelled, true));
    assert_eq!(client.credentials.get(&password_of("web")), old);
    // Nor do wrong ones of the person change anything.
    let says = [Save("wrong"), Type("wrong"), Cancel];
    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, says).await;
    let wanted = [STORED, TYPED_TO_SAVE, TYPED];
    assert_eq!(asked, wanted.map(password_question));
    assert_eq!(failure(connection), (FaultCode::Cancelled, true));
    assert_eq!(client.credentials.get(&password_of("web")), old);
    assert!(client.is_refused());
    assert_eq!(server.passwords(), 3);
}

#[tokio::test]
async fn a_wrong_code_is_not_held_against_the_saved_password() {
    let (_folder, server) = server(Login::InteractiveWithOtp("right", "123456"));
    let mut client = Client::new(&host("web", &server));
    client.store(&server, "right");

    let says = [Type("000000"), Type("right"), Type("123456")];
    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, says).await;

    // It begins all over without saying which of the two was wrong.
    let password = PromptKind::Password { refused: STORED };
    let password = (password, "(tester@127.0.0.1) Password: ".into());
    assert_eq!(asked, [code_question(false), password, code_question(true)]);
    let wanted = LoginRecord {
        credentials: vec![password_of("web")],
        ..typed()
    };
    assert_eq!(connection.unwrap().login, wanted);
    let says = [Type("123456")];
    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, says).await;
    assert_eq!(asked, [code_question(false)]);
    assert!(connection.is_ok());

    // Nor when the person gives up.
    let says = [Type("000000"), Cancel];
    let (connection, _) = client.log_in(&web(), LoginMode::Ask, says).await;
    assert_eq!(failure(connection), (FaultCode::Cancelled, false));
    let says = [Type("123456")];
    let (connection, _) = client.log_in(&web(), LoginMode::Ask, says).await;
    assert!(connection.is_ok());
    assert_eq!(client.credentials.len(), 1);
}

#[tokio::test]
async fn a_refused_saved_password_is_replaced_by_the_one_that_works() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));
    client.store(&server, "old");

    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, [Save("right")]).await;

    assert_eq!(asked, [password_question(STORED)]);
    assert_eq!(connection.unwrap().login, stored_now(password_of("web")));
    assert_eq!(server.passwords(), 2);
    let (connection, _) = client.log_in(&web(), WITH_SAVED, []).await;
    assert!(connection.is_ok());
}

#[tokio::test]
async fn a_server_that_hangs_up_on_a_saved_password_asks_the_next_time() {
    let (_folder, server) = server(Login::Password("right"));
    for mode in [WITH_SAVED, LoginMode::Ask] {
        let mut client = Client::new(&host("web", &server));
        client.store(&server, "right");
        server.hang_up_on_the_next_password();
        let (connection, _) = client.log_in(&web(), mode, []).await;
        assert_eq!(failure(connection), (FaultCode::RemoteDisconnected, true));
        assert!(!client.is_refused());

        let (connection, asked) = client.log_in(&web(), LoginMode::Ask, [Type("right")]).await;

        assert_eq!(asked, [password_question(STORED)]);
        // It was the right one after all, so it stays.
        assert_eq!(connection.unwrap().login, stored(password_of("web")));
        assert_eq!(client.credentials.len(), 1);
    }
}

#[tokio::test]
async fn a_saved_password_outlasts_every_failed_login() {
    let (_folder, server) = server(Login::InteractiveWithOtp("right", "123456"));
    let away = {
        let (_folder, closed) = self::server(Login::Open);
        host("away", &closed)
    };
    let mut client = Client::new(&(host("web", &server) + &away));
    client.store(&server, "right");
    let stored = &client.credentials;
    stored.set(&password_of("away"), "tester@example.com", "right");
    let away = SshTarget::ConfigHost(ServerName::parse("away").unwrap());

    let (connection, _) = client.log_in(&away, LoginMode::Ask, []).await;
    assert_eq!(code(connection), FaultCode::HostUnreachable);
    let says = [Type("wrong"), Cancel];
    let (connection, _) = client.log_in(&web(), LoginMode::Ask, says).await;
    assert_eq!(code(connection), FaultCode::Cancelled);
    server.hang_up_on_the_next_password();
    let (connection, _) = client.log_in(&web(), WITH_SAVED, []).await;
    assert_eq!(code(connection), FaultCode::RemoteDisconnected);
    server.rotate_host_key();
    let (connection, _) = client.log_in(&web(), LoginMode::Ask, []).await;
    assert_eq!(code(connection), FaultCode::HostKeyChanged);

    assert_eq!(client.credentials.len(), 2);
}

#[tokio::test]
async fn a_saved_password_that_led_to_another_question_was_good() {
    let (_folder, server) = server(Login::PasswordThenOtp("right", "123456"));
    let mut client = Client::new(&host("web", &server));
    client.store(&server, "right");
    {
        let web = web();
        let login = client
            .logins
            .connect(&client.ssh, &web, LoginMode::Ask, &client.prompts);
        tokio::pin!(login);
        let question = tokio::select! {
            _ = &mut login => panic!("it is not asked"),
            question = client.asked.recv() => question.unwrap(),
        };
        // The person takes too long to find the code. ssh.exe only notices once
        // it has the answer.
        server.drop_connections();
        let answer = LoginAnswer {
            secret: Secret::new("123456"),
            save: false,
        };
        question.answer.send(Some(answer)).unwrap();
        let connection = timeout(SOON, login).await.expect("the login ends");
        assert_eq!(failure(connection), (FaultCode::RemoteDisconnected, false));
    }

    let (connection, asked) = client
        .log_in(&web(), LoginMode::Ask, [Type("123456")])
        .await;

    assert_eq!(asked, [code_question(false)]);
    assert!(connection.is_ok());
}

#[tokio::test]
async fn a_silent_login_tells_when_only_the_person_can_help() {
    let (_folder, password) = server(Login::Password("right"));
    let (_other_folder, with_code) = server(Login::PasswordThenOtp("right", "123456"));
    let away = {
        let (_folder, closed) = server(Login::Open);
        host("away", &closed)
    };
    let hosts = host("web", &password) + &host("code", &with_code) + &away;
    let mut client = Client::new(&hosts);
    let stored = &client.credentials;
    stored.set(&password_of("web"), "tester@example.com", "right");
    stored.set(&password_of("code"), &tester_at(&with_code), "right");
    for (name, mode, wanted) in [
        // What is stored is for another address.
        ("web", WITH_SAVED, (FaultCode::LoginNeeded, true)),
        ("code", WITH_SAVED, (FaultCode::LoginNeeded, true)),
        // Nothing is stored, so another try gives nothing away.
        ("web", SILENT, (FaultCode::LoginNeeded, false)),
        ("away", WITH_SAVED, (FaultCode::HostUnreachable, false)),
    ] {
        let target = SshTarget::ConfigHost(ServerName::parse(name).unwrap());
        let (connection, _) = client.log_in(&target, mode, []).await;
        assert_eq!(failure(connection), wanted, "{name}");
    }
}

#[tokio::test]
async fn a_second_connection_says_nothing_about_the_saved_password() {
    let (_folder, server) = server(Login::PasswordOrInteractive("right"));
    let mut client = Client::new(&host("web", &server));
    client.store(&server, "right");
    let first = client.log_in(&web(), WITH_SAVED, []).await.0.unwrap();
    for turn_down in [
        TestServer::hang_up_on_the_next_password,
        TestServer::refuse_the_next_password,
    ] {
        turn_down(&server);
        let second = client.logins.connect_again(&client.ssh, &web(), true).await;
        assert!(second.is_err());
        assert_eq!(client.credentials.len(), 1);
    }
    drop(first);

    let (connection, _) = client.log_in(&web(), WITH_SAVED, []).await;

    assert!(connection.is_ok());
}

#[tokio::test]
async fn a_saved_password_then_an_otp_asks_only_for_the_otp() {
    let (_folder, server) = server(Login::PasswordThenOtp("right", "123456"));
    let mut client = Client::new(&host("web", &server));
    client.store(&server, "right");
    let (connection, _) = client.log_in(&web(), WITH_SAVED, []).await;
    assert_eq!(code(connection), FaultCode::LoginNeeded);

    let (connection, asked) = client
        .log_in(&web(), LoginMode::Ask, [Type("123456")])
        .await;

    assert_eq!(asked, [code_question(false)]);
    let wanted = LoginRecord {
        credentials: vec![password_of("web")],
        ..typed()
    };
    assert_eq!(connection.unwrap().login, wanted);
}

#[tokio::test]
async fn a_server_with_two_password_methods_gets_a_wrong_password_once() {
    let (_folder, server) = server(Login::PasswordOrInteractive("right"));
    let mut client = Client::new(&host("web", &server));
    client.store(&server, "old");

    let (connection, _) = client.log_in(&web(), WITH_SAVED, []).await;

    assert_eq!(code(connection), FaultCode::LoginNeeded);
    assert_eq!(server.passwords(), 1);
}

#[tokio::test]
async fn a_jump_host_never_gets_the_saved_password() {
    let (_folder, server) = server(Login::Password("right"));
    let (_other_folder, jump) = self::server(Login::Password("jump"));
    // Only the port tells their questions apart, and ssh.exe does not show it.
    let hosts = format!(
        "{}  ProxyJump jump\n{}",
        host("web", &server),
        host("jump", &jump)
    );
    let mut client = Client::new(&hosts);
    client.store(&server, "right");
    client
        .credentials
        .set(&password_of("jump"), &tester_at(&jump), "jump");
    let (connection, _) = client.log_in(&web(), WITH_SAVED, []).await;
    assert_eq!(code(connection), FaultCode::LoginNeeded);
    assert_eq!(jump.passwords(), 0);

    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, [Type("jump")]).await;

    let (_, text) = password_question(None);
    let kind = PromptKind::Other { refused: false };
    assert_eq!(asked, [(kind, text)]);
    let wanted = LoginRecord {
        credentials: vec![password_of("web")],
        ..typed()
    };
    assert_eq!(connection.unwrap().login, wanted);
    assert_eq!((jump.passwords(), server.passwords()), (1, 1));
}

#[tokio::test]
async fn a_password_is_saved_only_after_the_login_succeeds() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));
    let says = [Save("wrong"), Cancel];
    let (connection, _) = client.log_in(&web(), LoginMode::Ask, says).await;
    assert_eq!(code(connection), FaultCode::Cancelled);
    assert_eq!(client.credentials.len(), 0);

    let says = [Save("wrong"), Save("right")];
    let (connection, _) = client.log_in(&web(), LoginMode::Ask, says).await;

    assert_eq!(connection.unwrap().login, stored_now(password_of("web")));
    let kept = client.credentials.get(&password_of("web"));
    assert_eq!(kept, Some((tester_at(&server), "right".into())));
    assert_eq!(client.credentials.len(), 1);
}

#[tokio::test]
async fn a_password_that_cannot_be_saved_still_logs_in() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));
    client.credentials.full.store(true, Ordering::SeqCst);

    let (connection, _) = client.log_in(&web(), LoginMode::Ask, [Save("right")]).await;

    let wanted = LoginRecord {
        not_stored: true,
        ..typed()
    };
    assert_eq!(connection.unwrap().login, wanted);
}

#[tokio::test]
async fn a_changed_address_does_not_get_the_old_password() {
    let (_folder, old) = server(Login::Password("right"));
    let (_other_folder, new) = server(Login::Password("right"));
    let mut client = Client::new("");
    client.store(&old, "right");
    let (connection, _) = client
        .log_in(&saved(&old, ServerAuth::Password), WITH_SAVED, [])
        .await;
    assert!(connection.is_ok());

    let moved = saved(&new, ServerAuth::Password);
    let (connection, _) = client.log_in(&moved, WITH_SAVED, []).await;
    assert_eq!(code(connection), FaultCode::LoginNeeded);
    assert_eq!(new.passwords(), 0);
    let (connection, asked) = client.log_in(&moved, LoginMode::Ask, [Save("right")]).await;

    assert_eq!(asked, [password_question(None)]);
    assert_eq!(connection.unwrap().login, stored_now(password_of("web")));
    // Nothing is left of the old one.
    let kept = client.credentials.get(&password_of("web"));
    assert_eq!(kept, Some((tester_at(&new), "right".into())));
    assert_eq!(client.credentials.len(), 1);
}

#[tokio::test]
async fn another_server_at_the_same_address_has_a_password_of_its_own() {
    let (_folder, server) = server(Login::Password("right"));
    // Behind another jump host this can be another computer.
    let mut client = Client::new(&(host("web", &server) + &host("db", &server)));
    client.store(&server, "right");
    let db = SshTarget::ConfigHost(ServerName::parse("db").unwrap());
    let (connection, _) = client.log_in(&db, WITH_SAVED, []).await;
    assert_eq!(code(connection), FaultCode::LoginNeeded);
    assert_eq!(server.passwords(), 0);

    let (connection, asked) = client.log_in(&db, LoginMode::Ask, [Save("right")]).await;

    assert_eq!(asked, [password_question(None)]);
    assert_eq!(connection.unwrap().login, stored_now(password_of("db")));
    assert_eq!(client.credentials.len(), 2);
}

#[tokio::test]
async fn a_new_host_key_alias_does_not_get_the_old_password() {
    let (_folder, server) = server(Login::Password("right"));
    // ssh.exe looks for another host key now, so it does not notice when this is
    // another computer.
    let mut client = Client::new(&(host("web", &server) + "  HostKeyAlias other\n"));
    client.store(&server, "right");
    let (connection, _) = client.log_in(&web(), WITH_SAVED, []).await;
    assert_eq!(code(connection), FaultCode::LoginNeeded);
    assert_eq!(server.passwords(), 0);

    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, [Save("right")]).await;

    assert_eq!(asked[0].0, PromptKind::Password { refused: None });
    assert_eq!(connection.unwrap().login, stored_now(password_of("web")));
    let (connection, _) = client.log_in(&web(), WITH_SAVED, []).await;
    assert!(connection.is_ok());
}

// --------------------------------------------------------------- key files

#[tokio::test]
async fn a_key_with_a_saved_passphrase_logs_in_without_a_prompt() {
    let keys = tempfile::tempdir().unwrap();
    let file = key_file(keys.path(), "오래된 말");
    let (_folder, server) = server(Login::Key(file.with_extension("pub")));
    let mut client = Client::new("");
    let web = with_key(&server, &file);

    let says = [Type("wrong"), Save("오래된 말")];
    let (connection, asked) = client.log_in(&web, LoginMode::Ask, says).await;

    let question = |refused| passphrase_question(&file, refused);
    assert_eq!(asked, [question(None), question(TYPED)]);
    let key = CredentialKey::key_file(file.to_str().unwrap()).unwrap();
    assert_eq!(connection.unwrap().login, stored_now(key));
    let (connection, _) = client.log_in(&web, WITH_SAVED, []).await;
    assert!(connection.is_ok());
}

#[tokio::test]
async fn a_wrong_saved_passphrase_is_replaced_once_the_person_is_there() {
    let keys = tempfile::tempdir().unwrap();
    let file = key_file(keys.path(), "right");
    let (_folder, server) = server(Login::Key(file.with_extension("pub")));
    let mut client = Client::new("");
    let web = with_key(&server, &file);
    let key = client.store_passphrase(&file, "old");
    let (connection, _) = client.log_in(&web, WITH_SAVED, []).await;
    assert_eq!(failure(connection), (FaultCode::LoginNeeded, true));

    let (connection, asked) = client.log_in(&web, LoginMode::Ask, [Save("right")]).await;

    assert_eq!(asked, [passphrase_question(&file, STORED)]);
    assert_eq!(connection.unwrap().login, stored_now(key));
    // The server never saw it, so its own password can still be good.
    assert!(!client.is_refused());
}

#[tokio::test]
async fn a_passphrase_is_not_to_blame_when_the_server_does_not_take_the_key() {
    let keys = tempfile::tempdir().unwrap();
    let other_keys = tempfile::tempdir().unwrap();
    let file = old_key_file(keys.path(), "opens it");
    let taken = key_file(other_keys.path(), "");
    let (_folder, server) = server(Login::Key(taken.with_extension("pub")));
    let mut client = Client::new("");
    let web = with_key(&server, &file);
    client.store_passphrase(&file, "opens it");
    let (connection, _) = client.log_in(&web, WITH_SAVED, []).await;
    assert_eq!(failure(connection), (FaultCode::LoginNeeded, true));

    let (connection, _) = client.log_in(&web, LoginMode::Ask, []).await;

    // It has opened the file again without a question.
    assert_eq!(code(connection), FaultCode::AuthFailed);
    assert_eq!(client.credentials.len(), 1);
    assert!(!client.is_refused());
}

#[tokio::test]
async fn a_key_file_that_others_can_read_is_reported() {
    let keys = tempfile::tempdir().unwrap();
    let file = key_file(keys.path(), "");
    let (_folder, server) = server(Login::Key(file.with_extension("pub")));
    let web = with_key(&server, &file);
    let mut client = Client::new("");
    assert!(client.log_in(&web, SILENT, []).await.0.is_ok());

    let everyone = "*S-1-1-0:R";
    run(Command::new("icacls").arg(&file).args(["/grant", everyone]));

    let (connection, _) = client.log_in(&web, LoginMode::Ask, []).await;
    assert_eq!(code(connection), FaultCode::KeyFileExposed);
    let (connection, _) = client.log_in(&web, SILENT, []).await;
    assert_eq!(code(connection), FaultCode::LoginNeeded);
}

#[tokio::test]
async fn a_missing_key_file_is_reported() {
    let (_folder, server) = server(Login::Open);
    let mut client = Client::new("");
    let web = with_key(&server, &client.own.path().join("id"));

    let (connection, _) = client.log_in(&web, LoginMode::Ask, []).await;

    assert_eq!(code(connection), FaultCode::KeyFileMissing);
    assert_eq!(server.connections(), 0);
}

// ----------------------------------------------------------- security keys

#[tokio::test]
async fn a_silent_login_leaves_security_keys_alone() {
    let keys = tempfile::tempdir().unwrap();
    let other_keys = tempfile::tempdir().unwrap();
    let file = security_key_file(keys.path());
    let taken = key_file(other_keys.path(), "");
    let (_folder, server) = server(Login::Key(taken.with_extension("pub")));
    let mut client = Client::new("");
    let web = with_key(&server, &file);
    for mode in [SILENT, WITH_SAVED] {
        let (connection, _) = client.log_in(&web, mode, []).await;
        assert_eq!(code(connection), FaultCode::LoginNeeded);
    }
    // Windows would show a window and wait for a touch.
    assert_eq!(server.offered_keys(), [""; 0]);

    let (connection, _) = client.log_in(&web, LoginMode::Ask, []).await;

    // The server does not take this one, so nobody has to touch it here.
    assert_eq!(code(connection), FaultCode::AuthFailed);
    assert_eq!(server.offered_keys(), ["sk-ssh-ed25519@openssh.com"]);
}

#[tokio::test]
async fn a_login_with_a_touch_needs_the_person_again() {
    let (_folder, server) = server(Login::Open);
    // What ssh.exe does while a security key waits. It also asks for the
    // settings with this config, and then there is nobody to tell.
    let helper = Path::new(HELPER).file_name().unwrap().to_str().unwrap();
    let touch = format!(
        "Match originalhost web exec \"if defined PROJECTPANE_ASKPASS_PIPE \
         (set SSH_ASKPASS_PROMPT=none&& {helper} touch)\"\n"
    );
    let mut client = Client::new(&(host("web", &server) + &touch));
    for mode in [SILENT, WITH_SAVED] {
        let (connection, _) = client.log_in(&web(), mode, []).await;
        assert_eq!(code(connection), FaultCode::LoginNeeded);
    }

    let (connection, _) = client.log_in(&web(), LoginMode::Ask, []).await;

    assert_eq!(connection.unwrap().login, typed());
}

// ------------------------------------------------------------ what goes wrong

#[tokio::test]
async fn no_sftp_is_reported() {
    let folder = tempfile::tempdir().unwrap();
    let server = TestServer::start(TestServerOptions {
        login: Login::Password("right"),
        no_sftp: true,
        ..TestServerOptions::new(folder.path())
    });
    let mut client = Client::new(&host("web", &server));
    client.store(&server, "right");
    // The stored password is good all the same, so nobody is asked for it.
    for mode in [WITH_SAVED, LoginMode::Ask] {
        let (connection, _) = client.log_in(&web(), mode, []).await;
        assert_eq!(failure(connection), (FaultCode::SftpUnavailable, false));
    }
}

#[tokio::test]
async fn banner_noise_is_reported_within_two_seconds() {
    let (_folder, quiet) = server(Login::Open);
    let folder = tempfile::tempdir().unwrap();
    let noisy = TestServer::start(TestServerOptions {
        banner_noise: true,
        ..TestServerOptions::new(folder.path())
    });
    let hosts = host("web", &noisy) + &host("quiet", &quiet);
    let mut client = Client::new(&hosts);
    // As long as a login takes on this PC.
    let start = Instant::now();
    let quiet = SshTarget::ConfigHost(ServerName::parse("quiet").unwrap());
    assert!(client.log_in(&quiet, SILENT, []).await.0.is_ok());
    let login = start.elapsed();

    let start = Instant::now();
    let (connection, _) = client.log_in(&web(), SILENT, []).await;

    assert_eq!(code(connection), FaultCode::RemoteNoise);
    let took = start.elapsed().saturating_sub(login);
    assert!(took < Duration::from_secs(2), "{took:?}");
}

#[tokio::test]
async fn closed_port_is_unreachable() {
    let port = {
        let free = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        free.local_addr().unwrap().port()
    };
    let mut client = Client::new(&format!("Host web\n  HostName 127.0.0.1\n  Port {port}\n"));

    let (connection, _) = client.log_in(&web(), LoginMode::Ask, []).await;

    assert_eq!(code(connection), FaultCode::HostUnreachable);
}

#[tokio::test]
async fn a_config_that_ssh_does_not_understand_is_reported() {
    let mut client = Client::new("Host web\n  UseKeychain yes\n");

    let (connection, _) = client.log_in(&web(), LoginMode::Ask, []).await;

    assert_eq!(code(connection), FaultCode::SshConfigInvalid);
}

// ------------------------------------------------------------ the connection

#[tokio::test]
async fn a_connection_knows_what_the_server_can_do() {
    let (_folder, server) = server(Login::Open);
    let mut client = Client::new(&host("web", &server));

    let connection = client.log_in(&web(), SILENT, []).await.0.unwrap();

    assert!(connection.session.extensions.contains_key("copy-data"));
    assert_eq!(connection.session.limits.read_len, Some(261_120));
    assert_eq!(connection.session.limits.open_handles, Some(1_019));
}

#[tokio::test]
async fn a_cut_line_ends_ssh() {
    let (_folder, server) = server(Login::Open);
    let mut client = Client::new(&host("web", &server));
    let mut connection = client.log_in(&web(), SILENT, []).await.0.unwrap();

    server.drop_connections();

    let ended = timeout(SOON, connection.end.ended()).await;
    assert_eq!(ended.expect("ssh.exe notices"), Some(255));
}

#[tokio::test]
async fn a_dropped_connection_ends_ssh() {
    let (_folder, server) = server(Login::Open);
    let mut client = Client::new(&host("web", &server));
    let connection = client.log_in(&web(), SILENT, []).await.0.unwrap();
    assert_eq!(server.connections(), 1);

    drop(connection);

    until(|| server.connections() == 0).await;
}

/// ssh.exe reads 2 KB at a time from an ordinary pipe, which makes uploads
/// eleven times slower than those of sftp.exe.
#[tokio::test]
async fn uploads_leave_in_large_pieces() {
    let (folder, server) = server(Login::Open);
    let mut client = Client::new(&host("web", &server));
    let connection = client.log_in(&web(), SILENT, []).await.0.unwrap();
    let sftp = &connection.session.sftp;
    let flags = OpenFlags::CREATE | OpenFlags::WRITE;
    let file = sftp.open("/big", flags, FileAttributes::empty());
    let file = file.await.unwrap().handle.as_bytes().to_vec();
    let part: Vec<u8> = (0..32_000).map(|n| (n % 251) as u8).collect();

    for n in 0..32 {
        let offset = n * part.len() as u64;
        sftp.write(file.clone(), offset, part.clone())
            .await
            .unwrap();
    }

    sftp.close(file).await.unwrap();
    assert!(fs::read(folder.path().join("big")).unwrap() == part.repeat(32));
    assert!(
        server.largest_piece() >= 16_384,
        "{}",
        server.largest_piece()
    );
}

// ------------------------------------------------------------------ helpers

/// ssh.exe with a config of its own, and a person who answers.
struct Client {
    own: TempDir,
    ssh: SshClient,
    credentials: Arc<MemoryCredentials>,
    logins: Logins,
    prompts: PromptSender,
    asked: mpsc::Receiver<LoginPrompt>,
}

#[derive(Clone, Copy)]
enum Say {
    Type(&'static str),
    /// With the box ticked that stores it.
    Save(&'static str),
    Cancel,
}
use Say::{Cancel, Save, Type};

type Asked = (PromptKind, String);

impl Client {
    fn new(hosts: &str) -> Self {
        let own = home(hosts);
        let credentials = Arc::new(MemoryCredentials::default());
        let (prompts, asked) = mpsc::channel(1);
        Self {
            ssh: ssh_client::client(own.path(), HELPER.into()),
            own,
            logins: Logins::new(credentials.clone()),
            credentials,
            prompts,
            asked,
        }
    }

    /// As if a login to `web` had stored it.
    fn store(&self, server: &TestServer, secret: &str) {
        let web = password_of("web");
        self.credentials.set(&web, &tester_at(server), secret);
    }

    /// Whether `web` has turned the stored password down.
    fn is_refused(&self) -> bool {
        self.logins.is_refused(&ServerName::parse("web").unwrap())
    }

    fn store_passphrase(&self, file: &Path, secret: &str) -> CredentialKey {
        let key = CredentialKey::key_file(file.to_str().unwrap()).unwrap();
        let CredentialKey::KeyFile { path } = &key else {
            unreachable!();
        };
        self.credentials.set(&key, path, secret);
        key
    }

    /// Answers the questions in order, and gives them back. There have to be
    /// as many as answers.
    async fn log_in<const N: usize>(
        &mut self,
        target: &SshTarget,
        mode: LoginMode,
        says: [Say; N],
    ) -> (Result<Connection, Failure>, Vec<Asked>) {
        let login = self.logins.connect(&self.ssh, target, mode, &self.prompts);
        tokio::pin!(login);
        let mut says = says.into_iter();
        let mut asked = Vec::new();
        let talk = async {
            loop {
                tokio::select! {
                    result = &mut login => break result,
                    Some(LoginPrompt { prompt, answer: to }) = self.asked.recv() => {
                        assert_eq!(&prompt.server, target.name());
                        asked.push((prompt.kind, prompt.text));
                        let say = says.next();
                        let answer = match say.unwrap_or_else(|| panic!("one too many: {asked:?}")) {
                            Type(secret) => Some((secret, false)),
                            Save(secret) => Some((secret, true)),
                            Cancel => None,
                        };
                        let answer = answer.map(|(secret, save)| LoginAnswer {
                            secret: Secret::new(secret),
                            save,
                        });
                        to.send(answer).unwrap();
                    }
                }
            }
        };
        let result = timeout(SOON, talk).await.expect("the login ends");
        assert_eq!(asked.len(), N, "{asked:?}");
        (result, asked)
    }
}

fn web() -> SshTarget {
    SshTarget::ConfigHost(ServerName::parse("web").unwrap())
}

fn saved(server: &TestServer, auth: ServerAuth) -> SshTarget {
    SshTarget::Saved(SavedServer {
        name: ServerName::parse("web").unwrap(),
        host: "127.0.0.1".into(),
        port: server.port,
        user: "tester".into(),
        start_path: String::new(),
        auth,
    })
}

fn with_key(server: &TestServer, file: &Path) -> SshTarget {
    let path = file.to_str().unwrap().to_owned();
    saved(server, ServerAuth::KeyFile { path })
}

fn passphrase_question(file: &Path, refused: Option<Refused>) -> Asked {
    let file = file.to_str().unwrap().to_owned();
    let text = format!("Enter passphrase for key '{file}': ");
    (PromptKind::Passphrase { file, refused }, text)
}

fn password_question(refused: Option<Refused>) -> Asked {
    let kind = PromptKind::Password { refused };
    (kind, "tester@127.0.0.1's password: ".into())
}

fn code_question(refused: bool) -> Asked {
    let kind = PromptKind::Other { refused };
    (kind, "(tester@127.0.0.1) Verification code: ".into())
}

/// Something was typed and not stored.
fn typed() -> LoginRecord {
    LoginRecord {
        typed: true,
        ..Default::default()
    }
}

fn stored(key: CredentialKey) -> LoginRecord {
    LoginRecord {
        credentials: vec![key],
        ..Default::default()
    }
}

fn stored_now(key: CredentialKey) -> LoginRecord {
    LoginRecord {
        new: vec![key.clone()],
        ..stored(key)
    }
}

fn code(connection: Result<Connection, Failure>) -> FaultCode {
    failure(connection).0
}

/// Why there is no connection, and whether only the person can help.
fn failure(connection: Result<Connection, Failure>) -> (FaultCode, bool) {
    let failure = connection.err().expect("no connection");
    (failure.fault.code, failure.needs_person)
}

/// As `ssh-keygen -t ed25519-sk` makes one, but of a security key that is not
/// there.
fn security_key_file(folder: &Path) -> PathBuf {
    let public = new_key()
        .public_key()
        .key_data()
        .ed25519()
        .unwrap()
        .to_owned();
    let public = public::SkEd25519::new(public, "ssh:");
    let needs_touch = 1;
    let private = private::SkEd25519::new(public, needs_touch, vec![7; 64]).unwrap();
    let key = PrivateKey::new(private.into(), "").unwrap();
    let file = folder.join("id");
    key.write_openssh_file(&file, LineEnding::LF).unwrap();
    file
}

/// One that ssh.exe has to open before the server says whether it takes it.
fn old_key_file(folder: &Path, passphrase: &str) -> PathBuf {
    let file = folder.join("id");
    run(Command::new(keygen())
        .args(["-q", "-t", "rsa", "-m", "PEM", "-N", passphrase, "-f"])
        .arg(&file));
    fs::remove_file(file.with_extension("pub")).unwrap();
    file
}
