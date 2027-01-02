//! An SSH server with SFTP for the tests. Every test starts its own; it answers
//! on 127.0.0.1, keeps its files in memory and ends when its value is dropped.
//!
//! A small relay stands between the client and the server. It holds the bytes
//! back (`latency`, `rate`), swallows the answers (`stall`) or cuts the line
//! (`drop_connections`).

// Each test file uses a part of this.
#![allow(dead_code)]

#[path = "disk.rs"]
pub mod disk;

use std::{
    collections::HashMap,
    future::pending,
    io,
    ops::Deref,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
    vec,
};

use disk::{Disk, Inode, Node};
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
    task::block_in_place,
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
    pub no_posix_rename: bool,
    /// The usual way to rename a file replaces another one, which OpenSSH
    /// refuses. So do servers that are written in Go or Python.
    pub rename_replaces: bool,
    /// It has none of what only OpenSSH has, and need not do one thing after the
    /// other.
    pub no_openssh: bool,
    pub no_hardlink: bool,
    /// What it does when it should change permissions or times.
    pub changes: Changes,
    /// Its lists tell nothing about a file but its name and the line for people.
    pub bare_lists: bool,
    /// Takes the two paths of a new link the other way round than OpenSSH, as
    /// the draft of the protocol has it.
    pub links_the_other_way: bool,
    /// What it does not tell about files: `size`, `owner`, `mode` or `time`, or
    /// `size when open` or `size by path`.
    pub hides: &'static [&'static str],
    /// The way there and back together.
    pub latency: Duration,
    /// Bytes per second in each direction, for all connections together.
    pub rate: Option<u64>,
    /// Where a login starts.
    pub home: &'static [u8],
    /// Everything seems to belong to them, whoever it belongs to. So it is on
    /// some network disks.
    pub owner: Option<u32>,
    /// A new file is there when it is closed, and one that is there can only be
    /// written anew or added to. So do servers that keep their files in the
    /// storage of a cloud.
    pub stores_at_close: bool,
    /// Whoever reads behind the end of a file gets an answer with nothing in it,
    /// which does not say that this is the end.
    pub no_end: bool,
    /// Its system can only change permissions by following links, so it cannot do
    /// what it offers.
    pub is_old: bool,
    /// It says nothing about the top folder and the names in it.
    pub closed_top: bool,
    /// Nobody is told where links lead.
    pub no_readlink: bool,
    /// Everybody may read a new file, whatever it is asked for.
    pub makes_files_open: bool,
    /// How many files and folders a connection can have open.
    pub handles: u64,
    /// On Windows nobody can tell a junction from a folder.
    pub junctions_look_like_folders: bool,
    /// The folders that other disks begin with.
    pub disks: &'static [&'static str],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Changes {
    Made,
    Refused,
    /// It says that it has made them.
    Ignored,
}

impl TestServerOptions {
    fn is_openssh(&self) -> bool {
        !(self.no_openssh || self.rename_replaces || self.stores_at_close)
    }
}

impl Default for TestServerOptions {
    /// Everything works, nobody has to log in and the line is fast.
    fn default() -> Self {
        Self {
            login: Login::Open,
            banner_noise: false,
            no_sftp: false,
            no_copy_data: false,
            no_posix_rename: false,
            rename_replaces: false,
            no_openssh: false,
            no_hardlink: false,
            changes: Changes::Made,
            bare_lists: false,
            links_the_other_way: false,
            hides: &[],
            latency: Duration::ZERO,
            rate: None,
            home: b"/",
            owner: None,
            stores_at_close: false,
            no_end: false,
            is_old: false,
            closed_top: false,
            no_readlink: false,
            makes_files_open: false,
            handles: MAX_HANDLES,
            junctions_look_like_folders: false,
            disks: &[],
        }
    }
}

/// An entry that is not on the disk, such as one of very many.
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
    pub fn start(options: TestServerOptions) -> Self {
        Self::with(options, Arc::new(Mutex::new(Disk::new())))
    }

    /// Another server that has the disk of this one.
    pub fn beside(&self, options: TestServerOptions) -> Self {
        Self::with(options, self.shared.disk.clone())
    }

    fn with(options: TestServerOptions, disk: Arc<Mutex<Disk>>) -> Self {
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
            is_away: AtomicBool::default(),
            up: Throttle::new(options.rate),
            down: Throttle::new(options.rate),
            disk,
            shown: Mutex::default(),
            strays: Mutex::default(),
            copies_short: AtomicBool::new(false),
            cut_copy: AtomicUsize::new(0),
            left_out_names: Mutex::default(),
            waits: Mutex::default(),
            hangs_at: Mutex::default(),
            unclear: Mutex::default(),
            unresolved: Mutex::default(),
            strange: Mutex::default(),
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
        // connection is gone.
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
}

