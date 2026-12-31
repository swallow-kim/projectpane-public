//! An SSH server with SFTP for the tests. Every test starts its own; it serves
//! one folder on 127.0.0.1 and ends when its value is dropped.
//!
//! A small relay stands between the client and the server. It holds the bytes
//! back (`latency`, `rate`), swallows the answers (`stall`) or cuts the line
//! (`drop_connections`).

// Each test file uses a part of this.
#![allow(dead_code)]

use std::{
    collections::HashMap,
    fs,
    future::pending,
    io,
    os::windows::fs::FileExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
    vec,
};

use russh::{
    Channel, ChannelId, MethodKind,
    keys::{Algorithm, HashAlg, PrivateKey, PublicKey, key::safe_rng, load_public_key},
    server::{
        self, Auth, ChannelOpenHandle, Msg, PublicKeyOffer, Response, Session, VerifiedPublicKey,
    },
};
use russh_sftp::protocol::{
    Attrs, Data, ExtendedReply, File, FileAttributes, Handle, Name, OpenFlags, Packet, SftpHandle,
    SftpString, Status, StatusCode, Version,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream},
    net::{TcpListener, TcpStream},
    sync::{Semaphore, mpsc, oneshot, watch},
};
use windows_sys::Win32::Media::timeBeginPeriod;

pub enum Login {
    /// Everybody gets in without a question.
    Open,
    Password(&'static str),
    /// A file with the public key that gets in.
    Key(PathBuf),
    /// Asks for the code once the password is right.
    PasswordThenOtp(&'static str, &'static str),
    /// Takes the password by both methods, as many servers do.
    PasswordOrInteractive(&'static str),
    /// Asks for both in one go, and does not say which of them was wrong.
    InteractiveWithOtp(&'static str, &'static str),
}

pub struct TestServerOptions {
    pub login: Login,
    /// The login script prints a line in front of the SFTP answers.
    pub banner_noise: bool,
    pub no_sftp: bool,
    pub no_copy_data: bool,
    /// The way there and back together.
    pub latency: Duration,
    /// Bytes per second in each direction, for all connections together.
    pub rate: Option<u64>,
    /// Where a login starts.
    pub home: &'static [u8],
    pub root: PathBuf,
}

impl TestServerOptions {
    /// Everything works, nobody has to log in and the line is fast.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            login: Login::Open,
            banner_noise: false,
            no_sftp: false,
            no_copy_data: false,
            latency: Duration::ZERO,
            rate: None,
            home: b"/",
            root: root.into(),
        }
    }
}

/// An entry that need not be on the disk: one that Windows cannot hold, or one
/// of very many.
#[derive(Clone)]
pub struct Shown {
    name: Vec<u8>,
    /// With the bits for the type.
    mode: u32,
    /// For a link the mode of what it leads to, if there is something.
    target: Option<u32>,
}

impl Shown {
    pub fn new(name: impl AsRef<[u8]>, mode: u32) -> Self {
        Self {
            name: name.as_ref().to_vec(),
            mode,
            target: Some(mode),
        }
    }

    pub fn link(name: &str, target: Option<u32>) -> Self {
        Self {
            target,
            ..Self::new(name, 0o120_777)
        }
    }
}

fn with_mode(mode: u32) -> FileAttributes {
    FileAttributes {
        size: Some(0),
        permissions: Some(mode),
        mtime: Some(1_700_000_000),
        atime: Some(1_700_000_000),
        ..FileAttributes::empty()
    }
}

