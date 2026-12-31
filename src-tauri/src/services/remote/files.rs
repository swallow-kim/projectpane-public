//! The content of files on its way to and from servers.
use super::{
    logins::Session,
    paths::ServerPath,
    sftp::{FSYNC, Opened},
    source::{Content, copies_itself},
    turns::Stop,
};
use crate::domain::{Fault, FaultCode};
use std::{
    collections::HashSet,
    fs::File,
    os::windows::fs::FileExt,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    join,
    sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore},
    task::{JoinSet, spawn_blocking},
    time::Instant,
};

/// How many pieces are on their way at once at first. Many would time out over
/// a line that is slow.
const AT_FIRST: usize = 2;
/// A far server is as fast as with `sftp.exe` when there are this many.
const AT_ONCE: usize = 64;

/// What the files of a job have in common.
pub(super) struct Flow {
    /// How many more pieces may be on their way.
    free: Arc<Semaphore>,
    at_once: Mutex<usize>,
    pace: Pace,
    copied: AtomicU64,
    stop: Stop,
    /// The files on the server that have another name until they are whole.
    parts: Mutex<HashSet<ServerPath>>,
}

struct Pace {
    /// The most pieces that are on their way at once.
    most: usize,
    /// An answer that takes longer waits for too many others.
    soon: Duration,
    /// How much a server copies by itself with one request.
    chunk: u64,
}

impl Flow {
    /// Over a connection that is `shared`, folders are read as well, and these
    /// wait for all that is on its way.
    pub(super) fn new(shared: bool, stop: Stop) -> Self {
        let pace = if shared {
            Pace {
                most: 8,
                soon: Duration::from_millis(500),
                chunk: 4 << 20,
            }
        } else {
            Pace {
                most: AT_ONCE,
                soon: Duration::from_secs(2),
                chunk: 16 << 20,
            }
        };
        Self {
            free: Arc::new(Semaphore::new(AT_FIRST)),
            at_once: Mutex::new(AT_FIRST),
            pace,
            copied: AtomicU64::default(),
            stop,
            parts: Mutex::default(),
        }
    }

    /// How many bytes have arrived.
    pub(super) fn copied(&self) -> u64 {
        self.copied.load(Ordering::Relaxed)
    }

    pub(super) fn stop(&self) -> &Stop {
        &self.stop
    }

    /// Those that have been begun and neither finished nor removed.
    pub(super) fn parts(&self) -> MutexGuard<'_, HashSet<ServerPath>> {
        self.parts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// An answer has come after `time`. The next pieces are one more or one
    /// fewer at once: a server that seems to say nothing is taken for gone.
    fn answered(&self, turn: Option<OwnedSemaphorePermit>, time: Duration) {
        let mut at_once = self.at_once.lock().unwrap_or_else(PoisonError::into_inner);
        if time < self.pace.soon {
            if *at_once < self.pace.most {
                *at_once += 1;
                self.free.add_permits(1);
            }
        } else if *at_once > 1
            && let Some(turn) = turn
        {
            *at_once -= 1;
            turn.forget();
        }
    }

    /// Waits for a server, but not for too many answers at once.
    pub(super) async fn in_turn<T>(&self, answer: impl Future<Output = T>) -> T {
        let turn = self.free.clone().acquire_owned().await.ok();
        let began = Instant::now();
        let answer = answer.await;
        self.answered(turn, began.elapsed());
        answer
    }

    /// Copies what was in `content` at its first look into `to`, which is empty
    /// unless it `is_full`. Tells how much it was.
    pub(super) async fn copy_all(
        self: &Arc<Self>,
        content: &mut Content,
        to: &End,
        is_full: bool,
    ) -> Result<u64, Fault> {
        if let Some(data) = content.data.take() {
            let size = data.len() as u64;
            let write = async {
                self.stop.check()?;
                to.write(0, data).await
            };
            match to {
                _ if size == 0 => {}
                End::Pc(_) => write.await?,
                End::Server(_) => self.in_turn(write).await?,
            }
            self.copied.fetch_add(size, Ordering::Relaxed);
            return Ok(size);
        }
        let (from, length) = (&content.end, content.end.piece().min(to.piece()));
        let Some(size @ 1..) = content.size() else {
            let copy = self.copy_to_its_end(from, to, length, content.size());
            return tokio::select! {
                biased;
                fault = self.stop.comes() => Err(fault),
                size = copy => size,
            };
        };
        // Nobody would see what the server leaves out where something was.
        if !is_full
            && let (End::Server(from), End::Server(to)) = (from, to)
            && copies_itself(&from.session, &to.session)
        {
            self.copy_there(from, to, size).await?;
            return Ok(size);
        }
        let copy = |at, length| {
            let (flow, from, to) = (self.clone(), from.clone(), to.clone());
            async move {
                let data = from.read_all(at, length).await?;
                flow.stop.check()?;
                to.write(at, data).await?;
                flow.copied.fetch_add(length, Ordering::Relaxed);
                Ok(())
            }
        };
        self.in_pieces(size, length, copy).await?;
        Ok(size)
    }