/// What the server has and does belongs to all connections. The tests look at it
/// and change it here.
impl Deref for TestServer {
    type Target = Shared;

    fn deref(&self) -> &Shared {
        &self.shared
    }
}

impl Shared {
    /// New connections are shown another host key.
    pub fn rotate_host_key(&self) {
        *self.host_key.lock().unwrap() = new_key();
    }

    /// Cuts the connections there are. New ones work.
    pub fn drop_connections(&self) {
        self.set_lines(Line::Cut);
    }

    /// The connections there are stay open, but no answer comes through any
    /// more. New ones work.
    pub fn stall(&self) {
        self.set_lines(Line::Silent);
    }

    /// Cuts the connections there are, and every new one before it says a word.
    pub fn go_away(&self) {
        self.is_away.store(true, Ordering::SeqCst);
        self.drop_connections();
    }

    pub fn come_back(&self) {
        self.is_away.store(false, Ordering::SeqCst);
    }

    /// What was held back since then comes through.
    pub fn go_on(&self) {
        self.set_lines(Line::Open);
    }

    /// Hangs up without a word when the next password arrives, right or wrong.
    pub fn hang_up_on_the_next_password(&self) {
        *self.next_password.lock().unwrap() = Some(Turn::HangUp);
    }

    /// Turns down the next password, also the right one, as some servers do for
    /// a second login.
    pub fn refuse_the_next_password(&self) {
        *self.next_password.lock().unwrap() = Some(Turn::Refuse);
    }

    /// Says nothing at all about the next password.
    pub fn leave_the_next_password_unanswered(&self) {
        *self.next_password.lock().unwrap() = Some(Turn::Wait);
    }

