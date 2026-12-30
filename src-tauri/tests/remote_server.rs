#![cfg(windows)]
//! Checks the SSH server that the remote tests run against. The first test
//! connects the way the app does, with the ssh.exe that comes with Windows. The
//! others try the server's switches one by one with the client of the same
//! library: a switch that does nothing would let the tests built on it pass.

#[path = "support/ssh_server.rs"]
mod ssh_server;

use std::{
    fs,
    os::windows::fs::OpenOptionsExt,
    path::Path,
    pin::pin,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use russh::{
    ChannelMsg, MethodKind, MethodSet, SendError, Signer,
    client::{self, AuthResult, KeyboardInteractiveAuthResponse as Interactive},
    keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate, agent::AgentIdentity},
};
use russh_sftp::{
    client::{Config, RawSftpSession, SftpSession, error::Error},
    protocol::{FileAttributes, OpenFlags, Packet, StatusCode},
};
use ssh_server::{Login, TestServer, TestServerOptions, new_key};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, Join},
    process::{Child, ChildStdin, ChildStdout},
    time::{sleep, timeout},
};

const SOON: Duration = Duration::from_secs(20);

// ----------------------------------------------------------------- ssh.exe

#[tokio::test]
async fn serves_a_folder_over_sftp() {
    let folder = tempfile::tempdir().unwrap();
    let expected = ["a b.txt", "one.txt", "한글.txt"];
    for name in expected {
        fs::write(folder.path().join(name), name).unwrap();
    }
    let server = TestServer::start(TestServerOptions::new(folder.path()));

    let own = tempfile::tempdir().unwrap();
    let mut ssh = start_ssh(server.port, own.path());
    // The first answer comes after the whole login.
    let config = Config {
        request_timeout_secs: SOON.as_secs(),
        ..Config::default()
    };
    let sftp = match SftpSession::new_with_config(stream_of(&mut ssh), config).await {
        Ok(sftp) => sftp,
        Err(error) => {
            let _ = ssh.kill().await;
            let mut said = String::new();
            let _ = ssh.stderr.take().unwrap().read_to_string(&mut said).await;
            panic!("no SFTP: {error}; ssh.exe said: {said}");
        }
    };

    assert_eq!(names(&sftp, "/").await, expected);
}