    /// Whether `other`, which has the size of `content`, has the same in it.
    /// Then there is nothing more to copy.
    pub(super) async fn is_same(
        self: &Arc<Self>,
        content: &Content,
        other: &End,
    ) -> Result<bool, Fault> {
        let size = match (content.size(), &content.data) {
            (Some(size), Some(data)) => {
                let there = self.in_turn(other.read_all(0, size)).await?;
                if there != *data {
                    return Ok(false);
                }
                size
            }
            (Some(size @ 1..), None) => {
                let is_other = Arc::new(AtomicBool::new(false));
                let compare = |at, length| {
                    let (from, other) = (content.end.clone(), other.clone());
                    let is_other = is_other.clone();
                    async move {
                        let (from, there) =
                            join!(from.read_all(at, length), other.read_all(at, length));
                        if from? == there? {
                            return Ok(());
                        }
                        is_other.store(true, Ordering::Relaxed);
                        Err(Fault::new(FaultCode::IoError))
                    }
                };
                let length = content.end.piece().min(other.piece());
                let compared = self.in_pieces(size, length, compare).await;
                if is_other.load(Ordering::Relaxed) {
                    return Ok(false);
                }
                compared?;
                size
            }
            // Nobody knows how much there is.
            _ => return Ok(false),
        };
        self.copied.fetch_add(size, Ordering::Relaxed);
        Ok(true)
    }

    /// Does `work` with all pieces of a file, many at once. It gets the place and
    /// the length of each.
    async fn in_pieces<F>(
        self: &Arc<Self>,
        size: u64,
        length: u64,
        work: impl Fn(u64, u64) -> F,
    ) -> Result<(), Fault>
    where
        F: Future<Output = Result<(), Fault>> + Send + 'static,
    {
        let mut pieces = JoinSet::new();
        let mut next = 0;
        let done = loop {
            if next == size && pieces.is_empty() {
                break Ok(());
            }
            tokio::select! {
                biased;
                fault = self.stop.comes() => break Err(fault),
                Some(piece) = pieces.join_next() => {
                    let lost = |_| Err(Fault::new(FaultCode::IoError));
                    if let Err(fault) = piece.unwrap_or_else(lost) {
                        break Err(fault);
                    }
                }
                turn = self.free.clone().acquire_owned(), if next < size => {
                    let length = length.min(size - next);
                    let (flow, work) = (self.clone(), work(next, length));
                    pieces.spawn(async move {
                        let began = Instant::now();
                        work.await?;
                        flow.answered(turn.ok(), began.elapsed());
                        Ok(())
                    });
                    next += length;
                }
            }
        };
        // The files are closed after this. Whatever came then would be about
        // another file that has the same handle.
        pieces.shutdown().await;
        done
    }

    /// Copies a file that does not tell how large it is. Its end is only where
    /// the server says so, or where nothing is when it `told` that before.
    async fn copy_to_its_end(
        &self,
        from: &End,
        to: &End,
        length: u64,
        told: Option<u64>,
    ) -> Result<u64, Fault> {
        let mut at = 0;
        loop {
            let copy = async {
                let Some(data) = from.read(at, length).await? else {
                    return Ok(0);
                };
                let size = data.len() as u64;
                if size > 0 {
                    self.stop.check()?;
                    to.write(at, data).await?;
                } else if told != Some(at) {
                    return Err(Fault::new(FaultCode::ProtocolError));
                }
                Ok(size)
            };
            let size: u64 = self.in_turn(copy).await?;
            if size == 0 {
                return Ok(at);
            }
            at += size;
            self.copied.fetch_add(size, Ordering::Relaxed);
        }
    }

