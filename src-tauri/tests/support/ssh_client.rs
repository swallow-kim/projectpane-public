//! The ssh.exe of Windows for the tests, with a home folder of its own. Nothing
//! of the user's takes part: no config, no known hosts, no agent and no key.

// Each test file uses a part of this.
#![allow(dead_code)]

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use projectpane_core::platform::ssh::launch::SshClient;
use tempfile::TempDir;
use tokio::time::{self, advance, sleep, timeout};

use crate::ssh_server::{Login, TestServer, TestServerOptions};

pub const HELPER: &str = env!("CARGO_BIN_EXE_projectpane-read-worker");
pub const SOON: Duration = Duration::from_secs(30);

/// A folder with an ssh config for `hosts`.
pub fn home(hosts: &str) -> TempDir {
    let home = tempfile::tempdir().unwrap();
    let ssh = home.path().join(".ssh");
    // The first value of a setting counts, so the hosts go in front.
    let config = format!(
        "{hosts}\nHost *\n  UserKnownHostsFile \"{}\"\n  GlobalKnownHostsFile NUL\n  \
         StrictHostKeyChecking accept-new\n  IdentityAgent none\n  IdentityFile none\n",
        ssh.join("known_hosts").display()
    );
    fs::create_dir(&ssh).unwrap();
    fs::write(ssh.join("config"), config).unwrap();
    home
}

pub fn client(home: &Path, helper: PathBuf) -> SshClient {
    let config = home.join(r".ssh\config").into();
    SshClient::installed(helper)
        .expect("the OpenSSH client of Windows")
        .with_options(vec!["-F".into(), config])
}

pub fn server(login: Login) -> TestServer {
    TestServer::start(TestServerOptions {
        login,
        ..Default::default()
    })
}

/// One that renames as OpenSSH does, and one that replaces what has the name.
pub fn both_that_rename() -> [TestServer; 2] {
    [false, true].map(|rename_replaces| {
        let server = TestServer::start(TestServerOptions {
            rename_replaces,
            ..Default::default()
        });
        server.disk().real_is_text = rename_replaces;
        server
    })
}

pub fn host(name: &str, server: &TestServer) -> String {
    let port = server.port;
    format!("Host {name}\n  HostName 127.0.0.1\n  Port {port}\n  User tester\n")
}

/// Asks before it trusts a new host key, as ssh.exe does by default.
pub fn careful_host(name: &str, server: &TestServer) -> String {
    host(name, server) + "  StrictHostKeyChecking ask\n"
}

/// Whom a password for this server is for.
pub fn tester_at(server: &TestServer) -> String {
    format!("tester@127.0.0.1:{}", server.port)
}

/// A new key that only the user can read, and its public half in `id.pub`.
pub fn key_file(folder: &Path, passphrase: &str) -> PathBuf {
    let file = folder.join("id");
    run(Command::new(keygen())
        .args(["-q", "-t", "ed25519", "-N", passphrase, "-f"])
        .arg(&file));
    file
}

pub fn keygen() -> PathBuf {
    let system = std::env::var_os("SystemRoot").unwrap();
    Path::new(&system).join(r"System32\OpenSSH\ssh-keygen.exe")
}

pub fn run(command: &mut Command) {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// Lets the time go by for the app. Everything outside does not notice.
pub async fn time_goes_by(time: Duration) {
    // Whoever is about to wait begins with that.
    sleep(Duration::from_millis(100)).await;
    for _ in 0..time.as_secs() {
        time::pause();
        advance(Duration::from_secs(1)).await;
        time::resume();
        sleep(Duration::from_millis(5)).await;
    }
}

pub async fn until(mut done: impl FnMut() -> bool) {
    let wait = async {
        while !done() {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(SOON, wait).await.expect("it happens soon");
}