pub struct TestServer {
    pub port: u16,
    /// Of the first host key, the way ssh.exe shows it.
    pub fingerprint: String,
    shared: Arc<Shared>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl TestServer {
    pub fn start(mut options: TestServerOptions) -> Self {
        // This form of a path begins with \\?\, and behind that Windows takes
        // names as they are, also `NUL` and `name.`.
        options.root = fs::canonicalize(&options.root).expect("a folder to serve");
        if options.rate.is_some() || !options.latency.is_zero() {
            // Windows rounds a sleep up to 15 ms otherwise.
            unsafe { timeBeginPeriod(1) };
        }
        let host_key = new_key();
        let fingerprint = host_key.public_key().fingerprint(HashAlg::Sha256);
        let key = match &options.login {
            Login::Key(file) => Some(load_public_key(file).expect("a public key")),
            _ => None,
        };
        let shared = Arc::new(Shared {
            key,
            host_key: Mutex::new(host_key),
            lines: Mutex::default(),
            visits: AtomicUsize::new(0),
            up: Throttle::new(options.rate),
            down: Throttle::new(options.rate),
            shown: Mutex::default(),
            hangs_at: Mutex::default(),
            fails_after_the_end: AtomicBool::new(false),
            requests: Mutex::default(),
            passwords: AtomicUsize::new(0),
            next_password: Mutex::default(),
            offered_keys: Mutex::default(),
            largest_piece: AtomicUsize::new(0),
            options,
        });

        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (stop, stopped) = oneshot::channel();
        // The runtime ends on its own thread, which waits there until every
        // connection is gone and every file closed.
        let thread = thread::spawn({
            let shared = shared.clone();
            move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(async {
                    tokio::select! {
                        () = accept(TcpListener::from_std(listener).unwrap(), shared) => {}
                        _ = stopped => {}
                    }
                });
            }
        });
        Self {
            port,
            fingerprint: fingerprint.to_string(),
            shared,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    /// New connections are shown another host key.
    pub fn rotate_host_key(&self) {
        *self.shared.host_key.lock().unwrap() = new_key();
    }

    /// Cuts the connections there are. New ones work.
    pub fn drop_connections(&self) {
        self.shared.set_lines(Line::Cut);
    }

    /// The connections there are stay open, but no answer comes through any
    /// more. New ones work.
    pub fn stall(&self) {
        self.shared.set_lines(Line::Silent);
    }

    /// Hangs up without a word when the next password arrives, right or wrong.
    pub fn hang_up_on_the_next_password(&self) {
        *self.shared.next_password.lock().unwrap() = Some(Turn::HangUp);
    }

    /// Turns down the next password, also the right one, as some servers do for
    /// a second login.
    pub fn refuse_the_next_password(&self) {
        *self.shared.next_password.lock().unwrap() = Some(Turn::Refuse);
    }

    /// Says nothing at all about the next password.
    pub fn leave_the_next_password_unanswered(&self) {
        *self.shared.next_password.lock().unwrap() = Some(Turn::Wait);
    }

    /// Shows these too in the folder. It need not be on the disk itself then.
    pub fn show(&self, folder: &str, entries: Vec<Shown>) {
        let mut shown = self.shared.shown.lock().unwrap();
        shown.insert(folder.to_owned(), entries.into());
    }

    /// Whoever asks what is at `path`, or for the folder there, waits for ever,
    /// as behind a mount whose own server is gone. So does all that is asked
    /// after it on the same connection.
    pub fn hang_at(&self, path: &str) {
        *self.shared.hangs_at.lock().unwrap() = path.to_owned();
    }

    /// Fails when it is asked for more names after it has said that a folder
    /// has no more.
    pub fn fail_after_the_end(&self) {
        self.shared
            .fails_after_the_end
            .store(true, Ordering::SeqCst);
    }

    /// The SFTP requests so far, as `<operation> <path>`. An operation on an
    /// open file or folder has the path it was opened with.
    pub fn requests(&self) -> Vec<String> {
        self.shared.requests.lock().unwrap().clone()
    }

    /// How many passwords arrived, right or wrong. Codes do not count.
    pub fn passwords(&self) -> usize {
        self.shared.passwords.load(Ordering::SeqCst)
    }

    /// The kinds of the keys that clients had, also of those that it did not
    /// take.
    pub fn offered_keys(&self) -> Vec<String> {
        self.shared.offered_keys.lock().unwrap().clone()
    }

    /// How many clients are connected now.
    pub fn connections(&self) -> usize {
        let lines = self.shared.lines.lock().unwrap();
        lines.iter().filter(|line| !line.is_closed()).count()
    }

    /// How many clients have connected so far.
    pub fn visits(&self) -> usize {
        self.shared.visits.load(Ordering::SeqCst)
    }

    /// The most bytes a client sent in one piece.
    pub fn largest_piece(&self) -> usize {
        self.shared.largest_piece.load(Ordering::SeqCst)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        drop(self.stop.take());
        let ended = self.thread.take().unwrap().join();
        if !thread::panicking() {
            ended.expect("the test server works");
        }
    }
}

pub fn new_key() -> PrivateKey {
    PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).unwrap()
}

struct Shared {
    options: TestServerOptions,
    key: Option<PublicKey>,
    host_key: Mutex<PrivateKey>,
    lines: Mutex<Vec<watch::Sender<Line>>>,
    visits: AtomicUsize,
    up: Throttle,
    down: Throttle,
    /// By the path of the folder.
    shown: Mutex<HashMap<String, Arc<[Shown]>>>,
    hangs_at: Mutex<String>,
    fails_after_the_end: AtomicBool,
    requests: Mutex<Vec<String>>,
    passwords: AtomicUsize,
    next_password: Mutex<Option<Turn>>,
    offered_keys: Mutex<Vec<String>>,
    largest_piece: AtomicUsize,
}

#[derive(Clone, Copy, PartialEq)]
enum Turn {
    HangUp,
    Refuse,
    Wait,
}

impl Shared {
    fn set_lines(&self, state: Line) {
        for line in self.lines.lock().unwrap().iter() {
            let _ = line.send(state);
        }
    }

