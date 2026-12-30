#![cfg(windows)]
//! Logs in to real SSH servers the way the app does, with the ssh.exe that
//! comes with Windows. Nothing of the user's own takes part: no ~/.ssh, no
//! agent and no stored password.

#[path = "support/credentials.rs"]
mod credentials;
#[path = "support/ssh_server.rs"]
mod ssh_server;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use credentials::MemoryCredentials;
use projectpane_core::{
    domain::{
        Fault, FaultCode,
        remote::{CredentialKey, SavedServer, ServerAuth, ServerName},
    },
    platform::{
        credentials::Secret,
        ssh::launch::{LoginMode, SshClient, SshTarget},
    },
    services::remote::logins::{
        Connection, LoginAnswer, LoginPrompt, LoginRecord, Logins, PromptKind, PromptSender,
    },
};
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use ssh_server::{Login, TestServer, TestServerOptions};
use tempfile::TempDir;
use tokio::{
    sync::mpsc,
    time::{sleep, timeout},
};

const HELPER: &str = env!("CARGO_BIN_EXE_projectpane-read-worker");
const SOON: Duration = Duration::from_secs(30);
const SILENT: LoginMode = LoginMode::Silent { saved: false };
const WITH_SAVED: LoginMode = LoginMode::Silent { saved: true };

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
    assert_eq!(asked, [password_question(false)]);
    connection.sftp.stat("/").await.unwrap();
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
    assert_eq!(asked, [password_question(false), password_question(true)]);
    assert_eq!(server.passwords(), 2);
}

#[tokio::test]
async fn password_then_otp_asks_twice_with_the_servers_text() {
    let (_folder, server) = server(Login::PasswordThenOtp("right", "123456"));
    let mut client = Client::new(&host("web", &server));

    let says = [Type("right"), Type("123456")];
    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, says).await;

    assert_eq!(asked, [password_question(false), code_question()]);
    let wanted = LoginRecord {
        needs_person: true,
        ..typed()
    };
    assert_eq!(connection.unwrap().login, wanted);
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

    assert_eq!(code(connection), FaultCode::Cancelled);
    assert_eq!(asked, [password_question(false)]);
    until(|| server.connections() == 0).await;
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
    client.ssh = client.start_with(helper);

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
    let fingerprint = server.fingerprint.clone();
    assert_eq!(kind, &PromptKind::HostKey { fingerprint });
    assert!(text.starts_with("The authenticity of host "), "{text}");
    // ssh.exe wrote it down.
    let (connection, _) = client.log_in(&web(), SILENT, []).await;
    assert_eq!(connection.unwrap().login, LoginRecord::default());
}

#[tokio::test]
async fn an_unknown_host_key_is_never_accepted_silently() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&careful_host("web", &server));
    client.credentials.set(&login_key(&server), "right");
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
    client.credentials.set(&login_key(&server), "right");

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
    client.credentials.set(&login_key(&server), "right");
    for mode in [WITH_SAVED, LoginMode::Ask] {
        let (connection, _) = client.log_in(&web(), mode, []).await;
        assert_eq!(connection.unwrap().login, stored(login_key(&server)));
    }
    assert_eq!(server.passwords(), 2);
}

#[tokio::test]
async fn a_refused_saved_password_is_sent_once() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));
    client.credentials.set(&login_key(&server), "old");
    for _ in 0..3 {
        let (connection, _) = client.log_in(&web(), WITH_SAVED, []).await;
        assert_eq!(code(connection), FaultCode::LoginNeeded);
        assert_eq!(server.passwords(), 1);
    }

    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, [Type("right")]).await;

    assert_eq!(asked, [password_question(true)]);
    assert_eq!(connection.unwrap().login, typed());
    assert_eq!(server.passwords(), 2);
    // It is of no use to anybody.
    assert_eq!(client.credentials.len(), 0);
}

#[tokio::test]
async fn a_refused_saved_password_is_replaced_by_the_one_that_works() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));
    client.credentials.set(&login_key(&server), "old");

    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, [Save("right")]).await;

    assert_eq!(asked, [password_question(true)]);
    assert_eq!(connection.unwrap().login, stored(login_key(&server)));
    assert_eq!(server.passwords(), 2);
    let (connection, _) = client.log_in(&web(), WITH_SAVED, []).await;
    assert!(connection.is_ok());
}

