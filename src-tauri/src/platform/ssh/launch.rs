//! ssh.exe as the way to a server: finding it, its arguments, and starting it
//! without a window so that it ends with the app.
use super::{
    askpass::{Asking, PIPE_ENV, Question},
    failure::classify,
    installed::find_ssh,
    pipe::{OwnerOnly, for_child},
};
use crate::{
    domain::{
        Fault, FaultCode,
        remote::{SavedServer, ServerAuth, ServerName},
    },
    platform::worker_job::WorkerJob,
};
use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    net::windows::named_pipe::NamedPipeServer,
    process::{Child, Command},
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SshTarget {
    /// A name in the ssh config. ssh.exe knows the rest.
    ConfigHost(ServerName),
    Saved(SavedServer),
}

impl SshTarget {
    pub fn name(&self) -> &ServerName {
        match self {
            Self::ConfigHost(name) => name,
            Self::Saved(server) => &server.name,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginMode {
    /// Without a person. `saved` when there is a stored password to give.
    Silent { saved: bool },
    /// Questions go to the person.
    Ask,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteRun {
    Sftp,
    /// A shell that reads its commands from the stream.
    Shell,
}

/// Everything that comes from a name stands after `--` or behind its own
/// option, so ssh.exe cannot take it for another one.
pub fn ssh_arguments(target: &SshTarget, mode: LoginMode, run: RemoteRun) -> Vec<OsString> {
    let mut arguments: Vec<OsString> = Vec::new();
    let mut add = |more: &[&str]| arguments.extend(more.iter().map(OsString::from));
    add(&["-T", "-x", "-a"]);
    // Less would leave out why a server did not answer, and the config may ask
    // for much more.
    add(&["-o", "LogLevel=INFO"]);
    add(&["-o", "ServerAliveInterval=15"]);
    add(&["-o", "ServerAliveCountMax=3"]);
    add(&["-o", "ConnectTimeout=15"]);
    // Nothing from the config that is not needed for files.
    add(&["-o", "ClearAllForwardings=yes"]);
    add(&["-o", "PermitLocalCommand=no"]);
    add(&["-o", "RemoteCommand=none"]);
    add(&["-o", "ControlMaster=no"]);
    if let LoginMode::Silent { saved } = mode {
        // Windows shows a window of its own for a security key.
        add(&["-o", "SecurityKeyProvider=none"]);
        add(match saved {
            false => &["-o", "BatchMode=yes"],
            // BatchMode would also keep the stored password from being asked for.
            true => &["-o", "NumberOfPasswordPrompts=1"],
        });
    }
    let (own, host) = own_arguments(target);
    own.iter().for_each(|argument| add(&[argument]));
    match run {
        RemoteRun::Sftp => add(&["-s", "--", host, "sftp"]),
        RemoteRun::Shell => add(&["--", host, "sh", "-s"]),
    }
    arguments
}

/// What the server itself brings, and the name to put behind `--`.
pub(super) fn own_arguments(target: &SshTarget) -> (Vec<String>, &str) {
    let server = match target {
        SshTarget::ConfigHost(name) => return (Vec::new(), name.as_str()),
        SshTarget::Saved(server) => server,
    };
    let port = server.port.to_string();
    let mut arguments = vec!["-p", &port, "-l", &server.user];
    match &server.auth {
        ServerAuth::Auto => {}
        ServerAuth::Password => arguments.extend([
            "-o",
            "PreferredAuthentications=password,keyboard-interactive",
        ]),
        ServerAuth::KeyFile { path } => {
            arguments.extend(["-i", path, "-o", "IdentitiesOnly=yes"]);
        }
    }
    let arguments = arguments.into_iter().map(str::to_owned).collect();
    (arguments, &server.host)
}

/// Where ssh.exe really goes for a target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedTarget {
    pub user: String,
    pub host: String,
    /// The name ssh.exe shows instead of the host, and under which it looks for
    /// the host key (`HostKeyAlias`).
    pub alias: Option<String>,
    pub port: u16,
}

impl ResolvedTarget {
    /// Who logs in where, as a person writes it.
    pub fn address(&self) -> String {
        let Self {
            user, host, port, ..
        } = self;
        match (port, host.contains(':')) {
            (22, _) => format!("{user}@{host}"),
            (_, true) => format!("{user}@[{host}]:{port}"),
            (_, false) => format!("{user}@{host}:{port}"),
        }
    }

    /// Whom a stored password is for. Any other login does not get it.
    pub fn identity(&self) -> String {
        let address = Self {
            host: self.host.to_ascii_lowercase(),
            ..self.clone()
        }
        .address();
        match &self.alias {
            None => address,
            Some(alias) => format!("{address} ({alias})"),
        }
    }

    /// The same for everybody who logs in there.
    pub fn machine(&self) -> String {
        format!("{}:{}", self.host.to_ascii_lowercase(), self.port)
    }

    /// Reads the settings that `ssh -G` prints, one per line.
    fn parse(settings: &str) -> Option<Self> {
        let find = |name: &str| {
            settings.lines().find_map(|line| {
                let (key, value) = line.trim_end().split_once(' ')?;
                key.eq_ignore_ascii_case(name).then_some(value)
            })
        };
        let alias = find("hostkeyalias").filter(|alias| !alias.eq_ignore_ascii_case("none"));
        Some(Self {
            user: find("user")?.to_owned(),
            host: find("hostname")?.to_owned(),
            alias: alias.map(str::to_owned),
            port: find("port")?.parse().ok()?,
        })
    }
}

/// The ssh.exe of this PC, and the helper that brings its questions here.
#[derive(Clone, Debug)]
pub struct SshClient {
    program: PathBuf,
    helper: PathBuf,
    options: Vec<OsString>,
}

impl SshClient {
    /// `helper` is `projectpane-read-worker.exe` beside the app.
    pub fn installed(helper: PathBuf) -> Result<Self, Fault> {
        Ok(Self {
            program: find_ssh()?,
            helper,
            options: Vec::new(),
        })
    }

    /// Options that go before all others and so win over them. The tests use
    /// this to stay away from the config, the known hosts and the agent of
    /// whoever runs them.
    #[must_use]
    pub fn with_options(mut self, options: Vec<OsString>) -> Self {
        self.options = options;
        self
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&self.options).kill_on_drop(true);
        // Where a terminal starts it, and not where the app was started.
        if let Some(home) = env::home_dir().filter(|home| home.is_dir()) {
            command.current_dir(home);
        }
        command
    }

    /// Asks ssh.exe itself, as only it understands every line of a config.
    pub async fn resolve(&self, target: &SshTarget) -> Result<ResolvedTarget, Fault> {
        let mut command = self.command();
        command
            .arg("-G")
            .args(ssh_arguments(target, LoginMode::Ask, RemoteRun::Sftp))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // A `Match exec` in the config may start programs.
        let job = WorkerJob::new()?;
        let child = job.spawn(&mut command)?;
        let output = timeout(Duration::from_secs(15), child.wait_with_output())
            .await
            .map_err(|_| Fault::new(FaultCode::Timeout))??;
        ResolvedTarget::parse(&String::from_utf8_lossy(&output.stdout))
            .ok_or(Fault::new(FaultCode::SshConfigInvalid))
    }

    /// Starts ssh.exe. Everything it asks until the login is done goes to
    /// `questions`.
    pub async fn open(
        &self,
        target: &SshTarget,
        mode: LoginMode,
        run: RemoteRun,
        questions: mpsc::Sender<Question>,
    ) -> Result<SshStream, Fault> {
        // ssh.exe would only warn, and try the keys in ~/.ssh instead.
        if let SshTarget::Saved(SavedServer {
            auth: ServerAuth::KeyFile { path },
            ..
        }) = target
            && !Path::new(path).is_file()
        {
            return Err(Fault::new(FaultCode::KeyFileMissing));
        }
        let job = Arc::new(WorkerJob::new()?);
        let security = Arc::new(OwnerOnly::new()?);
        let asking = Asking::start(job.clone(), security.clone(), questions)?;
        let (to_child, stdin) = for_child(&security, true).await?;
        let (from_child, stdout) = for_child(&security, false).await?;

        let mut command = self.command();
        command
            .args(ssh_arguments(target, mode, run))
            .env(PIPE_ENV, &asking.pipe)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("DISPLAY", "1")
            .env(FD_STATE, STDIO_OVERLAPPED)
            .stdin(stdin)
            .stdout(stdout)
            .stderr(Stdio::piped());
        self.name_helper(&mut command)?;
        let mut child = job.spawn(&mut command)?;
        // Our copies of its ends go, or its end would not be noticed.
        drop(command);
        let errors = child.stderr.take().ok_or(Fault::new(FaultCode::IoError))?;
        Ok(SshStream {
            reader: from_child,
            writer: to_child,
            end: SshEnd {
                process: child.id().unwrap_or(0),
                child,
                errors: tokio::spawn(read_errors(errors)),
                asking: Some(asking),
                job,
            },
        })
    }

    /// ssh.exe reads `SSH_ASKPASS` in the code page of Windows but takes it for
    /// UTF-8, so a path with other letters is not found. The bare file name
    /// has none, and Windows looks it up in `PATH`, where every letter works.
    /// First it looks beside ssh.exe, in the home folder and in its own folders.
    /// Only this user or an administrator can put a program there.
    fn name_helper(&self, command: &mut Command) -> Result<(), Fault> {
        let missing = || Fault::new(FaultCode::WorkerUnavailable);
        let name = self.helper.file_name().ok_or_else(missing)?;
        let folder = self.helper.parent().ok_or_else(missing)?;
        let old = env::var_os("PATH").unwrap_or_default();
        // Before the other folders of `PATH`.
        let folders = std::iter::once(folder.to_owned()).chain(env::split_paths(&old));
        let path = env::join_paths(folders).map_err(|_| missing())?;
        command.env("SSH_ASKPASS", name).env("PATH", path);
        Ok(())
    }
}

/// ssh.exe reads a pipe from any ordinary program 2 KB at a time, which makes
/// uploads ten times slower. The programs of OpenSSH tell each other in this
/// variable that a pipe can do overlapped IO, and then it reads up to 100 KB.
/// Nothing documents this: where it means nothing, uploads are only slow.
const FD_STATE: &str = "c28fc6f98a2c44abbbd89d6a3037d0d9_POSIX_FD_STATE";
/// `struct std_fd_state` in base64: no further handles, stdin and stdout of
/// type 2 (overlapped), stderr of type 3 (plain).
const STDIO_OVERLAPPED: &str = "AAAAAAICAwA=";

pub struct SshStream {
    pub reader: NamedPipeServer,
    pub writer: NamedPipeServer,
    pub end: SshEnd,
}

/// Holds ssh.exe. It ends, with all it started, when this is dropped.
pub struct SshEnd {
    pub process: u32,
    child: Child,
    errors: JoinHandle<String>,
    asking: Option<Asking>,
    job: Arc<WorkerJob>,
}

impl Drop for SshEnd {
    fn drop(&mut self) {
        self.job.end();
    }
}

impl SshEnd {
    /// No question is expected any more.
    pub fn logged_in(&mut self) {
        self.asking = None;
    }

    /// Waits until ssh.exe has ended by itself, and gives its exit code.
    pub async fn ended(&mut self) -> Option<i32> {
        self.child.wait().await.ok()?.code()
    }

    /// Why ssh.exe ended. Its streams are closed already, so it is about to.
    pub async fn reason(mut self) -> FaultCode {
        let exit = timeout(SOON, self.ended()).await;
        // Another one for a jump host may still hold the end of the pipe.
        self.job.end();
        let errors = timeout(SOON, &mut self.errors).await;
        let errors = errors.ok().and_then(Result::ok).unwrap_or_default();
        match (classify(&errors), exit) {
            // The server let us in, but its SFTP program ended at once.
            (FaultCode::RemoteDisconnected, Ok(Some(code))) if code != OWN_FAILURE => {
                FaultCode::SftpUnavailable
            }
            (code, _) => code,
        }
    }
}

const SOON: Duration = Duration::from_secs(5);
/// The exit code for errors of ssh.exe itself. Any other one is from the
/// program on the server.
const OWN_FAILURE: i32 = 255;
const MAX_ERROR_BYTES: usize = 64 * 1024;

/// Reads to the end. The last words tell why it ended, so those are kept.
async fn read_errors(mut errors: impl AsyncRead + Unpin) -> String {
    let mut kept = Vec::new();
    let mut buffer = [0; 4096];
    while let Ok(length @ 1..) = errors.read(&mut buffer).await {
        kept.extend_from_slice(&buffer[..length]);
        if kept.len() > 2 * MAX_ERROR_BYTES {
            kept.drain(..kept.len() - MAX_ERROR_BYTES);
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMON: &str = "-T -x -a -o LogLevel=INFO -o ServerAliveInterval=15 \
        -o ServerAliveCountMax=3 -o ConnectTimeout=15 -o ClearAllForwardings=yes \
        -o PermitLocalCommand=no -o RemoteCommand=none -o ControlMaster=no";
    const SILENT: LoginMode = LoginMode::Silent { saved: false };

    fn arguments(target: &SshTarget, mode: LoginMode, run: RemoteRun) -> String {
        let arguments = ssh_arguments(target, mode, run);
        let arguments: Vec<_> = arguments
            .iter()
            .map(|text| text.to_str().unwrap())
            .collect();
        let arguments = arguments.join(" ");
        let own = arguments.strip_prefix(COMMON).expect(&arguments);
        own.trim_start().to_owned()
    }

    fn config(name: &str) -> SshTarget {
        SshTarget::ConfigHost(ServerName::parse(name).unwrap())
    }

    fn saved(auth: ServerAuth) -> SshTarget {
        SshTarget::Saved(SavedServer {
            name: ServerName::parse("web").unwrap(),
            host: "db.example.com".into(),
            port: 2222,
            user: "deploy".into(),
            start_path: String::new(),
            auth,
        })
    }

    #[test]
    fn an_address_shows_the_port_only_when_it_is_another_one() {
        for (host, port, wanted) in [
            ("db.example.com", 22, "deploy@db.example.com"),
            ("db.example.com", 2222, "deploy@db.example.com:2222"),
            ("::1", 22, "deploy@::1"),
            ("::1", 2222, "deploy@[::1]:2222"),
        ] {
            let target = ResolvedTarget {
                user: "deploy".into(),
                host: host.into(),
                alias: None,
                port,
            };
            assert_eq!(target.address(), wanted);
        }
    }

    #[test]
    fn a_stored_password_is_for_one_login_at_one_address() {
        let target = ResolvedTarget {
            user: "Deploy".into(),
            host: "DB.example.com".into(),
            alias: None,
            port: 2222,
        };
        assert_eq!(target.identity(), "Deploy@db.example.com:2222");
        // The host key of another name can be the one of another computer.
        let alias = ResolvedTarget {
            alias: Some("main".into()),
            ..target
        };
        assert_eq!(alias.identity(), "Deploy@db.example.com:2222 (main)");
    }

    #[test]
    fn arguments_never_let_a_name_become_an_option() {
        assert_eq!(
            arguments(&config("web"), SILENT, RemoteRun::Sftp),
            "-o SecurityKeyProvider=none -o BatchMode=yes -s -- web sftp"
        );
        assert_eq!(
            arguments(&config("web"), LoginMode::Ask, RemoteRun::Shell),
            "-- web sh -s"
        );
    }

    #[test]
    fn a_stored_password_is_tried_once() {
        // BatchMode would keep ssh.exe from asking for it.
        let mode = LoginMode::Silent { saved: true };
        assert_eq!(
            arguments(&config("web"), mode, RemoteRun::Sftp),
            "-o SecurityKeyProvider=none -o NumberOfPasswordPrompts=1 -s -- web sftp"
        );
    }

    #[test]
    fn a_saved_server_brings_its_address_and_its_way_to_log_in() {
        for (auth, wanted) in [
            (ServerAuth::Auto, ""),
            (
                ServerAuth::Password,
                "-o PreferredAuthentications=password,keyboard-interactive ",
            ),
            (
                ServerAuth::KeyFile {
                    path: r"C:\my keys\id".into(),
                },
                r"-i C:\my keys\id -o IdentitiesOnly=yes ",
            ),
        ] {
            assert_eq!(
                arguments(&saved(auth), LoginMode::Ask, RemoteRun::Sftp),
                format!("-p 2222 -l deploy {wanted}-s -- db.example.com sftp")
            );
        }
    }

    #[test]
    fn the_settings_of_ssh_tell_where_it_goes() {
        let settings = "host web\r\nuser deploy\r\nhostname db.example.com\r\nport 2222\r\n\
            addressfamily any\r\nidentityfile ~/.ssh/id_ed25519\r\n";
        let target = ResolvedTarget {
            user: "deploy".into(),
            host: "db.example.com".into(),
            alias: None,
            port: 2222,
        };
        let parse = |more: &str| ResolvedTarget::parse(&format!("{settings}{more}"));
        assert_eq!(parse(""), Some(target.clone()));
        assert_eq!(parse("hostkeyalias none\r\n"), Some(target));
        assert_eq!(
            parse("hostkeyalias main-db\r\n").unwrap().alias.as_deref(),
            Some("main-db")
        );
        assert_eq!(ResolvedTarget::parse(""), None);
        assert_eq!(ResolvedTarget::parse("user deploy\r\nport 22\r\n"), None);
    }

    #[tokio::test]
    async fn the_last_words_of_ssh_are_kept() {
        let mut said = "x".repeat(5 * MAX_ERROR_BYTES);
        said.push('끝');
        let kept = read_errors(said.as_bytes()).await;
        assert!(kept.ends_with("x끝"));
        assert!((MAX_ERROR_BYTES..3 * MAX_ERROR_BYTES).contains(&kept.len()));
    }
}