    fn log(&self, operation: &str, path: &str) {
        self.requests
            .lock()
            .unwrap()
            .push(format!("{operation} {path}"));
    }

    fn shown_in(&self, folder: &str) -> Option<Arc<[Shown]>> {
        self.shown.lock().unwrap().get(folder).cloned()
    }
}

// ----------------------------------------------------------------- the line

#[derive(Clone, Copy, PartialEq)]
enum Line {
    Open,
    Silent,
    Cut,
}

async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    loop {
        let Ok((client, _)) = listener.accept().await else {
            continue;
        };
        let (line, state) = watch::channel(Line::Open);
        {
            let mut lines = shared.lines.lock().unwrap();
            lines.retain(|line| !line.is_closed());
            lines.push(line);
            shared.visits.fetch_add(1, Ordering::SeqCst);
        }
        let (near, far) = tokio::io::duplex(1 << 20);
        tokio::spawn(relay(client, near, state, shared.clone()));
        tokio::spawn(serve(far, shared.clone()));
    }
}

async fn relay(
    mut client: TcpStream,
    server: DuplexStream,
    mut line: watch::Receiver<Line>,
    shared: Arc<Shared>,
) {
    let _ = client.set_nodelay(true);
    let delay = shared.options.latency / 2;
    let (client_read, client_write) = client.split();
    let (server_read, server_write) = tokio::io::split(server);
    let up = async {
        let said = pump(client_read, server_write, &shared.up, delay, None).await;
        if said.is_ok() {
            // Everything, that is. The answers are still on their way.
            pending::<()>().await;
        }
    };
    let down = pump(
        server_read,
        client_write,
        &shared.down,
        delay,
        Some(line.clone()),
    );
    let cut = tokio::select! {
        () = up => false,
        _ = down => false,
        _ = line.wait_for(|line| *line == Line::Cut) => true,
    };
    if cut {
        // Ends with a reset, which is what a lost line looks like.
        let _ = client.set_zero_linger();
    }
}