    /// The content stays on the server.
    async fn copy_there(&self, from: &Opened, to: &Opened, size: u64) -> Result<(), Fault> {
        let mut at = 0;
        while at < size {
            let length = self.pace.chunk.min(size - at);
            let copy = async {
                let copied = from.copy_to(to, at, length);
                match from.session.answers_in_order() {
                    true => join!(biased; copied, to.stat()),
                    false => (copied.await, to.stat().await),
                }
            };
            let (copied, there) = tokio::select! {
                biased;
                fault = self.stop.comes() => return Err(fault),
                copied = copy => copied,
            };
            copied?;
            at += length;
            // A success does not say that all of it is there, and the next part
            // would hide that.
            if there?.size != Some(at) {
                return Err(Fault::new(FaultCode::IoError));
            }
            self.copied.fetch_add(length, Ordering::Relaxed);
        }
        Ok(())
    }
}

/// Where content is read, or written to.
#[derive(Clone)]
pub(super) enum End {
    /// One piece after the other, as a disk likes it best.
    Pc(Arc<AsyncMutex<File>>),
    Server(Arc<Opened>),
}

impl End {
    pub(super) fn pc(file: File) -> Self {
        Self::Pc(Arc::new(AsyncMutex::new(file)))
    }

    fn piece(&self) -> u64 {
        match self {
            Self::Pc(_) => u64::MAX,
            Self::Server(file) => file.session.piece(),
        }
    }

    /// It has another content than before.
    pub(super) fn changed(&self) -> Fault {
        Fault::new(match self {
            Self::Pc(_) => FaultCode::StaleRequest,
            Self::Server(_) => FaultCode::RemoteChanged,
        })
    }

    /// Up to `length` bytes from `at` on, or `None` at the end.
    async fn read(&self, at: u64, length: u64) -> Result<Option<Vec<u8>>, Fault> {
        match self {
            Self::Server(file) => file.read(at, length).await,
            Self::Pc(file) => {
                let read = move |file: &File| {
                    let mut data = vec![0; length as usize];
                    let size = file.seek_read(&mut data, at)?;
                    data.truncate(size);
                    Ok((size > 0).then_some(data))
                };
                on_disk(file, read).await
            }
        }
    }

    /// All `length` bytes from `at` on. Fails when the file ends before that, or
    /// when a server has nothing more to say.
    pub(super) async fn read_all(&self, at: u64, length: u64) -> Result<Vec<u8>, Fault> {
        let mut data = Vec::new();
        while (data.len() as u64) < length {
            let got = data.len() as u64;
            let piece = self.piece().min(length - got);
            match self.read(at + got, piece).await? {
                Some(more) if !more.is_empty() => {
                    if data.is_empty() {
                        data = more;
                    } else {
                        data.extend(more);
                    }
                }
                _ => return Err(self.changed()),
            }
        }
        Ok(data)
    }

    async fn write(&self, at: u64, data: Vec<u8>) -> Result<(), Fault> {
        match self {
            Self::Server(file) => file.write(at, data).await,
            Self::Pc(file) => {
                let write = move |file: &File| {
                    let mut left = &data[..];
                    while !left.is_empty() {
                        let at = at + (data.len() - left.len()) as u64;
                        match file.seek_write(left, at)? {
                            0 => return Err(Fault::new(FaultCode::IoError)),
                            size => left = &left[size..],
                        }
                    }
                    Ok(())
                };
                on_disk(file, write).await
            }
        }
    }
}

/// Waits for whatever is still being done with the file.
pub(super) async fn on_disk<T: Send + 'static>(
    file: &Arc<AsyncMutex<File>>,
    work: impl FnOnce(&File) -> Result<T, Fault> + Send + 'static,
) -> Result<T, Fault> {
    let file = file.clone().lock_owned().await;
    let done = spawn_blocking(move || work(&file)).await;
    done.map_err(|_| Fault::new(FaultCode::IoError))?
}

impl Session {
    /// Whether the server does what it is asked one after the other. So what it
    /// answers is about the time after all that it was asked before.
    pub(super) fn answers_in_order(&self) -> bool {
        self.extensions.contains_key(FSYNC)
    }

    /// How much one request reads or writes. OpenSSH takes no more than 255 KiB,
    /// and a server that does not say what it takes is only sure to take 32.
    pub(super) fn piece(&self) -> u64 {
        let told = [self.limits.read_len, self.limits.write_len];
        let told = told.into_iter().flatten().min();
        told.map_or(32 << 10, |told| told.min(255 << 10))
    }
}
