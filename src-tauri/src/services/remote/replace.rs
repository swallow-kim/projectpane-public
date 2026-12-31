//! Puts files on servers. A file gets its name when it is whole, unless the
//! server leaves no other way than to write into the one that is there.
use super::{
    files::{End, Flow},
    logins::Session,
    paths::ServerPath,
    scan::{There, there_at},
    sftp::{Opened, POSIX_RENAME, fault, is_about_all},
};
use crate::{
    domain::{Fault, FaultCode},
    services::id::new_id,
};
use russh_sftp::{
    client::error::Error,
    protocol::{FileAttributes, Name, OpenFlags, SftpString, StatusCode},
};
use std::{fs::File, io, path::PathBuf, sync::Arc, time::UNIX_EPOCH};
use tokio::{join, task::spawn_blocking};

/// What a file on a server is changed by nearly always when it is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RemoteStamp {
    pub size: u64,
    pub mtime: u32,
}

impl From<&FileAttributes> for RemoteStamp {
    fn from(told: &FileAttributes) -> Self {
        Self {
            size: told.size.unwrap_or_default(),
            mtime: told.mtime.unwrap_or_default(),
        }
    }
}

/// Why a file is not on the server.
#[derive(Debug, PartialEq, Eq)]
pub struct WriteError {
    pub fault: Fault,
    /// The file that was there is not whole any more.
    pub partial: bool,
}

impl From<Fault> for WriteError {
    fn from(fault: Fault) -> Self {
        Self {
            fault,
            partial: false,
        }
    }
}

/// The permissions without the bits that lend a file the rights of its owner,
/// as they were not given for another content.
const MODE: u32 = 0o777;

// -------------------------------------------------------------- the content

/// A file that is to be copied.
pub(super) enum Source {
    Pc(PathBuf),
    Server {
        session: Arc<Session>,
        path: ServerPath,
        /// As they were in the list of its folder.
        size: u64,
        mode: u32,
    },
}

pub(super) struct Content {
    pub(super) end: End,
    /// How much there is, about.
    pub(super) size: u64,
    modified: Option<u32>,
}

impl Source {
    pub(super) async fn open(&self) -> Result<Content, Fault> {
        match self {
            Self::Pc(path) => {
                let path = path.clone();
                let open = move || -> io::Result<Content> {
                    let file = File::open(path)?;
                    let about = file.metadata()?;
                    let modified = about.modified()?.duration_since(UNIX_EPOCH).ok();
                    Ok(Content {
                        size: about.len(),
                        modified: modified.and_then(|time| time.as_secs().try_into().ok()),
                        end: End::pc(file),
                    })
                };
                let open = spawn_blocking(open).await;
                Ok(open.map_err(|_| Fault::new(FaultCode::IoError))??)
            }
            Self::Server {
                session,
                path,
                size,
                ..
            } => {
                let (session, attributes) = (session.clone(), FileAttributes::empty());
                let file = Opened::file(session, path, OpenFlags::READ, attributes).await?;
                Ok(Content {
                    end: End::Server(Arc::new(file)),
                    size: *size,
                    modified: None,
                })
            }
        }
    }

    /// For a copy that is not there yet. Those of Windows are made up, and with
    /// them everybody could write into the copy.
    fn mode(&self) -> Option<u32> {
        match self {
            Self::Server { session, mode, .. } if !session.has_windows => Some(mode & MODE),
            _ => None,
        }
    }
}

impl Content {
    /// The time, and on a server also the size, the owner and the permissions.
    pub(super) async fn about(&self) -> Result<FileAttributes, Fault> {
        match &self.end {
            End::Server(file) => file.stat().await,
            End::Pc(_) => Ok(times(self.modified)),
        }
    }
}

fn times(modified: Option<u32>) -> FileAttributes {
    FileAttributes {
        atime: modified,
        mtime: modified,
        ..FileAttributes::empty()
    }
}

fn permissions(mode: Option<u32>) -> FileAttributes {
    FileAttributes {
        permissions: mode,
        ..FileAttributes::empty()
    }
}

// --------------------------------------------------------------- the target

/// Puts the content of `source` at `target`. Without `expected` nothing may be
/// there. With it the file there is replaced as long as it is that one: it keeps
/// its owner and permissions, and a link to it stays a link.
pub(super) async fn put(
    flow: &Arc<Flow>,
    source: &Source,
    server: &Arc<Session>,
    target: &ServerPath,
    expected: Option<RemoteStamp>,
) -> Result<RemoteStamp, WriteError> {
    let Some(expected) = expected else {
        // Windows would only take a file for one that nobody may change.
        let mode = source.mode().filter(|_| !server.has_windows);
        let part = Part::make(flow, server, target, mode);
        let (content, part) = join!(biased; source.open(), part);
        return Ok(part?.fill(content, target, None).await?);
    };
    let (content, place) = join!(biased; source.open(), Place::of(flow, server, target, expected));
    match place? {
        Place::Beside(part, there) => Ok(part.fill(content, &there.path, Some(&there)).await?),
        Place::Itself(there) => there.write_over(flow, content?, server).await,
    }
}