async fn pump(
    mut from: impl AsyncRead + Unpin,
    mut to: impl AsyncWrite + Unpin,
    throttle: &Throttle,
    delay: Duration,
    mut line: Option<watch::Receiver<Line>>,
) -> io::Result<()> {
    let (chunk, room) = throttle.buffers(delay);
    let room = Semaphore::new(room);
    let (sender, mut receiver) = mpsc::unbounded_channel::<(Instant, Vec<u8>)>();
    let read = async {
        // Moved in here so that the other half ends with this one.
        let sender = sender;
        loop {
            let mut data = Vec::with_capacity(chunk);
            if from.read_buf(&mut data).await? == 0 {
                return Ok(());
            }
            room.acquire_many(data.len() as u32).await.unwrap().forget();
            let _ = sender.send((throttle.passed(data.len()) + delay, data));
        }
    };
    let write = async {
        while let Some((due, data)) = receiver.recv().await {
            if due > Instant::now() {
                tokio::time::sleep_until(due.into()).await;
            }
            if let Some(line) = &mut line {
                let _ = line.wait_for(|line| *line == Line::Open).await;
            }
            to.write_all(&data).await?;
            room.add_permits(data.len());
        }
        to.shutdown().await
    };
    tokio::try_join!(read, write).map(|_| ())
}

/// One direction of a slow line that all connections share.
struct Throttle {
    rate: Option<u64>,
    free: Mutex<Instant>,
}

impl Throttle {
    fn new(rate: Option<u64>) -> Self {
        Self {
            rate,
            free: Mutex::new(Instant::now()),
        }
    }

    /// How much is read at once, and how much may be on its way. A slow line
    /// has short queues, or one connection would keep the others waiting.
    fn buffers(&self, delay: Duration) -> (usize, usize) {
        match self.rate {
            None => (64 << 10, 64 << 20),
            Some(rate) => {
                let on_the_way = rate as f64 * delay.as_secs_f64();
                (16 << 10, (64 << 10) + 2 * on_the_way as usize)
            }
        }
    }

    /// The moment the last of these bytes is through.
    fn passed(&self, bytes: usize) -> Instant {
        let now = Instant::now();
        let Some(rate) = self.rate else {
            return now;
        };
        let mut free = self.free.lock().unwrap();
        *free = now.max(*free) + Duration::from_secs_f64(bytes as f64 / rate as f64);
        *free
    }
}

// ---------------------------------------------------------------------- SSH

async fn serve(stream: DuplexStream, shared: Arc<Shared>) {
    let mut config = server::Config::default();
    config.keys = vec![shared.host_key.lock().unwrap().clone()];
    // Wrong answers are turned down at once; the tests give many of them.
    config.auth_rejection_time = Duration::ZERO;
    config.inactivity_timeout = None;
    // With the default of 100 this server locks itself up in a download: an SFTP
    // answer waits for the client's window, so nobody takes the requests out of
    // the queue, and once that is full the session waits as well, which is the
    // one that would send the answer.
    config.channel_buffer_size = 1 << 20;
    let connection = Connection {
        shared,
        password_was_right: false,
        waits_for_code: false,
        channels: HashMap::new(),
    };
    if let Ok(session) = server::run_stream(Arc::new(config), stream, connection).await {
        let _ = session.await;
    }
}

struct Connection {
    shared: Arc<Shared>,
    password_was_right: bool,
    waits_for_code: bool,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

impl Connection {
    /// Turned down, with the methods that are left.
    fn refuse(&self, partial_success: bool) -> Auth {
        let methods: &[MethodKind] = match self.shared.options.login {
            Login::Open => &[],
            Login::Password(_) => &[MethodKind::Password],
            Login::Key(_) => &[MethodKind::PublicKey],
            Login::PasswordThenOtp(..) if self.password_was_right => {
                &[MethodKind::KeyboardInteractive]
            }
            Login::PasswordThenOtp(..) => &[MethodKind::Password],
            Login::PasswordOrInteractive(_) => {
                &[MethodKind::Password, MethodKind::KeyboardInteractive]
            }
            Login::InteractiveWithOtp(..) => &[MethodKind::KeyboardInteractive],
        };
        Auth::Reject {
            proceed_with_methods: Some(methods.into()),
            partial_success,
        }
    }