#[tokio::test]
async fn a_server_that_hangs_up_on_a_saved_password_asks_the_next_time() {
    let (_folder, server) = server(Login::Password("right"));
    let mut client = Client::new(&host("web", &server));
    client.credentials.set(&login_key(&server), "right");
    server.hang_up_on_the_next_password();
    let (connection, _) = client.log_in(&web(), WITH_SAVED, []).await;
    assert_eq!(code(connection), FaultCode::RemoteDisconnected);

    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, [Type("right")]).await;

    assert_eq!(asked, [password_question(true)]);
    // It was the right one after all, so it stays.
    assert_eq!(connection.unwrap().login, stored(login_key(&server)));
    assert_eq!(client.credentials.len(), 1);
}

#[tokio::test]
async fn a_saved_password_then_an_otp_asks_only_for_the_otp() {
    let (_folder, server) = server(Login::PasswordThenOtp("right", "123456"));
    let mut client = Client::new(&host("web", &server));
    client.credentials.set(&login_key(&server), "right");
    let (connection, _) = client.log_in(&web(), WITH_SAVED, []).await;
    assert_eq!(code(connection), FaultCode::LoginNeeded);

    let (connection, asked) = client
        .log_in(&web(), LoginMode::Ask, [Type("123456")])
        .await;

    assert_eq!(asked, [code_question()]);
    let wanted = LoginRecord {
        credentials: vec![login_key(&server)],
        typed: true,
        needs_person: true,
        not_stored: false,
    };
    assert_eq!(connection.unwrap().login, wanted);
}