/// A file that is to be replaced.
struct Original {
    /// Without links.
    path: ServerPath,
    about: FileAttributes,
}

enum Place {
    /// It takes the place of the other when it is whole.
    Beside(Part, Original),
    /// The content goes into the file that is there.
    Itself(Original),
}

impl Place {
    async fn of(
        flow: &Arc<Flow>,
        server: &Arc<Session>,
        target: &ServerPath,
        expected: RemoteStamp,
    ) -> Result<Self, Fault> {
        let sftp = &server.sftp;
        let (path, about) = join!(biased; sftp.realpath(target), sftp.stat(target));
        let about = about.map_err(fault).map_err(gone)?.attrs;
        let path = ServerPath::told(path.map_err(fault)?)?;
        let there = Original { path, about };
        there.is_still(expected, &there.about)?;
        // Windows does not tell who may do what with a file, so nobody could
        // give the same rights to another one.
        if server.has_windows || !server.extensions.contains_key(POSIX_RENAME) {
            return Ok(Self::Itself(there));
        }
        let mode = there.about.permissions.map(|mode| mode & MODE);
        let part = match Part::make(flow, server, &there.path, mode).await {
            Ok(part) => part,
            // The folder takes no new files.
            Err(fault) if fault.code == FaultCode::AccessDenied => return Ok(Self::Itself(there)),
            Err(fault) => return Err(fault),
        };
        match part.take_after(&there.about).await {
            Ok(true) => Ok(Self::Beside(part, there)),
            Ok(false) => {
                part.remove().await;
                Ok(Self::Itself(there))
            }
            Err(fault) => {
                part.remove().await;
                Err(fault)
            }
        }
    }
}

/// The file that was to be replaced is not there any more.
fn gone(fault: Fault) -> Fault {
    if fault.code == FaultCode::NotFound {
        return Fault::new(FaultCode::RemoteChanged);
    }
    fault
}

impl Original {
    fn is_still(&self, expected: RemoteStamp, now: &FileAttributes) -> Result<(), Fault> {
        if RemoteStamp::from(now) != expected {
            return Err(Fault::new(FaultCode::RemoteChanged));
        }
        Ok(())
    }

    /// Writes into the file that is there. The content can be from this very
    /// file: it can have another name, be on another server of the list as well,
    /// or be on a network drive of this PC. Nobody can be sure of that, so it is
    /// not emptied when it has the size of the content.
    async fn write_over(
        self,
        flow: &Arc<Flow>,
        content: Content,
        server: &Arc<Session>,
    ) -> Result<RemoteStamp, WriteError> {
        let (about, now) = join!(biased; content.about(), server.sftp.stat(&self.path));
        let (about, now) = (about?, now.map_err(fault).map_err(gone)?.attrs);
        self.is_still(RemoteStamp::from(&self.about), &now)?;
        let open = async |flags| {
            let nothing = FileAttributes::empty();
            Opened::file(server.clone(), &self.path, flags, nothing).await
        };
        let mut full = None;
        if now.size == Some(about.size.unwrap_or(content.size)) {
            let write_into = async {
                let file = open(OpenFlags::WRITE).await?;
                file.write(0, Vec::new()).await?;
                Ok(file)
            };
            match write_into.await {
                Ok(file) => full = Some(file),
                // Some servers only write a file anew. With another time it is
                // not the one that the content is from.
                Err(fault) if !is_about_all(&fault) && now.mtime != about.mtime => {}
                Err(fault) => return Err(gone(fault).into()),
            }
        }
        let is_full = full.is_some();
        let file = match full {
            Some(file) => file,
            None => {
                let empty = open(OpenFlags::WRITE | OpenFlags::TRUNCATE).await;
                empty.map_err(|fault| WriteError {
                    // Without an answer it can be empty by now.
                    partial: is_about_all(&fault),
                    fault: gone(fault),
                })?
            }
        };
        let write = async {
            let file = Arc::new(file);
            let to = End::Server(file.clone());
            let (written, about) = flow.copy_all(&content, to, is_full).await?;
            finish(&file, &self.path, written, times(about.mtime)).await
        };
        write.await.map_err(|fault| WriteError {
            fault,
            partial: true,
        })
    }
}