    /// Counts a password, and tells whether it gets a chance.
    async fn count_password(&self) -> Result<bool, russh::Error> {
        self.shared.passwords.fetch_add(1, Ordering::SeqCst);
        let turn = self.shared.next_password.lock().unwrap().take();
        match turn {
            Some(Turn::HangUp) => Err(russh::Error::Disconnect),
            Some(Turn::Wait) => std::future::pending().await,
            turn => Ok(turn.is_none()),
        }
    }

    fn check_key(&self, given: &PublicKey) -> Auth {
        let known = self.shared.key.as_ref();
        if known.is_some_and(|known| known.key_data() == given.key_data()) {
            Auth::Accept
        } else {
            self.refuse(false)
        }
    }
}

fn question(text: &'static str) -> Auth {
    Auth::Partial {
        name: "".into(),
        instructions: "".into(),
        prompts: vec![(text.into(), false)].into(),
    }
}

impl server::Handler for Connection {
    type Error = russh::Error;

    async fn auth_none(&mut self, _: &str) -> Result<Auth, Self::Error> {
        Ok(match self.shared.options.login {
            Login::Open => Auth::Accept,
            _ => self.refuse(false),
        })
    }

    async fn auth_password(&mut self, _: &str, given: &str) -> Result<Auth, Self::Error> {
        if !self.count_password().await? {
            return Ok(self.refuse(false));
        }
        Ok(match self.shared.options.login {
            Login::Password(right) | Login::PasswordOrInteractive(right) if given == right => {
                Auth::Accept
            }
            Login::PasswordThenOtp(right, _) if given == right => {
                self.password_was_right = true;
                self.refuse(true)
            }
            _ => self.refuse(false),
        })
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _: &str,
        _: &str,
        answers: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        let given = answers.map(|mut answers| answers.next().unwrap_or_default());
        Ok(match (&self.shared.options.login, given) {
            (Login::PasswordThenOtp(_, code), given) if self.password_was_right => match given {
                None => question("Verification code: "),
                Some(given) if given == code.as_bytes() => Auth::Accept,
                Some(_) => self.refuse(false),
            },
            (Login::PasswordOrInteractive(_) | Login::InteractiveWithOtp(..), None) => {
                self.waits_for_code = false;
                question("Password: ")
            }
            (Login::InteractiveWithOtp(right, _), Some(given)) if !self.waits_for_code => {
                self.waits_for_code = true;
                self.password_was_right = self.count_password().await? && given == right.as_bytes();
                question("Verification code: ")
            }
            (Login::InteractiveWithOtp(_, code), Some(given)) => {
                if self.password_was_right && given == code.as_bytes() {
                    Auth::Accept
                } else {
                    self.refuse(false)
                }
            }
            (Login::PasswordOrInteractive(right), Some(given)) => {
                if self.count_password().await? && given == right.as_bytes() {
                    Auth::Accept
                } else {
                    self.refuse(false)
                }
            }
            _ => self.refuse(false),
        })
    }

    /// As in sshd, an unknown key is turned down before the client opens it.
    async fn auth_publickey_offered(
        &mut self,
        _: &str,
        offer: PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        let kind = offer.public_key.algorithm().to_string();
        self.shared.offered_keys.lock().unwrap().push(kind);
        Ok(self.check_key(offer.public_key))
    }

    async fn auth_publickey(
        &mut self,
        _: &str,
        given: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        Ok(self.check_key(given.public_key))
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    /// The way over a jump host. It only leads to other servers of the tests.
    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        if host != "127.0.0.1" {
            return Ok(());
        }
        let Ok(mut other) = TcpStream::connect((host, port as u16)).await else {
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut other).await;
        });
        Ok(())
    }

    async fn data(
        &mut self,
        _: ChannelId,
        data: &[u8],
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.shared
            .largest_piece
            .fetch_max(data.len(), Ordering::SeqCst);
        Ok(())
    }

    async fn channel_eof(
        &mut self,
        id: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.close(id)?;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let channel = self.channels.remove(&id);
        let Some(channel) = channel.filter(|_| name == "sftp" && !self.shared.options.no_sftp)
        else {
            session.channel_failure(id)?;
            return Ok(());
        };
        session.channel_success(id)?;
        if self.shared.options.banner_noise {
            session.data(id, "Welcome to test-server\r\n")?;
        }
        let sftp = Sftp {
            shared: self.shared.clone(),
            handles: 0,
            files: HashMap::new(),
            folders: HashMap::new(),
        };
        russh_sftp::server::run(channel.into_stream(), sftp).await;
        Ok(())
    }
}