#[tokio::test]
async fn a_server_with_two_password_methods_gets_a_wrong_password_once() {
    let (_folder, server) = server(Login::PasswordOrInteractive("right"));
    let mut client = Client::new(&host("web", &server));
    client.credentials.set(&login_key(&server), "old");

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
    client.credentials.set(&login_key(&server), "right");
    client.credentials.set(&login_key(&jump), "jump");
    let (connection, _) = client.log_in(&web(), WITH_SAVED, []).await;
    assert_eq!(code(connection), FaultCode::LoginNeeded);
    assert_eq!(jump.passwords(), 0);

    let (connection, asked) = client.log_in(&web(), LoginMode::Ask, [Type("jump")]).await;

    let (_, text) = password_question(false);
    let kind = PromptKind::Secret {
        can_save: false,
        refused: false,
    };
    assert_eq!(asked, [(kind, text)]);
    let wanted = LoginRecord {
        credentials: vec![login_key(&server)],
        typed: true,
        needs_person: true,
        not_stored: false,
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

    assert_eq!(connection.unwrap().login, stored(login_key(&server)));
    let kept = client.credentials.get(&login_key(&server));
    assert_eq!(kept.as_deref(), Some("right"));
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
    client.credentials.set(&login_key(&old), "right");
    let (connection, _) = client
        .log_in(&saved(&old, ServerAuth::Password), WITH_SAVED, [])
        .await;
    assert!(connection.is_ok());

    let moved = saved(&new, ServerAuth::Password);
    let (connection, _) = client.log_in(&moved, WITH_SAVED, []).await;
    assert_eq!(code(connection), FaultCode::LoginNeeded);
    let (_, asked) = client.log_in(&moved, LoginMode::Ask, [Cancel]).await;

    assert_eq!(asked, [password_question(false)]);
    assert_eq!(new.passwords(), 0);
}

// --------------------------------------------------------------- key files

#[tokio::test]
async fn a_key_with_a_saved_passphrase_logs_in_without_a_prompt() {
    let keys = tempfile::tempdir().unwrap();
    let file = key_file(keys.path(), "오래된 말");
    let (_folder, server) = server(Login::Key(file.with_extension("pub")));
    let mut client = Client::new("");
    let path = file.to_str().unwrap();
    let web = saved(&server, ServerAuth::KeyFile { path: path.into() });

    let says = [Type("wrong"), Save("오래된 말")];
    let (connection, asked) = client.log_in(&web, LoginMode::Ask, says).await;

    let question = |refused| {
        let kind = PromptKind::Secret {
            can_save: true,
            refused,
        };
        (kind, format!("Enter passphrase for key '{path}': "))
    };
    assert_eq!(asked, [question(false), question(true)]);
    let key = CredentialKey::key_file(path).unwrap();
    assert_eq!(connection.unwrap().login, stored(key));
    let (connection, _) = client.log_in(&web, WITH_SAVED, []).await;
    assert!(connection.is_ok());
}

#[tokio::test]
async fn a_key_file_that_others_can_read_is_reported() {
    let keys = tempfile::tempdir().unwrap();
    let file = key_file(keys.path(), "");
    let (_folder, server) = server(Login::Key(file.with_extension("pub")));
    let path = file.to_str().unwrap().to_owned();
    let web = saved(&server, ServerAuth::KeyFile { path });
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
    let path = client.own.path().join("id");
    let path = path.to_str().unwrap().to_owned();
    let web = saved(&server, ServerAuth::KeyFile { path });

    let (connection, _) = client.log_in(&web, LoginMode::Ask, []).await;

    assert_eq!(code(connection), FaultCode::KeyFileMissing);
    assert_eq!(server.connections(), 0);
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
    client.credentials.set(&login_key(&server), "right");
    // The stored password is good all the same, so nobody is asked for it.
    for mode in [WITH_SAVED, LoginMode::Ask] {
        let (connection, _) = client.log_in(&web(), mode, []).await;
        assert_eq!(code(connection), FaultCode::SftpUnavailable);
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

    assert!(connection.extensions.contains_key("copy-data"));
    assert_eq!(connection.limits.read_len, Some(261_120));
    assert_eq!(connection.limits.open_handles, Some(1_019));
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
    let sftp = &connection.sftp;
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
        let own = tempfile::tempdir().unwrap();
        // The first value of a setting counts, so the hosts go in front.
        let config = format!(
            "{hosts}\nHost *\n  UserKnownHostsFile \"{}\"\n  GlobalKnownHostsFile NUL\n  \
             StrictHostKeyChecking accept-new\n  IdentityAgent none\n  IdentityFile none\n",
            own.path().join("known_hosts").display()
        );
        fs::write(own.path().join("config"), config).unwrap();
        let credentials = Arc::new(MemoryCredentials::default());
        let (prompts, asked) = mpsc::channel(1);
        Self {
            ssh: start_with(&own, HELPER.into()),
            own,
            logins: Logins::new(credentials.clone()),
            credentials,
            prompts,
            asked,
        }
    }

    fn start_with(&self, helper: PathBuf) -> SshClient {
        start_with(&self.own, helper)
    }

    /// Answers the questions in order, and gives them back. There have to be
    /// as many as answers.
    async fn log_in<const N: usize>(
        &mut self,
        target: &SshTarget,
        mode: LoginMode,
        says: [Say; N],
    ) -> (Result<Connection, Fault>, Vec<Asked>) {
        let login = self.logins.connect(&self.ssh, target, mode, &self.prompts);
        tokio::pin!(login);
        let mut says = says.into_iter();
        let mut asked = Vec::new();
        let talk = async {
            loop {
                tokio::select! {
                    result = &mut login => break result,
                    Some(prompt) = self.asked.recv() => {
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
                        prompt.answer.send(answer).unwrap();
                    }
                }
            }
        };
        let result = timeout(SOON, talk).await.expect("the login ends");
        assert_eq!(asked.len(), N, "{asked:?}");
        (result, asked)
    }
}

fn start_with(own: &TempDir, helper: PathBuf) -> SshClient {
    let config = own.path().join("config").into();
    SshClient::installed(helper)
        .expect("the OpenSSH client of Windows")
        .with_options(vec!["-F".into(), config])
}

fn server(login: Login) -> (TempDir, TestServer) {
    let folder = tempfile::tempdir().unwrap();
    let options = TestServerOptions {
        login,
        ..TestServerOptions::new(folder.path())
    };
    (folder, TestServer::start(options))
}

fn host(name: &str, server: &TestServer) -> String {
    let port = server.port;
    format!("Host {name}\n  HostName 127.0.0.1\n  Port {port}\n  User tester\n")
}

/// Asks before it trusts a new host key, as ssh.exe does by default.
fn careful_host(name: &str, server: &TestServer) -> String {
    host(name, server) + "  StrictHostKeyChecking ask\n"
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

fn login_key(server: &TestServer) -> CredentialKey {
    CredentialKey::login("tester", "127.0.0.1", server.port).unwrap()
}

fn password_question(refused: bool) -> Asked {
    let kind = PromptKind::Secret {
        can_save: true,
        refused,
    };
    (kind, "tester@127.0.0.1's password: ".into())
}

fn code_question() -> Asked {
    let kind = PromptKind::Secret {
        can_save: false,
        refused: false,
    };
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

fn code(connection: Result<Connection, Fault>) -> FaultCode {
    connection.err().expect("no connection").code
}

/// A new key that only the user can read, and its public half in `id.pub`.
fn key_file(folder: &Path, passphrase: &str) -> PathBuf {
    let file = folder.join("id");
    let system = std::env::var_os("SystemRoot").unwrap();
    let keygen = Path::new(&system).join(r"System32\OpenSSH\ssh-keygen.exe");
    run(Command::new(keygen)
        .args(["-q", "-t", "ed25519", "-N", passphrase, "-f"])
        .arg(&file));
    file
}

fn run(command: &mut Command) {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

async fn until(mut done: impl FnMut() -> bool) {
    let wait = async {
        while !done() {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(SOON, wait).await.expect("it happens soon");
}
