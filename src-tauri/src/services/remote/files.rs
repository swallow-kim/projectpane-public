//! The content of files on its way to and from servers.
use super::{
    logins::Session,
    paths::ServerPath,
    replace::Content,
    sftp::{COPY_DATA, Opened},
};
use crate::domain::{Fault, FaultCode};
use russh_sftp::protocol::FileAttributes;
use std::{
    collections::HashSet,
    fs::File,
    os::windows::fs::FileExt,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    join,
    sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore, watch},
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
    stop: watch::Receiver<bool>,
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
    /// wait for all that is on its way. When `stop` becomes true nothing goes on.
    pub(super) fn new(shared: bool, stop: watch::Receiver<bool>) -> Self {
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

    /// Resolves when nobody wants the files any more.
    async fn stopped(&self) -> Fault {
        let _ = self.stop.clone().wait_for(|stop| *stop).await;
        Fault::new(FaultCode::Cancelled)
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

    /// Copies all there is in `content` into `to`, which is empty unless it
    /// `is_full`. Tells how much it was, and what is known about the file it is
    /// from.
    pub(super) async fn copy_all(
        self: &Arc<Self>,
        content: &Content,
        to: End,
        is_full: bool,
    ) -> Result<(u64, FileAttributes), Fault> {
        let fill = self.fill(content.end.clone(), to, content.size, is_full);
        if content.size <= content.end.piece() {
            // It is there after one answer.
            let (about, written) = join!(biased; content.about(), fill);
            return Ok((written?, about?));
        }
        let written = fill.await?;
        let about = content.about().await?;
        if about.size.is_some_and(|size| size < written) {
            // Nobody knows which part of it was still the old one.
            return Err(content.end.changed());
        }
        Ok((written, about))
    }

    /// Copies all there is in `from` into `to`, also when that is more or less
    /// by now than the `size` that was told. Tells how much it was.
    async fn fill(
        self: &Arc<Self>,
        from: End,
        to: End,
        size: u64,
        is_full: bool,
    ) -> Result<u64, Fault> {
        // Nobody would see what the server leaves out where something was.
        if !is_full
            && let (End::Server(from), End::Server(to)) = (&from, &to)
            && Arc::ptr_eq(&from.session, &to.session)
            && from.session.extensions.contains_key(COPY_DATA)
        {
            return self.copy_there(from, to).await;
        }
        let mut pieces = JoinSet::new();
        let copied = self.copy_pieces(&mut pieces, from, to, size).await;
        // The files are closed after this. Whatever came then would be about
        // another file that has the same handle.
        pieces.shutdown().await;
        copied
    }

    async fn copy_pieces(
        self: &Arc<Self>,
        pieces: &mut JoinSet<Result<Piece, Fault>>,
        from: End,
        to: End,
        size: u64,
    ) -> Result<u64, Fault> {
        let length = from.piece().min(to.piece());
        let mut next = 0;
        // Behind `size` it takes an answer to know whether there is more.
        let mut asks_for_more = false;
        // Where there was something last, and where there was nothing first.
        let (mut found, mut end) = (0, None);
        loop {
            let goes_on = end.is_none() && (next < size || !asks_for_more);
            if !goes_on && pieces.is_empty() {
                break;
            }
            tokio::select! {
                biased;
                fault = self.stopped() => return Err(fault),
                Some(piece) = pieces.join_next() => {
                    let piece = piece.map_err(|_| Fault::new(FaultCode::IoError))?;
                    let Piece { at, length, copied } = piece?;
                    if copied > 0 {
                        found = found.max(at + copied);
                    }
                    if copied < length {
                        end = Some(end.unwrap_or(u64::MAX).min(at + copied));
                    }
                    if at >= size {
                        asks_for_more = false;
                    }
                }
                turn = self.free.clone().acquire_owned(), if goes_on => {
                    asks_for_more = next >= size;
                    let length = if next < size { length.min(size - next) } else { length };
                    let piece = Piece { at: next, length, copied: 0 };
                    let (flow, from, to) = (self.clone(), from.clone(), to.clone());
                    pieces.spawn(async move { flow.copy(piece, from, to, turn.ok()).await });
                    next += length;
                }
            }
        }
        let end = end.unwrap_or(found);
        if found > end {
            // It was cut and written on meanwhile, so something in the middle
            // is missing.
            return Err(from.changed());
        }
        Ok(end)
    }

    async fn copy(
        &self,
        mut piece: Piece,
        from: End,
        to: End,
        turn: Option<OwnedSemaphorePermit>,
    ) -> Result<Piece, Fault> {
        let began = Instant::now();
        while piece.copied < piece.length {
            let at = piece.at + piece.copied;
            let data = from.read(at, piece.length - piece.copied).await?;
            if data.is_empty() {
                break;
            }
            let size = data.len() as u64;
            to.write(at, data).await?;
            piece.copied += size;
            self.copied.fetch_add(size, Ordering::Relaxed);
        }
        self.answered(turn, began.elapsed());
        Ok(piece)
    }

    /// The content stays on the server, and `to` is empty.
    async fn copy_there(&self, from: &Opened, to: &Opened) -> Result<u64, Fault> {
        // What it was before is not good enough, as only this much is copied.
        let size = from.stat().await?.size.unwrap_or_default();
        let mut at = 0;
        loop {
            let length = self.pace.chunk.min(size - at);
            let copy = async { join!(biased; from.copy_to(to, at, length), to.stat()) };
            let (copied, told) = tokio::select! {
                biased;
                fault = self.stopped() => return Err(fault),
                copied = copy => copied,
            };
            copied?;
            let there = told?.size.unwrap_or_default();
            if size == 0 {
                // Some files do not say how much is in them.
                return Ok(there);
            }
            at += length;
            // A success does not say that all of it is there, and the next part
            // would hide that.
            if there != at {
                return Err(Fault::new(FaultCode::IoError));
            }
            self.copied.fetch_add(length, Ordering::Relaxed);
            if at == size {
                return Ok(size);
            }
        }
    }
}

struct Piece {
    at: u64,
    length: u64,
    copied: u64,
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

    fn changed(&self) -> Fault {
        Fault::new(match self {
            Self::Pc(_) => FaultCode::IoError,
            Self::Server(_) => FaultCode::RemoteChanged,
        })
    }

    async fn read(&self, at: u64, length: u64) -> Result<Vec<u8>, Fault> {
        match self {
            Self::Server(file) => file.read(at, length).await,
            Self::Pc(file) => {
                let read = move |file: &File| {
                    let mut data = vec![0; length as usize];
                    let size = file.seek_read(&mut data, at)?;
                    data.truncate(size);
                    Ok(data)
                };
                on_disk(file, read).await
            }
        }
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
    /// How much one request reads or writes. OpenSSH takes no more than 255 KiB,
    /// and a server that does not say what it takes is only sure to take 32.
    fn piece(&self) -> u64 {
        let told = [self.limits.read_len, self.limits.write_len];
        let told = told.into_iter().flatten().min();
        told.map_or(32 << 10, |told| told.min(255 << 10))
    }
}