// --------------------------------------------------------------------- SFTP

/// The numbers of OpenSSH.
const MAX_PACKET: u64 = 262_144;
const MAX_DATA: u64 = 261_120;
const MAX_HANDLES: u64 = 1_019;
const NAMES_PER_REPLY: usize = 100;

struct Sftp {
    shared: Arc<Shared>,
    handles: u64,
    files: HashMap<Vec<u8>, (String, fs::File)>,
    /// `None` in place of the names when it must not be asked for more.
    folders: HashMap<Vec<u8>, (String, Option<vec::IntoIter<File>>)>,
}

impl Sftp {
    /// Writes the request down and finds the file it is about.
    fn find(&self, operation: &str, path: &[u8]) -> Result<PathBuf, StatusCode> {
        let path = absolute(path)?;
        self.shared.log(operation, &path);
        Ok(self.local(&path))
    }

    fn attributes(
        &self,
        operation: &str,
        path: &[u8],
        follow: bool,
    ) -> Result<FileAttributes, StatusCode> {
        let path = absolute(path)?;
        self.shared.log(operation, &path);
        let (folder, name) = path.rsplit_once('/').unwrap();
        let shown = self
            .shared
            .shown_in(if folder.is_empty() { "/" } else { folder });
        let mut shown = shown.iter().flat_map(|shown| shown.iter());
        match shown.find(|shown| shown.name == name.as_bytes()) {
            Some(shown) if follow => shown.target.map(with_mode).ok_or(StatusCode::NoSuchFile),
            Some(shown) => Ok(with_mode(shown.mode)),
            None => attributes(&self.local(&path), follow),
        }
    }

    fn local(&self, path: &str) -> PathBuf {
        self.shared.options.root.join(path[1..].replace('/', r"\"))
    }

    fn handle(&mut self) -> Vec<u8> {
        self.handles += 1;
        self.handles.to_be_bytes().to_vec()
    }

    fn file(&self, operation: &str, handle: &[u8]) -> Result<&fs::File, StatusCode> {
        let (path, file) = self.files.get(handle).ok_or(StatusCode::Failure)?;
        self.shared.log(operation, path);
        Ok(file)
    }

    async fn hang(&self, path: &str) {
        let hangs = *self.shared.hangs_at.lock().unwrap() == path;
        if hangs {
            pending::<()>().await;
        }
    }

    /// Follows OpenSSH 9.0 to 10.6, where a success promises the least. A file
    /// is not copied onto itself, and a length of 0 stands for everything up to
    /// the end.
    fn copy_data(&self, data: &[u8]) -> Result<(), StatusCode> {
        let mut fields = Fields(data);
        let mut next = || {
            Some((
                (fields.bytes()?, fields.number()?, fields.number()?),
                (fields.bytes()?, fields.number()?),
            ))
        };
        let ((from, mut offset, length), (to, mut target)) =
            next().ok_or(StatusCode::BadMessage)?;
        let (from_path, from) = self.files.get(from).ok_or(StatusCode::Failure)?;
        let (to_path, to) = self.files.get(to).ok_or(StatusCode::Failure)?;
        self.shared
            .log("copy-data", &format!("{from_path} {to_path}"));
        if from_path == to_path {
            return Err(StatusCode::Failure);
        }
        let mut left = if length == 0 { u64::MAX } else { length };
        let mut buffer = vec![0; 64 << 10];
        while left > 0 {
            // What is asked for goes off the length, whether it is there or not.
            let most = left.min(buffer.len() as u64) as usize;
            left -= most as u64;
            let n = from.seek_read(&mut buffer[..most], offset).map_err(code)?;
            if n == 0 && length > 0 && left > 0 {
                return Err(StatusCode::Eof);
            }
            if n == 0 {
                break;
            }
            write_at(to, &buffer[..n], target)?;
            offset += n as u64;
            target += n as u64;
        }
        Ok(())
    }
}

struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn bytes(&mut self) -> Option<&'a [u8]> {
        let (length, rest) = self.0.split_first_chunk()?;
        let (bytes, rest) = rest.split_at_checked(u32::from_be_bytes(*length) as usize)?;
        self.0 = rest;
        Some(bytes)
    }