    pub fn disk(&self) -> MutexGuard<'_, Disk> {
        self.disk.lock().unwrap()
    }

    /// Puts a file there, with the folders above it.
    pub fn write(&self, path: &str, data: impl AsRef<[u8]>) {
        self.disk().put(path, 0o100_644, data.as_ref());
    }

    pub fn make_folder(&self, path: &str) {
        self.disk().put(path, 0o040_755, b"");
    }

    pub fn link(&self, path: &str, target: &str) {
        self.disk().put(path, 0o120_777, target.as_bytes());
    }

    /// Moves away what has this path, and puts a link there.
    pub fn put_a_link(&self, path: &str, target: &str) {
        let mut disk = self.disk();
        let old = format!("{path}.old");
        disk.rename(path.as_bytes(), old.as_bytes(), false).unwrap();
        disk.make_link(path.as_bytes(), target.as_bytes()).unwrap();
    }

    /// Only Windows has these.
    pub fn junction(&self, path: &str, target: &str) {
        self.disk().put(path, 0o040_707, target.as_bytes());
    }

    /// Something else changes what is there.
    pub fn change(&self, path: &str, change: impl FnOnce(&mut Inode)) {
        change(&mut self.disk().get(path).expect(path).lock());
    }

    /// What has this path itself, also when it is a link.
    pub fn inode(&self, path: &str) -> Option<Inode> {
        self.disk().get(path).map(|node| node.lock().clone())
    }

    /// What is in the file, or in the one that a link leads to.
    pub fn read(&self, path: &str) -> Vec<u8> {
        let node = self.disk().find(path.as_bytes(), true);
        node.unwrap_or_else(|_| panic!("{path} is not there"))
            .lock()
            .data
            .clone()
    }

    /// Whether somebody has the file open.
    pub fn has_open(&self, path: &str) -> bool {
        self.disk().get(path).expect(path).is_open()
    }

    pub fn names(&self, folder: &str) -> Vec<String> {
        let names = self.disk().names(folder.as_bytes()).expect(folder);
        let names = names.into_iter();
        names
            .map(|(name, _)| String::from_utf8_lossy(&name).into_owned())
            .collect()
    }

    /// Does something when the request that begins like this comes for the
    /// `number`th time, before it is answered.
    pub fn when(&self, request: &str, number: usize, act: impl FnOnce(&Shared) + Send + 'static) {
        self.waits.lock().unwrap().push(Wait {
            request: request.to_owned(),
            left: number,
            act: Act::Call(Box::new(act)),
        });
    }

    /// Falls silent when the request that begins like this comes for the
    /// `number`th time, as `stall` does. Whoever finds the request in the list
    /// can be sure that no answer comes any more.
    pub fn stall_at(&self, request: &str, number: usize) {
        self.waits.lock().unwrap().push(Wait {
            request: request.to_owned(),
            left: number,
            act: Act::Stall,
        });
    }

    /// Copies half of what it is asked to copy, and calls that a success.
    pub fn copy_too_little(&self) {
        self.copies_short.store(true, Ordering::SeqCst);
    }

    /// Leaves out the end of what the `number`th request to copy is about, and
    /// calls that a success. OpenSSH 9.0 to 10.6 does so when the disk fails.
    pub fn cut_copy(&self, number: usize) {
        self.cut_copy.store(number, Ordering::SeqCst);
    }

    /// Shows these too in the folder. It need not be on the disk itself then.
    pub fn show(&self, folder: &str, entries: Vec<Shown>) {
        let mut shown = self.shown.lock().unwrap();
        shown.insert(folder.to_owned(), entries.into());
    }

    /// Whoever asks what is at `path`, or for the folder there, waits for ever,
    /// as behind a mount whose own server is gone. So does all that is asked
    /// after it on the same connection.
    pub fn hang_at(&self, path: &str) {
        *self.hangs_at.lock().unwrap() = path.to_owned();
    }

    /// Whoever asks what is at `path` only learns that something is wrong.
    pub fn fail_to_tell(&self, path: &str) {
        self.unclear.lock().unwrap().push(path.to_owned());
    }

    /// Whoever asks which path `path` has without links does not learn it.
    pub fn fail_to_resolve(&self, path: &str) {
        self.unresolved.lock().unwrap().push(path.to_owned());
    }

    /// Does what requests that begin like this ask for, and answers with
    /// something that has no sense.
    pub fn answer_strangely(&self, request: &str) {
        self.strange.lock().unwrap().push(request.to_owned());
    }

    fn is_strange(&self, request: &str) -> bool {
        let strange = self.strange.lock().unwrap();
        strange.iter().any(|strange| request.starts_with(strange))
    }

    /// Fails to tell the names that the `number`th request for those of a folder
    /// is about. Whoever goes on asking gets those after them. It does so only
    /// once, or `always` when somebody opens a folder.
    pub fn leave_out_names(&self, number: usize, always: bool) {
        *self.left_out_names.lock().unwrap() = Some((None, number, always));
    }

    /// The same for one folder.
    pub fn leave_out_names_in(&self, folder: &str, number: usize, always: bool) {
        *self.left_out_names.lock().unwrap() = Some((Some(folder.to_owned()), number, always));
    }

    /// Fails when it is asked for more names after it has said that a folder
    /// has no more.
    pub fn fail_after_the_end(&self) {
        self.fails_after_the_end.store(true, Ordering::SeqCst);
    }

    /// The SFTP requests so far, as `<operation> <path>`. An operation on an
    /// open file or folder has the path it was opened with.
    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }

    /// How many passwords arrived, right or wrong. Codes do not count.
    pub fn passwords(&self) -> usize {
        self.passwords.load(Ordering::SeqCst)
    }

    /// The kinds of the keys that clients had, also of those that it did not
    /// take.
    pub fn offered_keys(&self) -> Vec<String> {
        self.offered_keys.lock().unwrap().clone()
    }

    /// How many clients are connected now.
    pub fn connections(&self) -> usize {
        let lines = self.lines.lock().unwrap();
        lines.iter().filter(|line| !line.is_closed()).count()
    }

    /// How many clients have connected so far.
    pub fn visits(&self) -> usize {
        self.visits.load(Ordering::SeqCst)
    }

    /// The most bytes a client sent in one piece.
    pub fn largest_piece(&self) -> usize {
        self.largest_piece.load(Ordering::SeqCst)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        drop(self.stop.take());
        let ended = self.thread.take().unwrap().join();
        if !thread::panicking() {
            ended.expect("the test server works");
            // OpenSSH gives the number of a file that was closed to the next
            // one, so that would have been done to another file.
            let strays = self.strays.lock().unwrap();
            assert_eq!(*strays, [""; 0], "after it was closed");
        }
    }
}