fn owner(file: &FileAttributes) -> (Option<u32>, Option<u32>) {
    (file.uid, file.gid)
}

/// The last requests about a file that has all its content. What it is given
/// besides is not worth a failure. Some servers only store it when it is closed,
/// so it is looked at after that.
async fn finish(
    file: &Opened,
    path: &ServerPath,
    written: u64,
    besides: FileAttributes,
) -> Result<RemoteStamp, Fault> {
    let look = file.session.sftp.stat(path);
    let (_, closed, told) = join!(biased; file.set(besides), file.close(), look);
    closed?;
    let stamp = RemoteStamp::from(&told.map_err(fault)?.attrs);
    if stamp.size != written {
        return Err(Fault::new(FaultCode::IoError));
    }
    Ok(stamp)
}

/// A file on the server that has another name until it is whole.
struct Part {
    flow: Arc<Flow>,
    file: Arc<Opened>,
    path: ServerPath,
    /// The permissions that it was made for.
    mode: Option<u32>,
}

impl Part {
    async fn make(
        flow: &Arc<Flow>,
        server: &Arc<Session>,
        beside: &ServerPath,
        mode: Option<u32>,
    ) -> Result<Self, Fault> {
        let path = beside.beside(part_name()?)?;
        // Whoever cleans up has to know it also when no answer comes.
        flow.parts().insert(path.clone());
        let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE;
        // Never open to more people than the file will be in the end.
        let attributes = permissions(mode.map(|mode| mode | 0o600));
        match Opened::file(server.clone(), &path, flags, attributes).await {
            Ok(file) => Ok(Self {
                flow: flow.clone(),
                file: Arc::new(file),
                path,
                mode,
            }),
            Err(fault) => {
                if !is_about_all(&fault) {
                    flow.parts().remove(&path);
                }
                Err(fault)
            }
        }
    }

    /// Gets the owner and the permissions of the file that it will replace. It
    /// is told whether that has worked.
    async fn take_after(&self, other: &FileAttributes) -> Result<bool, Fault> {
        let mode = permissions(self.mode);
        let (_, told) = join!(biased; self.file.set(mode.clone()), self.file.stat());
        let mut told = match told {
            Err(fault) if !is_about_all(&fault) => return Ok(false),
            told => told?,
        };
        if owner(&told) != owner(other) {
            // Only for root, and for the groups that somebody is in.
            let owner = FileAttributes {
                uid: other.uid,
                gid: other.gid,
                ..FileAttributes::empty()
            };
            let (set_owner, set_mode) = (self.file.set(owner), self.file.set(mode));
            (_, _, told) = {
                let (one, two, told) = join!(biased; set_owner, set_mode, self.file.stat());
                (one, two, told?)
            };
        }
        let about = |file: &FileAttributes| (owner(file), file.permissions.map(|it| it & MODE));
        Ok(about(&told) == about(other))
    }

    /// Fills it with `content` and gives it the name `target`, where only
    /// `there` may be.
    async fn fill(
        self,
        content: Result<Content, Fault>,
        target: &ServerPath,
        there: Option<&Original>,
    ) -> Result<RemoteStamp, Fault> {
        let done = async {
            let content = content?;
            let to = End::Server(self.file.clone());
            let (written, about) = self.flow.copy_all(&content, to, false).await?;
            // Those of a file which was there are right by now.
            let is_copy = there.is_none() && self.mode.is_some();
            let besides = FileAttributes {
                permissions: about.permissions.map(|it| it & MODE).filter(|_| is_copy),
                ..times(about.mtime)
            };
            let sftp = &self.file.session.sftp;
            let look = async {
                match there {
                    Some(_) => sftp.stat(target).await,
                    None => sftp.lstat(target).await,
                }
            };
            let finish = finish(&self.file, &self.path, written, besides);
            let (stamp, now) = join!(biased; finish, look);
            let stamp = stamp?;
            match there {
                Some(there) => {
                    let now = now.map_err(fault).map_err(gone)?.attrs;
                    there.is_still(RemoteStamp::from(&there.about), &now)?;
                    let swapped = sftp.posix_rename(&self.path, target).await;
                    swapped.map_err(fault)?;
                }
                None if now.is_ok() => return Err(Fault::new(FaultCode::DestinationExists)),
                None => rename_new(&self.file.session, &self.path, target).await?,
            }
            Ok(stamp)
        };
        let done = done.await;
        if done.is_ok() {
            self.flow.parts().remove(&self.path);
        } else {
            self.remove().await;
        }
        done
    }

    async fn remove(&self) {
        remove_part(
            &self.flow,
            &self.file.session,
            &self.path,
            self.file.close(),
        )
        .await;
    }
}