    fn number(&mut self) -> Option<u64> {
        let (number, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(u64::from_be_bytes(*number))
    }
}

/// The path without `.` and `..`. A name that Windows would split is not found,
/// so that no request leaves the served folder.
fn absolute(path: &[u8]) -> Result<String, StatusCode> {
    let path = str::from_utf8(path).map_err(|_| StatusCode::NoSuchFile)?;
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part if part.contains(['\\', ':']) => return Err(StatusCode::NoSuchFile),
            part => parts.push(part),
        }
    }
    Ok(format!("/{}", parts.join("/")))
}

fn attributes(path: &Path, follow: bool) -> Result<FileAttributes, StatusCode> {
    let metadata = if follow {
        fs::metadata(path)
    } else {
        fs::symlink_metadata(path)
    };
    Ok((&metadata.map_err(code)?).into())
}

fn write_at(file: &fs::File, mut data: &[u8], mut offset: u64) -> Result<(), StatusCode> {
    while !data.is_empty() {
        let n = file.seek_write(data, offset).map_err(code)?;
        data = &data[n..];
        offset += n as u64;
    }
    Ok(())
}

fn code(error: io::Error) -> StatusCode {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => StatusCode::NoSuchFile,
        io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    }
}

fn done(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".into(),
        language_tag: "en".into(),
    }
}

impl russh_sftp::server::Handler for Sftp {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, StatusCode> {
        let mut version = Version::new();
        version
            .extensions
            .insert("limits@openssh.com".into(), "1".into());
        if !self.shared.options.no_copy_data {
            version.extensions.insert("copy-data".into(), "1".into());
        }
        Ok(version)
    }