#[tokio::test]
async fn a_killed_ssh_leaves_no_file_open() {
    let (folder, server) = server(|_| {});
    let file = folder.path().join("file");
    fs::write(&file, "x").unwrap();
    let own = tempfile::tempdir().unwrap();
    let mut ssh = start_ssh(server.port, own.path());
    let raw = RawSftpSession::new(stream_of(&mut ssh));
    raw.set_timeout(SOON.as_secs());
    raw.init().await.unwrap();
    open(&raw, "/file", OpenFlags::READ).await;
    assert!(!is_free(&file));

    ssh.kill().await.unwrap();

    let closed = async {
        while !is_free(&file) {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(SOON, closed).await.expect("the server closes it");
}

/// ssh.exe with nothing of the user's own: no ~/.ssh, no agent, no window.
fn start_ssh(port: u16, own: &Path) -> Child {
    let system = std::env::var_os("SystemRoot").expect("SystemRoot");
    let program = Path::new(&system).join(r"System32\OpenSSH\ssh.exe");
    assert!(
        program.is_file(),
        "the OpenSSH client of Windows is missing: {}",
        program.display()
    );
    let config = own.join("config");
    fs::write(
        &config,
        format!(
            "Host test-server\n  HostName 127.0.0.1\n  Port {port}\n  User tester\n  \
             UserKnownHostsFile \"{}\"\n  GlobalKnownHostsFile NUL\n  \
             StrictHostKeyChecking accept-new\n  IdentityAgent none\n  \
             IdentityFile none\n  IdentitiesOnly yes\n",
            own.join("known_hosts").display()
        ),
    )
    .unwrap();
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    tokio::process::Command::new(program)
        .arg("-F")
        .arg(config)
        .args(["-T", "-x", "-a", "-o", "BatchMode=yes"])
        .args(["-o", "ConnectTimeout=15", "-s", "--", "test-server", "sftp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

fn stream_of(ssh: &mut Child) -> Join<ChildStdout, ChildStdin> {
    tokio::io::join(ssh.stdout.take().unwrap(), ssh.stdin.take().unwrap())
}

// ------------------------------------------------------------------- logins

#[tokio::test]
async fn a_password_login_takes_only_that_password_and_counts_every_try() {
    let (_folder, server) = server(|o| o.login = Login::Password("right"));
    let mut ssh = connect(&server).await.ssh;

    assert_eq!(
        offered(ssh.authenticate_none("tester").await.unwrap()),
        [MethodKind::Password]
    );
    for wrong in ["wrong", ""] {
        let answer = ssh.authenticate_password("tester", wrong).await.unwrap();
        assert!(!answer.success(), "{wrong:?} was taken");
    }
    let answer = ssh.authenticate_password("tester", "right").await.unwrap();
    assert!(answer.success());
    assert_eq!(server.passwords(), 3);
}

#[tokio::test]
async fn a_code_is_asked_after_the_password_and_is_not_counted_as_one() {
    let (_folder, server) = server(|o| o.login = Login::PasswordThenOtp("right", "123456"));
    let mut ssh = connect(&server).await.ssh;

    let answer = ssh.authenticate_password("tester", "right").await.unwrap();
    let AuthResult::Failure {
        remaining_methods,
        partial_success: true,
    } = answer
    else {
        panic!("the password alone was enough: {answer:?}");
    };
    assert_eq!(list(&remaining_methods), [MethodKind::KeyboardInteractive]);
    assert_eq!(ask(&mut ssh).await, ["Verification code: "]);
    assert!(!answer_with(&mut ssh, "654321").await);
    assert_eq!(ask(&mut ssh).await, ["Verification code: "]);
    assert!(answer_with(&mut ssh, "123456").await);
    assert_eq!(server.passwords(), 1);
}

#[tokio::test]
async fn a_server_with_two_password_methods_offers_and_counts_both() {
    let (_folder, server) = server(|o| o.login = Login::PasswordOrInteractive("right"));
    let mut ssh = connect(&server).await.ssh;

    assert_eq!(
        offered(ssh.authenticate_none("tester").await.unwrap()),
        [MethodKind::Password, MethodKind::KeyboardInteractive]
    );
    let answer = ssh.authenticate_password("tester", "wrong").await.unwrap();
    assert!(!answer.success());
    assert_eq!(ask(&mut ssh).await, ["Password: "]);
    assert!(answer_with(&mut ssh, "right").await);
    assert_eq!(server.passwords(), 2);
}

#[tokio::test]
async fn only_the_given_key_gets_in() {
    let keys = tempfile::tempdir().unwrap();
    let (known, stranger) = (new_key(), new_key());
    let file = keys.path().join("id.pub");
    fs::write(&file, known.public_key().to_openssh().unwrap()).unwrap();
    let (_folder, server) = server(|o| o.login = Login::Key(file));
    let mut ssh = connect(&server).await.ssh;

    let stranger = stranger.public_key().clone();
    let answer = ssh
        .authenticate_publickey_with("tester", stranger, None, &mut Locked)
        .await
        .unwrap();
    assert!(!answer.success());
    let known = PrivateKeyWithHashAlg::new(Arc::new(known), None);
    let answer = ssh.authenticate_publickey("tester", known).await.unwrap();
    assert!(answer.success());
}

/// A key with a passphrase. A server says whether it knows a key before
/// anybody has to open it.
struct Locked;

impl Signer for Locked {
    type Error = SendError;

    async fn auth_sign(
        &mut self,
        _: &AgentIdentity,
        _: Option<HashAlg>,
        _: Vec<u8>,
    ) -> Result<Vec<u8>, SendError> {
        panic!("the server wants an unknown key to be opened");
    }
}

#[tokio::test]
async fn a_password_counts_where_none_is_taken() {
    let (_folder, server) = server(|_| {});
    let mut ssh = connect(&server).await.ssh;

    let answer = ssh.authenticate_password("tester", "any").await.unwrap();

    assert!(!answer.success());
    assert_eq!(server.passwords(), 1);
}

// ----------------------------------------------------------------- the line

#[tokio::test]
async fn a_new_host_key_is_shown_to_the_next_connection() {
    let (_folder, server) = server(|_| {});
    assert_eq!(connect(&server).await.fingerprint, server.fingerprint);

    server.rotate_host_key();

    let after = connect(&server).await.fingerprint;
    assert!(after.starts_with("SHA256:"), "{after}");
    assert_ne!(after, server.fingerprint);
}

#[tokio::test]
async fn dropped_connections_end_and_new_ones_work() {
    let (_folder, server) = server(|_| {});
    let before = visit(&server).await;
    let sftp = before.sftp().await;

    server.drop_connections();

    let answer = timeout(SOON, sftp.metadata("/"))
        .await
        .expect("the end is noticed");
    assert!(answer.is_err());
    assert!(before.ssh.is_closed());
    visit(&server)
        .await
        .sftp()
        .await
        .metadata("/")
        .await
        .unwrap();
}

#[tokio::test]
async fn a_stalled_connection_stays_open_and_silent() {
    let (_folder, server) = server(|_| {});
    let before = visit(&server).await;
    let sftp = before.sftp().await;

    server.stall();

    let answer = timeout(Duration::from_secs(1), sftp.metadata("/")).await;
    assert!(answer.is_err(), "it answered: {answer:?}");
    assert!(!before.ssh.is_closed());
    visit(&server)
        .await
        .sftp()
        .await
        .metadata("/")
        .await
        .unwrap();
}

#[tokio::test]
async fn a_swallowed_answer_does_not_come_back() {
    let (_folder, server) = server(|_| {});
    // Which of the server's tasks runs first is up to chance.
    for _ in 0..10 {
        let visit = visit(&server).await;
        let sftp = visit.sftp().await;
        server.stall();
        let mut answer = pin!(sftp.metadata("/"));
        let early = timeout(Duration::from_millis(50), &mut answer).await;
        assert!(early.is_err(), "it answered: {early:?}");

        server.drop_connections();

        let answer = timeout(SOON, answer).await.expect("the end is noticed");
        assert!(answer.is_err(), "it answered: {answer:?}");
    }
}

#[tokio::test]
async fn the_server_ends_with_its_value() {
    let (folder, server) = server(|_| {});
    let file = folder.path().join("file");
    fs::write(&file, "x").unwrap();
    let port = server.port;
    let visit = visit(&server).await;
    let raw = visit.raw().await;
    raw.init().await.unwrap();
    open(&raw, "/file", OpenFlags::READ).await;
    assert!(!is_free(&file));

    drop(server);

    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err()
    );
    assert!(is_free(&file));
}

#[tokio::test]
async fn latency_is_added_to_every_round_trip() {
    let latency = Duration::from_millis(150);
    let (_folder, server) = server(|o| o.latency = latency);
    let sftp = visit(&server).await.sftp().await;

    let mut fastest = Duration::MAX;
    for _ in 0..4 {
        let start = Instant::now();
        sftp.metadata("/").await.unwrap();
        fastest = fastest.min(start.elapsed());
    }

    // One of them had the PC to itself.
    assert!((latency..latency * 2).contains(&fastest), "{fastest:?}");
}

#[tokio::test]
async fn the_rate_is_shared_by_all_connections() {
    let (folder, server) = server(|o| o.rate = Some(1_000_000));
    fs::write(folder.path().join("file"), vec![7; 500_000]).unwrap();
    let (one, two) = (
        visit(&server).await.sftp().await,
        visit(&server).await.sftp().await,
    );

    let start = Instant::now();
    let (first, second) = tokio::join!(one.read("/file"), two.read("/file"));

    assert_eq!(
        (first.unwrap().len(), second.unwrap().len()),
        (500_000, 500_000)
    );
    let seconds = start.elapsed().as_secs_f64();
    assert!(
        (0.9..3.0).contains(&seconds),
        "1 MB at 1 MB/s took {seconds} s"
    );
}

// --------------------------------------------------------------------- SFTP

#[tokio::test]
async fn files_and_folders_can_be_made_read_renamed_and_removed() {
    let (folder, server) = server(|_| {});
    let sftp = visit(&server).await.sftp().await;

    sftp.create_dir("/sub").await.unwrap();
    let mut file = sftp.create("/sub/new.txt").await.unwrap();
    file.write_all("내용".as_bytes()).await.unwrap();
    file.shutdown().await.unwrap();
    assert_eq!(
        fs::read_to_string(folder.path().join(r"sub\new.txt")).unwrap(),
        "내용"
    );
    assert_eq!(sftp.read("/sub/new.txt").await.unwrap(), "내용".as_bytes());

    sftp.rename("/sub/new.txt", "/sub/other.txt").await.unwrap();
    assert_eq!(names(&sftp, "/sub").await, ["other.txt"]);
    sftp.create("/sub/taken.txt").await.unwrap();
    assert!(
        sftp.rename("/sub/other.txt", "/sub/taken.txt")
            .await
            .is_err()
    );
    assert_eq!(
        sftp.read("/sub/other.txt").await.unwrap(),
        "내용".as_bytes()
    );
    sftp.remove_file("/sub/taken.txt").await.unwrap();
    sftp.remove_file("/sub/other.txt").await.unwrap();
    sftp.remove_dir("/sub").await.unwrap();
    assert_eq!(names(&sftp, "/").await, [""; 0]);
    assert!(folder.path().is_dir());
}

#[tokio::test]
async fn a_path_cannot_leave_the_served_folder() {
    let around = tempfile::tempdir().unwrap();
    let root = around.path().join("served");
    fs::create_dir(&root).unwrap();
    let server = TestServer::start(TestServerOptions::new(&root));
    let sftp = visit(&server).await.sftp().await;

    assert_eq!(sftp.canonicalize("/a/../../..").await.unwrap(), "/");
    for path in [r"/..\out.txt", "/C:out.txt"] {
        assert!(sftp.create(path).await.is_err(), "{path} was made");
    }
    sftp.create("/../out.txt").await.unwrap();
    assert_eq!(names(&sftp, "/").await, ["out.txt"]);
    assert_eq!(fs::read_dir(around.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn names_are_taken_as_they_are() {
    let (folder, server) = server(|_| {});
    let sftp = visit(&server).await.sftp().await;

    // To Windows these are a device, a name without the dot and one without
    // the space.
    let odd = ["NUL", "dot.", "space "];
    for name in odd {
        sftp.create(format!("/{name}")).await.unwrap();
    }

    assert_eq!(names(&sftp, "/").await, odd);
    drop(server);
    folder.close().unwrap();
}

#[tokio::test]
async fn a_file_is_not_found_as_a_folder() {
    let (folder, server) = server(|_| {});
    fs::write(folder.path().join("file"), "x").unwrap();
    let raw = visit(&server).await.raw().await;
    raw.init().await.unwrap();

    for path in ["/missing", "/file"] {
        match raw.opendir(path).await {
            Err(Error::Status(status)) => {
                assert_eq!(status.status_code, StatusCode::NoSuchFile, "{path}");
            }
            other => panic!("{path}: {other:?}"),
        }
    }
}

#[tokio::test]
async fn requests_are_kept_in_order_with_their_paths() {
    let (folder, server) = server(|_| {});
    fs::write(folder.path().join("a.txt"), "a").unwrap();
    let sftp = visit(&server).await.sftp().await;
    let before = server.requests().len();

    names(&sftp, "/").await;
    sftp.metadata("/a.txt").await.unwrap();

    assert_eq!(
        server.requests()[before..],
        [
            "opendir /",
            "readdir /",
            "readdir /",
            "close /",
            "stat /a.txt"
        ]
    );
}

#[tokio::test]
async fn copy_data_copies_on_the_server() {
    let (folder, server) = server(|_| {});
    let content: Vec<u8> = (0..300_000_u32).map(|n| (n % 251) as u8).collect();
    fs::write(folder.path().join("from"), &content).unwrap();
    let raw = visit(&server).await.raw().await;
    let version = raw.init().await.unwrap();
    assert_eq!(
        version.extensions.get("copy-data").map(String::as_str),
        Some("1")
    );

    let from = open(&raw, "/from", OpenFlags::READ).await;
    let to = open(&raw, "/to", OpenFlags::CREATE | OpenFlags::WRITE).await;
    // Everything, to the start of the new file.
    assert_eq!(
        copy_data(&raw, (&from, 0, 0), (&to, 0)).await,
        StatusCode::Ok
    );
    // Ten bytes from the middle, behind it.
    let end = content.len() as u64;
    assert_eq!(
        copy_data(&raw, (&from, 1_000, 10), (&to, end)).await,
        StatusCode::Ok
    );
    // A file onto itself.
    let itself = open(&raw, "/from", OpenFlags::WRITE).await;
    assert_eq!(
        copy_data(&raw, (&from, 0, 0), (&itself, 0)).await,
        StatusCode::Failure
    );
    raw.close(to).await.unwrap();

    let copy = fs::read(folder.path().join("to")).unwrap();
    assert!(copy[..content.len()] == content);
    assert_eq!(copy[content.len()..], content[1_000..1_010]);
    assert!(
        server
            .requests()
            .contains(&"copy-data /from /to".to_owned())
    );
    assert!(!server.requests().iter().any(|r| r.starts_with("read ")));
}

/// Any OpenSSH copies what there is and calls that a success unless a whole
/// block of 64 KB is missing. Since version 10.7 it also tells that there was
/// nothing at all.
#[tokio::test]
async fn copy_data_rarely_tells_that_the_source_is_too_short() {
    let (folder, server) = server(|_| {});
    fs::write(folder.path().join("from"), "0123456789").unwrap();
    let raw = visit(&server).await.raw().await;
    raw.init().await.unwrap();
    let from = open(&raw, "/from", OpenFlags::READ).await;

    for (offset, length, expected) in [
        (5, 10, StatusCode::Ok),
        (10, 10, StatusCode::Ok),
        (5, 200_000, StatusCode::Eof),
    ] {
        let flags = OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE;
        let to = open(&raw, "/to", flags).await;
        let answer = copy_data(&raw, (&from, offset, length), (&to, 0)).await;
        assert_eq!(answer, expected, "{length} from {offset}");
        raw.close(to).await.unwrap();
        let copy = fs::read(folder.path().join("to")).unwrap();
        assert_eq!(copy, b"0123456789"[offset as usize..]);
    }
}

#[tokio::test]
async fn an_old_server_does_not_know_copy_data() {
    let (folder, server) = server(|o| o.no_copy_data = true);
    fs::write(folder.path().join("from"), "x").unwrap();
    let raw = visit(&server).await.raw().await;

    assert!(
        !raw.init()
            .await
            .unwrap()
            .extensions
            .contains_key("copy-data")
    );
    let from = open(&raw, "/from", OpenFlags::READ).await;
    let to = open(&raw, "/to", OpenFlags::CREATE | OpenFlags::WRITE).await;
    let answer = copy_data(&raw, (&from, 0, 0), (&to, 0)).await;
    assert_eq!(answer, StatusCode::OpUnsupported);
}

#[tokio::test]
async fn a_server_without_sftp_refuses_it() {
    let (_folder, server) = server(|o| o.no_sftp = true);
    let visit = visit(&server).await;

    let mut channel = visit.ssh.channel_open_session().await.unwrap();
    channel.request_subsystem(true, "sftp").await.unwrap();

    let refused = loop {
        match timeout(SOON, channel.wait()).await.unwrap() {
            Some(ChannelMsg::Failure) => break true,
            Some(ChannelMsg::Success) | None => break false,
            Some(_) => {}
        }
    };
    assert!(refused);
}

#[tokio::test]
async fn login_noise_comes_in_front_of_sftp() {
    let (_folder, server) = server(|o| o.banner_noise = true);
    let mut stream = visit(&server).await.channel().await;

    let mut noise = [0; 24];
    timeout(SOON, stream.read_exact(&mut noise))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(&noise, b"Welcome to test-server\r\n");
    RawSftpSession::new(stream).init().await.unwrap();
}

// ------------------------------------------------------------------ helpers

/// The folder comes first so that it goes last, after the server has closed its
/// files.
fn server(change: impl FnOnce(&mut TestServerOptions)) -> (TempDir, TestServer) {
    let folder = tempfile::tempdir().unwrap();
    let mut options = TestServerOptions::new(folder.path());
    change(&mut options);
    (folder, TestServer::start(options))
}

struct Visit {
    ssh: client::Handle<Visitor>,
    fingerprint: String,
}

/// Takes any host key and remembers its fingerprint.
struct Visitor(Arc<Mutex<String>>);

impl client::Handler for Visitor {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, russh::Error> {
        if let PublicKeyOrCertificate::PublicKey { key, .. } = key {
            *self.0.lock().unwrap() = key.fingerprint(HashAlg::Sha256).to_string();
        }
        Ok(true)
    }
}

async fn connect(server: &TestServer) -> Visit {
    let seen = Arc::new(Mutex::new(String::new()));
    let ssh = timeout(
        SOON,
        client::connect(
            Arc::default(),
            ("127.0.0.1", server.port),
            Visitor(seen.clone()),
        ),
    )
    .await
    .expect("the server answers")
    .expect("the server speaks SSH");
    let fingerprint = seen.lock().unwrap().clone();
    Visit { ssh, fingerprint }
}

/// Connects and enters a server that lets everybody in.
async fn visit(server: &TestServer) -> Visit {
    let mut visit = connect(server).await;
    assert!(
        visit
            .ssh
            .authenticate_none("tester")
            .await
            .unwrap()
            .success()
    );
    visit
}

impl Visit {
    async fn channel(&self) -> russh::ChannelStream<client::Msg> {
        let channel = self.ssh.channel_open_session().await.unwrap();
        channel.request_subsystem(true, "sftp").await.unwrap();
        channel.into_stream()
    }

    async fn raw(&self) -> RawSftpSession {
        RawSftpSession::new(self.channel().await)
    }

    async fn sftp(&self) -> SftpSession {
        timeout(SOON, SftpSession::new(self.channel().await))
            .await
            .unwrap()
            .unwrap()
    }
}

/// Nobody else has the file open.
fn is_free(file: &Path) -> bool {
    let mut options = fs::OpenOptions::new();
    options.read(true).share_mode(0).open(file).is_ok()
}

async fn names(sftp: &SftpSession, folder: &str) -> Vec<String> {
    let mut names: Vec<String> = sftp
        .read_dir(folder)
        .await
        .unwrap()
        .map(|entry| entry.file_name().to_string())
        .collect();
    names.sort();
    names
}

async fn open(raw: &RawSftpSession, path: &str, flags: OpenFlags) -> Vec<u8> {
    let reply = raw
        .open(path, flags, FileAttributes::empty())
        .await
        .unwrap();
    reply.handle.as_bytes().to_vec()
}

/// The values go out in the order of the SFTP draft: where to read (handle,
/// offset, length), then where to write (handle, offset).
async fn copy_data(raw: &RawSftpSession, from: (&[u8], u64, u64), to: (&[u8], u64)) -> StatusCode {
    let mut data = Vec::new();
    data.extend((from.0.len() as u32).to_be_bytes());
    data.extend(from.0);
    data.extend(from.1.to_be_bytes());
    data.extend(from.2.to_be_bytes());
    data.extend((to.0.len() as u32).to_be_bytes());
    data.extend(to.0);
    data.extend(to.1.to_be_bytes());
    match raw.extended("copy-data", data).await.unwrap() {
        Packet::Status(status) => status.status_code,
        other => panic!("not a status: {other:?}"),
    }
}

fn list(methods: &MethodSet) -> Vec<MethodKind> {
    methods.iter().copied().collect()
}

fn offered(answer: AuthResult) -> Vec<MethodKind> {
    match answer {
        AuthResult::Failure {
            remaining_methods, ..
        } => list(&remaining_methods),
        AuthResult::Success => panic!("let in without a question"),
    }
}

async fn ask(ssh: &mut client::Handle<Visitor>) -> Vec<String> {
    match ssh
        .authenticate_keyboard_interactive_start("tester", None)
        .await
        .unwrap()
    {
        Interactive::InfoRequest { prompts, .. } => prompts.into_iter().map(|p| p.prompt).collect(),
        other => panic!("no question: {other:?}"),
    }
}

async fn answer_with(ssh: &mut client::Handle<Visitor>, answer: &str) -> bool {
    let answer = ssh
        .authenticate_keyboard_interactive_respond(vec![answer.into()])
        .await
        .unwrap();
    matches!(answer, Interactive::Success)
}