/// What a file is called until it is whole. No other has this name.
pub(super) fn part_name() -> Result<String, Fault> {
    let id = new_id()?.replace('-', "");
    Ok(format!(".projectpane-{}.part", &id[..16]))
}

/// Closes and removes a file that did not become whole. It stays in the list of
/// `flow` when that does not work.
async fn remove_part(
    flow: &Flow,
    server: &Session,
    path: &ServerPath,
    close: impl Future<Output = Result<(), Fault>>,
) {
    let (_, removed) = join!(biased; close, server.sftp.remove(path));
    if removed.is_ok() {
        flow.parts().remove(path);
    }
}

/// Copies the link at `source` itself to `target`, where only `there` may be.
pub(super) async fn put_link(
    flow: &Flow,
    server: &Session,
    source: &ServerPath,
    target: &ServerPath,
    there: There,
) -> Result<(), Fault> {
    let sftp = &server.sftp;
    let text = text(sftp.readlink(source).await.map_err(fault)?)?;
    if there == There::Nothing {
        let made = sftp.symlink(&text, target).await;
        return match made {
            Ok(_) => Ok(()),
            Err(error) => Err(refusal(server, target, error).await),
        };
    }
    let (old, from, to) = join!(
        biased;
        sftp.readlink(target),
        sftp.realpath(source),
        sftp.realpath(target),
    );
    if old.is_ok_and(|old| self::text(old).is_ok_and(|old| old == text)) {
        return Ok(());
    }
    // It would lead to itself, and what is there would be gone.
    let real = real_path(from)?;
    if real.is_some() && real == real_path(to)? {
        return Err(Fault::new(FaultCode::SameFile));
    }
    // Windows does not say where a link leads.
    let may_be_itself = server.has_windows && there != There::Link;
    if may_be_itself || !server.extensions.contains_key(POSIX_RENAME) {
        return Err(Fault::new(FaultCode::DestinationExists));
    }
    let part = target.beside(part_name()?)?;
    flow.parts().insert(part.clone());
    let swapped = async {
        let (made, now) = join!(
            biased;
            sftp.symlink(&text, &part),
            there_at(server, target, true),
        );
        made.map_err(fault)?;
        if now? != there {
            return Err(Fault::new(FaultCode::RemoteChanged));
        }
        let swapped = sftp.posix_rename(&part, target).await;
        swapped.map(drop).map_err(fault)
    };
    let swapped = swapped.await;
    if swapped.is_ok() {
        flow.parts().remove(&part);
    } else {
        remove_part(flow, server, &part, async { Ok(()) }).await;
    }
    swapped
}

/// What a link says about where it leads.
fn text(answer: Name) -> Result<SftpString, Fault> {
    let text = answer.files.into_iter().next().map(|file| file.filename);
    text.ok_or_else(|| Fault::new(FaultCode::ProtocolError))
}

/// `None` for a link that leads nowhere.
fn real_path(told: Result<Name, Error>) -> Result<Option<ServerPath>, Fault> {
    match told.map_err(fault).and_then(ServerPath::told) {
        Err(fault) if is_about_all(&fault) => Err(fault),
        told => Ok(told.ok()),
    }
}

// ----------------------------------------------------------------- the names

/// Why nothing new could get the name `path`. A server does not say that the
/// name is taken.
pub(super) async fn refusal(server: &Session, path: &ServerPath, error: Error) -> Fault {
    let is_about_name = |error: &Error| matches!(error, Error::Status(it) if it.status_code == StatusCode::BadMessage);
    if is_about_name(&error) {
        return Fault::new(FaultCode::NameNotAllowed);
    }
    let fault = fault(error);
    if !is_about_all(&fault) && server.sftp.lstat(path).await.is_ok() {
        return Fault::new(FaultCode::DestinationExists);
    }
    fault
}

/// Gives a file, a folder or a link another name that nothing has.
pub(super) async fn rename_new(
    server: &Session,
    from: &ServerPath,
    to: &ServerPath,
) -> Result<(), Fault> {
    let Err(error) = server.sftp.rename(from, to).await else {
        return Ok(());
    };
    let refused = refusal(server, to, error).await;
    let is_free = matches!(refused.code, FaultCode::AccessDenied | FaultCode::IoError);
    if is_free && server.extensions.contains_key(POSIX_RENAME) {
        // OpenSSH gives a file its new name by a hard link, as that replaces
        // nothing. Some disks do not have them.
        let renamed = server.sftp.posix_rename(from, to).await;
        return renamed.map(drop).map_err(fault);
    }
    Err(refused)
}