    async fn extended(
        &mut self,
        id: u32,
        request: String,
        data: Vec<u8>,
    ) -> Result<Packet, StatusCode> {
        match request.as_str() {
            "limits@openssh.com" => {
                let limits = [MAX_PACKET, MAX_DATA, MAX_DATA, MAX_HANDLES];
                let data = limits
                    .iter()
                    .flat_map(|limit| limit.to_be_bytes())
                    .collect();
                Ok(Packet::ExtendedReply(ExtendedReply { id, data }))
            }
            "copy-data" if !self.shared.options.no_copy_data => {
                self.copy_data(&data)?;
                Ok(Packet::Status(done(id)))
            }
            _ => Err(StatusCode::OpUnsupported),
        }
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        let path = match path.as_bytes() {
            b"." => self.shared.options.home.to_vec(),
            path => absolute(path)?.into_bytes(),
        };
        self.shared.log("realpath", &String::from_utf8_lossy(&path));
        Ok(Name {
            id,
            files: vec![File::dummy(path)],
        })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let attrs = self.attributes("stat", &path, true)?;
        self.hang(&absolute(&path)?).await;
        Ok(Attrs { id, attrs })
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let attrs = self.attributes("lstat", &path, false)?;
        Ok(Attrs { id, attrs })
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, StatusCode> {
        let metadata = self
            .file("fstat", handle.as_bytes())?
            .metadata()
            .map_err(code)?;
        Ok(Attrs {
            id,
            attrs: (&metadata).into(),
        })
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        let path = absolute(&path)?;
        self.shared.log("opendir", &path);
        self.hang(&path).await;
        let folder = self.local(&path);
        let shown = self.shared.shown_in(&path);
        let mut files = Vec::new();
        for name in [".", ".."] {
            files.push(File::new(name, with_mode(0o040_755)));
        }
        if shown.is_none() || folder.exists() {
            for entry in fs::read_dir(&folder).map_err(code)? {
                let entry = entry.map_err(code)?;
                let metadata = entry.metadata().map_err(code)?;
                files.push(File::new(
                    entry.file_name().to_string_lossy().into_owned(),
                    (&metadata).into(),
                ));
            }
        }
        for shown in shown.iter().flat_map(|shown| shown.iter()) {
            files.push(File::new(shown.name.clone(), with_mode(shown.mode)));
        }
        let handle = self.handle();
        self.folders
            .insert(handle.clone(), (path, Some(files.into_iter())));
        Ok(Handle {
            id,
            handle: handle.into(),
        })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        let (path, folder) = self
            .folders
            .get_mut(handle.as_bytes())
            .ok_or(StatusCode::Failure)?;
        self.shared.log("readdir", path);
        let names = folder.as_mut().ok_or(StatusCode::Failure)?;
        let files: Vec<File> = names.take(NAMES_PER_REPLY).collect();
        if !files.is_empty() {
            return Ok(Name { id, files });
        }
        if self.shared.fails_after_the_end.load(Ordering::SeqCst) {
            *folder = None;
        }
        Err(StatusCode::Eof)
    }

    async fn open(
        &mut self,
        id: u32,
        path: SftpString,
        flags: OpenFlags,
        _: FileAttributes,
    ) -> Result<Handle, StatusCode> {
        let path = absolute(&path)?;
        self.shared.log("open", &path);
        let file = fs::OpenOptions::from(flags)
            .open(self.local(&path))
            .map_err(code)?;
        let handle = self.handle();
        self.files.insert(handle.clone(), (path, file));
        Ok(Handle {
            id,
            handle: handle.into(),
        })
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, StatusCode> {
        let handle = handle.as_bytes();
        let file = self.files.remove(handle).map(|(path, _)| path);
        let folder = self.folders.remove(handle).map(|(path, _)| path);
        self.shared
            .log("close", &file.or(folder).ok_or(StatusCode::Failure)?);
        Ok(done(id))
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, StatusCode> {
        let file = self.file("read", handle.as_bytes())?;
        let mut data = vec![0; u64::from(len).min(MAX_DATA) as usize];
        let mut filled = 0;
        while filled < data.len() {
            match file
                .seek_read(&mut data[filled..], offset + filled as u64)
                .map_err(code)?
            {
                0 => break,
                n => filled += n,
            }
        }
        if filled == 0 {
            return Err(StatusCode::Eof);
        }
        data.truncate(filled);
        Ok(Data { id, data })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, StatusCode> {
        write_at(self.file("write", handle.as_bytes())?, &data, offset)?;
        Ok(done(id))
    }

    async fn remove(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        fs::remove_file(self.find("remove", &path)?).map_err(code)?;
        Ok(done(id))
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: SftpString,
        _: FileAttributes,
    ) -> Result<Status, StatusCode> {
        fs::create_dir(self.find("mkdir", &path)?).map_err(code)?;
        Ok(done(id))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        fs::remove_dir(self.find("rmdir", &path)?).map_err(code)?;
        Ok(done(id))
    }

    /// Never replaces anything, as in OpenSSH.
    async fn rename(
        &mut self,
        id: u32,
        from: SftpString,
        to: SftpString,
    ) -> Result<Status, StatusCode> {
        let (from, to) = (absolute(&from)?, absolute(&to)?);
        self.shared.log("rename", &format!("{from} {to}"));
        let (from, to) = (self.local(&from), self.local(&to));
        if fs::symlink_metadata(&to).is_ok() {
            return Err(StatusCode::Failure);
        }
        fs::rename(from, to).map_err(code)?;
        Ok(done(id))
    }
}