pub fn new_key() -> PrivateKey {
    PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).unwrap()
}

pub struct Shared {
    options: TestServerOptions,
    key: Option<PublicKey>,
    host_key: Mutex<PrivateKey>,
    lines: Mutex<Vec<watch::Sender<Line>>>,
    visits: AtomicUsize,
    is_away: AtomicBool,
    up: Throttle,
    down: Throttle,
    disk: Arc<Mutex<Disk>>,
    /// By the path of the folder.
    shown: Mutex<HashMap<String, Arc<[Shown]>>>,
    /// What was asked about files that were not open any more.
    strays: Mutex<Vec<String>>,
    copies_short: AtomicBool,
    /// How many requests to copy come until one is cut.
    cut_copy: AtomicUsize,
    /// How many requests for names come until one fails.
    left_out_names: Mutex<Option<(Option<String>, usize, bool)>>,
    waits: Mutex<Vec<Wait>>,
    hangs_at: Mutex<String>,
    unclear: Mutex<Vec<String>>,
    unresolved: Mutex<Vec<String>>,
    /// The requests that get an answer without sense.
    strange: Mutex<Vec<String>>,
    fails_after_the_end: AtomicBool,
    requests: Mutex<Vec<String>>,
    passwords: AtomicUsize,
    next_password: Mutex<Option<Turn>>,
    offered_keys: Mutex<Vec<String>>,
    largest_piece: AtomicUsize,
}

struct Wait {
    request: String,
    /// How many more like this come.
    left: usize,
    act: Act,
}

enum Act {
    Call(Box<dyn FnOnce(&Shared) + Send>),
    Stall,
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
        let request = format!("{operation} {path}");
        let mut waits = self.waits.lock().unwrap();
        for wait in waits.iter_mut() {
            if request.starts_with(&wait.request) {
                wait.left -= 1;
            }
        }
        let due: Vec<_> = waits.extract_if(.., |wait| wait.left == 0).collect();
        drop(waits);
        if due.iter().any(|wait| matches!(wait.act, Act::Stall)) {
            self.stall();
        }
        self.requests.lock().unwrap().push(request);
        for wait in due {
            if let Act::Call(act) = wait.act {
                // What was answered before is on its way, however long this takes.
                block_in_place(|| act(self));
            }
        }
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
        if shared.is_away.load(Ordering::SeqCst) {
            let _ = client.set_zero_linger();
            continue;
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
            unstored: HashMap::new(),
            stored: HashMap::new(),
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
    /// Each number is only given out once.
    handles: u64,
    files: HashMap<Vec<u8>, (String, Node)>,
    /// The open files that nobody else sees yet.
    unstored: HashMap<Vec<u8>, String>,
    /// How much of the open files can only be read.
    stored: HashMap<Vec<u8>, u64>,
    folders: HashMap<Vec<u8>, OpenFolder>,
}

/// A folder whose names are being read.
struct OpenFolder {
    path: String,
    /// `None` when it must not be asked for more.
    names: Option<vec::IntoIter<File>>,
    /// How many times it was asked.
    asked: usize,
}

impl Sftp {
    /// Writes the request down before it is carried out.
    fn disk(&self, operation: &str, path: &[u8]) -> MutexGuard<'_, Disk> {
        self.shared.log(operation, &said(path));
        self.shared.disk()
    }

    fn attributes(
        &self,
        operation: &str,
        path: &[u8],
        follow: bool,
    ) -> Result<FileAttributes, StatusCode> {
        let disk = self.disk(operation, path);
        let said = said(path);
        if self.shared.unclear.lock().unwrap().contains(&said) {
            return Err(StatusCode::Failure);
        }
        if self.unstored.values().any(|path| *path == said) {
            return Err(StatusCode::NoSuchFile);
        }
        let (folder, name) = said.rsplit_once('/').unwrap();
        let shown = self
            .shared
            .shown_in(if folder.is_empty() { "/" } else { folder });
        let mut shown = shown.iter().flat_map(|shown| shown.iter());
        match shown.find(|shown| shown.name == name.as_bytes()) {
            Some(shown) if follow => shown.target.map(with_mode).ok_or(StatusCode::NoSuchFile),
            Some(shown) => Ok(with_mode(shown.mode)),
            None => Ok(self.tell(&disk, &disk.find(path, follow)?, true)),
        }
    }

    fn tell(&self, disk: &Disk, node: &Node, by_path: bool) -> FileAttributes {
        let told = disk.tell(&node.lock(), by_path);
        let options = &self.shared.options;
        let tells = |what: &str| !options.hides.contains(&what);
        let owner = options.owner;
        let tells_size = tells("size") && !(by_path && !tells("size by path"));
        FileAttributes {
            size: told.size.filter(|_| tells_size),
            uid: owner.or(told.uid).filter(|_| tells("owner")),
            gid: owner.or(told.gid).filter(|_| tells("owner")),
            permissions: told.permissions.filter(|_| tells("mode")),
            atime: told.atime.filter(|_| tells("time")),
            mtime: told.mtime.filter(|_| tells("time")),
            ..told
        }
    }

    /// Changes what is known about a file besides its content.
    fn set(&self, disk: &Disk, node: &Node, to: &FileAttributes) -> Result<(), StatusCode> {
        match self.shared.options.changes {
            Changes::Made => disk.set(node, to),
            Changes::Refused => Err(StatusCode::PermissionDenied),
            Changes::Ignored => Ok(()),
        }
    }

    /// Nothing is open that has this number.
    fn stray(&self, operation: &str) -> StatusCode {
        self.shared.strays.lock().unwrap().push(operation.into());
        StatusCode::Failure
    }

    fn handle(&mut self) -> Result<Vec<u8>, StatusCode> {
        let open = self.files.len() + self.folders.len();
        if open as u64 >= self.shared.options.handles {
            return Err(StatusCode::Failure);
        }
        self.handles += 1;
        Ok(self.handles.to_be_bytes().to_vec())
    }

    fn file(&self, operation: &str, handle: &[u8]) -> Result<Node, StatusCode> {
        let open = self.files.get(handle);
        let (path, file) = open.ok_or_else(|| self.stray(operation))?;
        self.shared.log(operation, path);
        Ok(file.clone())
    }

    fn rename_to(
        &self,
        operation: &str,
        from: &[u8],
        to: &[u8],
        replaces: bool,
    ) -> Result<(), StatusCode> {
        self.shared
            .log(operation, &format!("{} {}", said(from), said(to)));
        if self.unstored.values().any(|path| **path == said(from)) {
            return Err(StatusCode::NoSuchFile);
        }
        self.are_on_one_disk(from, to)?;
        self.shared.disk().rename(from, to, replaces)
    }

    /// The number of the disk that something is on.
    fn disk_of(&self, path: &[u8]) -> u64 {
        let path = said(path);
        let begins = |disk: &&str| path == *disk || path.starts_with(&format!("{disk}/"));
        let mut disks = self.shared.options.disks.iter();
        disks.rposition(begins).map_or(7, |place| 8 + place as u64)
    }

    /// Nothing goes from one to another by another name alone. Whether it is there
    /// at all is looked at before.
    fn are_on_one_disk(&self, from: &[u8], to: &[u8]) -> Result<(), StatusCode> {
        if self.disk_of(from) == self.disk_of(to) {
            return Ok(());
        }
        self.shared.disk().find(from, false)?;
        Err(StatusCode::Failure)
    }

    /// The answer to a request that has worked.
    fn done(&self, id: u32, request: &str) -> Packet {
        match self.shared.is_strange(request) {
            true => Packet::Handle(Handle {
                id,
                handle: vec![0].into(),
            }),
            false => Packet::Status(done(id)),
        }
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
        // It compares the names. A file with two of them is copied onto itself.
        if from_path == to_path {
            return Err(StatusCode::Failure);
        }
        let is_cut = is_due(&self.shared.cut_copy);
        let mut left = if length == 0 { u64::MAX } else { length };
        while left > 0 {
            // What is asked for goes off the length, whether it is there or not.
            let most = left.min(64 << 10) as usize;
            left -= most as u64;
            if is_cut && left == 0 {
                break;
            }
            let mut data = piece(&from.lock().data, offset, most).to_vec();
            if data.is_empty() && length > 0 && left > 0 {
                return Err(StatusCode::Eof);
            }
            if data.is_empty() {
                break;
            }
            offset += data.len() as u64;
            if self.shared.copies_short.load(Ordering::SeqCst) {
                data.truncate(data.len() / 2);
            }
            self.shared.disk().write(to, &data, target)?;
            target += data.len() as u64;
        }
        Ok(())
    }
}

/// Whether this is the last request that was counted down to.
fn is_due(left: &AtomicUsize) -> bool {
    let less = |left: usize| left.checked_sub(1);
    left.fetch_update(Ordering::SeqCst, Ordering::SeqCst, less) == Ok(1)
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

fn piece(data: &[u8], offset: u64, most: usize) -> &[u8] {
    let rest = data.get(offset as usize..).unwrap_or_default();
    &rest[..most.min(rest.len())]
}

/// A path in the list of the requests: without `.` and `..`.
fn said(path: &[u8]) -> String {
    let path = String::from_utf8_lossy(path);
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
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
        let options = &self.shared.options;
        let offers = [
            ("limits@openssh.com", true),
            ("copy-data", !options.no_copy_data),
            ("posix-rename@openssh.com", !options.no_posix_rename),
            ("hardlink@openssh.com", !options.no_hardlink),
            // Only by OpenSSH, and its way to rename files is another one.
            ("fsync@openssh.com", options.is_openssh()),
            ("lsetstat@openssh.com", options.is_openssh()),
            ("statvfs@openssh.com", options.is_openssh()),
        ];
        for (name, _) in offers.into_iter().filter(|(_, is_offered)| *is_offered) {
            version.extensions.insert(name.into(), "1".into());
        }
        Ok(version)
    }

    async fn extended(
        &mut self,
        id: u32,
        request: String,
        data: Vec<u8>,
    ) -> Result<Packet, StatusCode> {
        let options = &self.shared.options;
        match request.as_str() {
            "limits@openssh.com" => {
                let limits = [MAX_PACKET, MAX_DATA, MAX_DATA, options.handles];
                let data = limits
                    .iter()
                    .flat_map(|limit| limit.to_be_bytes())
                    .collect();
                Ok(Packet::ExtendedReply(ExtendedReply { id, data }))
            }
            "copy-data" if !options.no_copy_data => {
                self.copy_data(&data)?;
                Ok(Packet::Status(done(id)))
            }
            "posix-rename@openssh.com" if !options.no_posix_rename => {
                let mut fields = Fields(&data);
                let from = fields.bytes().ok_or(StatusCode::BadMessage)?;
                let to = fields.bytes().ok_or(StatusCode::BadMessage)?;
                self.rename_to("posix-rename", from, to, true)?;
                Ok(self.done(id, &format!("posix-rename {}", said(from))))
            }
            "hardlink@openssh.com" if !options.no_hardlink => {
                let mut fields = Fields(&data);
                let from = fields.bytes().ok_or(StatusCode::BadMessage)?;
                let to = fields.bytes().ok_or(StatusCode::BadMessage)?;
                let paths = format!("{} {}", said(from), said(to));
                self.shared.log("hardlink", &paths);
                self.are_on_one_disk(from, to)?;
                self.shared.disk().give_another_name(from, to)?;
                Ok(self.done(id, &format!("hardlink {paths}")))
            }
            "statvfs@openssh.com" if options.is_openssh() => {
                let path = Fields(&data).bytes().ok_or(StatusCode::BadMessage)?;
                self.disk("statvfs", path).find(path, true)?;
                // The ninth is the number of the disk.
                let mut told = [1; 11];
                told[8] = self.disk_of(path);
                let data = told.iter().flat_map(|number: &u64| number.to_be_bytes());
                let data = data.collect();
                Ok(Packet::ExtendedReply(ExtendedReply { id, data }))
            }
            // Never about what a link leads to.
            "lsetstat@openssh.com" if options.is_openssh() => {
                let path = Fields(&data).bytes().ok_or(StatusCode::BadMessage)?;
                let (_, attributes) = data.split_at(4 + path.len());
                let attributes = russh_sftp::de::from_bytes(&mut attributes.to_vec().into())
                    .map_err(|_| StatusCode::BadMessage)?;
                let disk = self.disk("lsetstat", path);
                let found = disk.find(path, false)?;
                let is_link = found.lock().target().is_some();
                // Linux keeps no permissions for links.
                if is_link || options.is_old {
                    return Err(StatusCode::Failure);
                }
                self.set(&disk, &found, &attributes)?;
                Ok(self.done(id, &format!("lsetstat {}", said(path))))
            }
            _ => Err(StatusCode::OpUnsupported),
        }
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        let is_in_top = path.as_bytes().iter().rposition(|byte| *byte == b'/') == Some(0);
        let path = match path.as_bytes() {
            b"." => self.shared.options.home.to_vec(),
            path => {
                let disk = self.disk("realpath", path);
                if self.shared.unresolved.lock().unwrap().contains(&said(path)) {
                    return Err(StatusCode::Failure);
                }
                disk.real(path)?
            }
        };
        if is_in_top && self.shared.options.closed_top {
            return Err(StatusCode::PermissionDenied);
        }
        Ok(Name {
            id,
            files: vec![File::dummy(path)],
        })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let attrs = self.attributes("stat", &path, true)?;
        self.hang(&said(&path)).await;
        Ok(Attrs { id, attrs })
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let attrs = self.attributes("lstat", &path, false)?;
        Ok(Attrs { id, attrs })
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, StatusCode> {
        let file = self.file("fstat", handle.as_bytes())?;
        if self.unstored.contains_key(handle.as_bytes()) {
            return Err(StatusCode::NoSuchFile);
        }
        let mut attrs = self.tell(&self.shared.disk(), &file, false);
        if self.shared.options.hides.contains(&"size when open") {
            attrs.size = None;
        }
        Ok(Attrs { id, attrs })
    }

    async fn setstat(
        &mut self,
        id: u32,
        path: SftpString,
        attrs: FileAttributes,
    ) -> Result<Status, StatusCode> {
        let disk = self.disk("setstat", &path);
        self.set(&disk, &disk.find(&path, true)?, &attrs)?;
        Ok(done(id))
    }

    async fn fsetstat(
        &mut self,
        id: u32,
        handle: SftpHandle,
        attrs: FileAttributes,
    ) -> Result<Status, StatusCode> {
        let file = self.file("fsetstat", handle.as_bytes())?;
        self.set(&self.shared.disk(), &file, &attrs)?;
        Ok(done(id))
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        let found = self.disk("opendir", &path).names(&path);
        let said = said(&path);
        self.hang(&said).await;
        let shown = self.shared.shown_in(&said);
        let mut found = match found {
            Err(StatusCode::NoSuchFile) if shown.is_some() => Vec::new(),
            found => found?,
        };
        let mut files = Vec::new();
        let itself = [path.as_bytes(), b"/."].concat();
        if shown.is_none() && self.shared.disk().find(&itself, true).is_err() {
            // OpenSSH asks about each of them, and leaves out those that it
            // may not know anything about.
            found.clear();
        } else {
            for name in [".", ".."] {
                files.push(File::new(name, with_mode(0o040_755)));
            }
        }
        for (name, node) in found {
            let disk = self.shared.disk();
            // The line for people has it all.
            let mut file = File::new(name, disk.tell(&node.lock(), true));
            if node.lock().target().is_some() {
                file.longname.replace_range(..1, "l");
            }
            file.attrs = match self.shared.options.bare_lists {
                true => FileAttributes::empty(),
                false => self.tell(&disk, &node, true),
            };
            files.push(file);
        }
        for shown in shown.iter().flat_map(|shown| shown.iter()) {
            files.push(File::new(shown.name.clone(), with_mode(shown.mode)));
        }
        let handle = self.handle()?;
        let folder = OpenFolder {
            path: said,
            names: Some(files.into_iter()),
            asked: 0,
        };
        self.folders.insert(handle.clone(), folder);
        Ok(Handle {
            id,
            handle: handle.into(),
        })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        let Some(folder) = self.folders.get_mut(handle.as_bytes()) else {
            return Err(self.stray("readdir"));
        };
        self.shared.log("readdir", &folder.path);
        let names = folder.names.as_mut().ok_or(StatusCode::Failure)?;
        let files: Vec<File> = names.take(NAMES_PER_REPLY).collect();
        folder.asked += 1;
        let mut left_out = self.shared.left_out_names.lock().unwrap();
        if let Some((only, number, always)) = &*left_out
            && only.as_ref().is_none_or(|only| *only == folder.path)
            && *number == folder.asked
        {
            if !always {
                *left_out = None;
            }
            return Err(StatusCode::Failure);
        }
        drop(left_out);
        if !files.is_empty() {
            return Ok(Name { id, files });
        }
        if self.shared.fails_after_the_end.load(Ordering::SeqCst) {
            folder.names = None;
        }
        Err(StatusCode::Eof)
    }

    async fn open(
        &mut self,
        id: u32,
        path: SftpString,
        flags: OpenFlags,
        attrs: FileAttributes,
    ) -> Result<Handle, StatusCode> {
        let mode = attrs.permissions;
        let mode = mode.filter(|_| !self.shared.options.makes_files_open);
        let mode = mode.unwrap_or(0o666);
        let file = self.disk("open", &path).open(&path, flags, mode)?;
        if flags.contains(OpenFlags::TRUNCATE) {
            self.shared.log("truncate", &said(&path));
            if self.shared.is_strange(&format!("truncate {}", said(&path))) {
                return Err(StatusCode::Ok);
            }
        }
        let handle = self.handle()?;
        if self.shared.options.stores_at_close {
            if flags.contains(OpenFlags::EXCLUDE) {
                self.unstored.insert(handle.clone(), said(&path));
            }
            let size = file.lock().data.len() as u64;
            self.stored.insert(handle.clone(), size);
        }
        self.files.insert(handle.clone(), (said(&path), file));
        Ok(Handle {
            id,
            handle: handle.into(),
        })
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, StatusCode> {
        let handle = handle.as_bytes();
        self.unstored.remove(handle);
        self.stored.remove(handle);
        let file = self.files.remove(handle).map(|(path, _)| path);
        let folder = self.folders.remove(handle).map(|folder| folder.path);
        let path = file.or(folder).ok_or_else(|| self.stray("close"))?;
        self.shared.log("close", &path);
        // So says a server that has not been able to store it.
        match self.shared.is_strange(&format!("close {path}")) {
            true => Err(StatusCode::Failure),
            false => Ok(done(id)),
        }
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, StatusCode> {
        let file = self.file("read", handle.as_bytes())?;
        let file = file.lock();
        if file.is_folder() {
            return Err(StatusCode::Failure);
        }
        let most = u64::from(len).min(MAX_DATA) as usize;
        let data = piece(&file.data, offset, most).to_vec();
        if data.is_empty() && !self.shared.options.no_end {
            return Err(StatusCode::Eof);
        }
        Ok(Data { id, data })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, StatusCode> {
        let file = self.file("write", handle.as_bytes())?;
        let stored = self.stored.get(handle.as_bytes());
        if stored.is_some_and(|stored| offset < *stored) {
            return Err(StatusCode::Failure);
        }
        self.shared.disk().write(&file, &data, offset)?;
        Ok(done(id))
    }

    async fn remove(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        self.disk("remove", &path).remove(&path, false)?;
        match self.shared.is_strange(&format!("remove {}", said(&path))) {
            true => Err(StatusCode::Eof),
            false => Ok(done(id)),
        }
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: SftpString,
        attrs: FileAttributes,
    ) -> Result<Status, StatusCode> {
        let mode = attrs.permissions.unwrap_or(0o777);
        self.disk("mkdir", &path).make_folder(&path, mode)?;
        Ok(done(id))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        self.disk("rmdir", &path).remove(&path, true)?;
        Ok(done(id))
    }

    async fn rename(
        &mut self,
        id: u32,
        from: SftpString,
        to: SftpString,
    ) -> Result<Status, StatusCode> {
        let replaces = self.shared.options.rename_replaces;
        self.rename_to("rename", &from, &to, replaces)?;
        Ok(done(id))
    }

    async fn readlink(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        let target = self.disk("readlink", &path).target(&path);
        if self.shared.is_strange(&format!("readlink {}", said(&path))) {
            return Err(StatusCode::Eof);
        }
        let options = &self.shared.options;
        if options.no_readlink {
            return Err(StatusCode::OpUnsupported);
        }
        let target = target.map_err(|status| match status {
            StatusCode::BadMessage if options.junctions_look_like_folders => StatusCode::Failure,
            status => status,
        })?;
        Ok(Name {
            id,
            files: vec![File::dummy(target)],
        })
    }

    /// OpenSSH takes the two the other way round than the draft of the protocol.
    async fn symlink(
        &mut self,
        id: u32,
        target: SftpString,
        link: SftpString,
    ) -> Result<Status, StatusCode> {
        let (link, target) = match self.shared.options.links_the_other_way {
            true => (target, link),
            false => (link, target),
        };
        self.disk("symlink", &link).make_link(&link, &target)?;
        Ok(done(id))
    }
}
