//! What is different on servers with Windows. They tell a junction as a folder
//! like any other, although all that is in it belongs to another one.
use super::{
    logins::Session,
    paths::ServerPath,
    sftp::{FSYNC, POSIX_RENAME, STATVFS, fault, is_about_all, is_refusal},
    watched::changed,
};
use crate::domain::{Fault, FaultCode, remote::drive};
use russh_sftp::{
    client::{RawSftpSession, error::Error},
    protocol::{FileAttributes, StatusCode},
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use tokio::{join, task::JoinSet};

/// Whether a server has Windows. There a backslash stands between two folders,
/// so none is left in the answer. The drives need not say it, as some servers
/// only show one folder.
pub(super) async fn has_windows(sftp: &RawSftpSession) -> Result<bool, Error> {
    let real = async |path: &[u8]| match sftp.realpath(path).await {
        Ok(real) => Ok(real.files.into_iter().next().map(|file| file.filename)),
        Err(Error::Status(_)) => Ok(None),
        Err(error) => Err(error),
    };
    if let Some(top) = real(b"/.\\.").await? {
        return Ok(!top.contains(&b'\\'));
    }
    // It may say nothing about the top. The folder that a login begins in is
    // nothing to hide.
    let home = real(b".").await?.map(|home| home.to_vec());
    let mut home = home.unwrap_or_default();
    if drive(&home).is_some() {
        return Ok(true);
    }
    while home.ends_with(b"/") {
        home.pop();
    }
    match sftp.stat([&home[..], b"/.\\."].concat()).await {
        Ok(_) => Ok(true),
        // Whoever cannot say it either is taken for Windows. More is asked and
        // less is allowed then.
        Err(Error::Status(status)) => Ok(status.status_code != StatusCode::NoSuchFile),
        Err(error) => Err(error),
    }
}

/// Tells junctions from folders. Only for a server with Windows.
#[derive(Clone, Copy, Debug)]
pub(super) struct Junctions {
    /// What the server says when it is asked where a folder leads that is
    /// certainly none. Without that nobody can tell them.
    folder: Option<StatusCode>,
}

/// A folder that is one. Nobody is told where it leads, but when it was made,
/// as far as the server is known to tell that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Junction(Option<u32>);

impl Junctions {
    /// `None` when the server does not have Windows.
    pub(super) async fn of(session: &Session) -> Result<Option<Self>, Fault> {
        if !session.has_windows {
            return Ok(None);
        }
        let ask = async || {
            let says = has_said(session, &ServerPath::top()).await?;
            Ok(Self {
                folder: says.flatten(),
            })
        };
        session
            .junctions
            .get_or_try_init(ask)
            .await
            .copied()
            .map(Some)
    }

    /// Whether it is certain that a server tells them. It can say the same about
    /// both, and its answer about a folder does not show that. `home` is the
    /// folder that a login begins in.
    async fn are_told(self, session: &Session, home: &ServerPath) -> Result<bool, Fault> {
        let ask = async || {
            // Every profile has both. The second one is a junction for programs
            // that do not know the first one.
            let (folder, junction) = (home.inside(b"AppData")?, home.inside(b"Application Data")?);
            let folder = has_said(session, &folder).await?;
            let junction = has_said(session, &junction).await?;
            Ok(match (folder, junction) {
                (_, Some(junction)) if junction == self.folder => false,
                (Some(folder), Some(_)) if folder == self.folder => true,
                // This one is from Windows itself, and all of its versions do.
                _ => {
                    let has = |name| session.extensions.contains_key(name);
                    self.folder == Some(StatusCode::Failure)
                        && [FSYNC, STATVFS, POSIX_RENAME].into_iter().all(has)
                }
            })
        };
        let is_certain = session.tells_junctions.get_or_try_init(ask).await;
        is_certain.copied()
    }

    pub(super) fn can_be_told(self) -> bool {
        self.folder.is_some()
    }

    /// `None` when nobody can tell.
    pub(super) async fn is_one(
        self,
        session: &Session,
        path: &ServerPath,
    ) -> Result<Option<bool>, Fault> {
        match self.folder {
            None => Ok(None),
            folder => Ok(Some(where_to(session, path).await? != folder)),
        }
    }

    /// The junction at `path`. It is `None` for another folder, and also when
    /// nobody can tell.
    pub(super) async fn at(
        self,
        session: &Session,
        path: &ServerPath,
    ) -> Result<Option<Junction>, Fault> {
        let (is_one, told) = join!(biased; self.is_one(session, path), session.sftp.lstat(path));
        if is_one? != Some(true) {
            return Ok(None);
        }
        let told = told.map_err(fault)?.attrs;
        // Another program could tell the time of the folder that it leads to.
        Ok(Some(Junction(
            told.mtime.filter(|_| session.answers_in_order()),
        )))
    }
}

/// Which of the folders that somebody has chosen something in are junctions, and
/// which of those above them.
pub(super) struct Known {
    junctions: Junctions,
    /// `None` when nobody can tell.
    found: Option<HashMap<ServerPath, Junction>>,
}

impl Known {
    /// `None` when the server does not have Windows.
    pub(super) async fn of(
        session: &Arc<Session>,
        folders: impl Iterator<Item = &ServerPath>,
    ) -> Result<Option<Self>, Fault> {
        match Junctions::of(session).await? {
            Some(junctions) => Self::find(junctions, session, folders).await.map(Some),
            None => Ok(None),
        }
    }

    /// The same for somebody who removes everything in the folders. What is only
    /// likely is not enough for that. `home` is the folder that a login begins in.
    pub(super) async fn for_good(
        session: &Arc<Session>,
        folders: impl Iterator<Item = &ServerPath>,
        home: &ServerPath,
    ) -> Result<Option<Self>, Fault> {
        let Some(mut junctions) = Junctions::of(session).await? else {
            return Ok(None);
        };
        if junctions.folder.is_some() && !junctions.are_told(session, home).await? {
            junctions.folder = None;
        }
        Self::find(junctions, session, folders).await.map(Some)
    }

    async fn find(
        junctions: Junctions,
        session: &Arc<Session>,
        folders: impl Iterator<Item = &ServerPath>,
    ) -> Result<Self, Fault> {
        if junctions.folder.is_none() {
            let found = None;
            return Ok(Self { junctions, found });
        }
        let mut asked = JoinSet::new();
        for folder in folders.flat_map(ServerPath::way).collect::<HashSet<_>>() {
            let session = session.clone();
            asked.spawn(async move {
                let junction = junctions.at(&session, &folder);
                let junction = session.budget.look(junction).await;
                junction.map(|junction| (folder, junction))
            });
        }
        let mut found = HashMap::new();
        while let Some(answer) = asked.join_next().await {
            let (folder, junction) = answer.map_err(|_| Fault::new(FaultCode::IoError))??;
            found.extend(junction.map(|junction| (folder, junction)));
        }
        let found = Some(found);
        Ok(Self { junctions, found })
    }

    /// Whether at least one of them is one, or can be.
    pub(super) fn may_have_some(&self) -> bool {
        self.found.as_ref().is_none_or(|found| !found.is_empty())
    }

    /// All folders down to this one, which is one of them. There are none when
    /// nobody can tell.
    pub(super) fn way(&self, folder: &ServerPath) -> Way {
        let folders = self.found.iter().flat_map(|found| {
            let way = folder.way().into_iter();
            way.map(|folder| {
                let junction = found.get(&folder).copied();
                (folder, junction)
            })
        });
        Way {
            junctions: self.junctions,
            folders: folders.collect(),
        }
    }

    /// The same for what goes on also when nobody can tell.
    pub(super) fn way_if_told(&self, folder: &ServerPath) -> Option<Way> {
        self.found.as_ref().map(|_| self.way(folder))
    }
}

/// The folders down to something on a server with Windows, as they were when
/// somebody has chosen it. The server does not say that it is not the same when
/// one of them has become a junction, or another one.
#[derive(Clone, Debug)]
pub(super) struct Way {
    junctions: Junctions,
    folders: Vec<(ServerPath, Option<Junction>)>,
}

impl Way {
    /// The next folder on the way.
    pub(super) fn push(&mut self, folder: ServerPath, junction: Option<Junction>) {
        self.folders.push((folder, junction));
    }

    /// Fails when one of them is not the same any more, or when nobody can tell.
    pub(super) async fn look(&self, session: &Arc<Session>) -> Result<(), Fault> {
        let junctions = self.junctions;
        if junctions.folder.is_none() && !self.folders.is_empty() {
            return Err(Fault::new(FaultCode::UnsupportedProvider));
        }
        let mut asked = JoinSet::new();
        for (folder, before) in self.folders.clone() {
            let session = session.clone();
            asked.spawn(async move {
                let is_same = async {
                    Ok::<_, Fault>(match before {
                        // Nothing more is asked about most of them.
                        None => junctions.is_one(&session, &folder).await? == Some(false),
                        before => junctions.at(&session, &folder).await? == before,
                    })
                };
                let is_same = session.budget.look(is_same).await?;
                is_same.then_some(()).ok_or_else(changed)
            });
        }
        while let Some(answer) = asked.join_next().await {
            answer.map_err(|_| Fault::new(FaultCode::IoError))??;
        }
        Ok(())
    }
}

/// The folder that a login begins in, when a junction can be on the way to it or
/// to what was chosen. It has another path too then, and the server does not say
/// which.
pub(super) struct HiddenHome(pub(super) ServerPath);

impl HiddenHome {
    /// Whether a folder is this one. It is when nothing differs that is told
    /// about both. Fails when nobody can say it.
    pub(super) async fn is_at(&self, session: &Session, path: &ServerPath) -> Result<bool, Fault> {
        // Something can go on in it, or on the way to it. Then an answer is not
        // right any more when the other one comes.
        for _ in 0..3 {
            let other = async { session.sftp.stat(path).await.map_err(fault) };
            let (before, other, after) = match session.answers_in_order() {
                true => join!(biased; self.now(session), other, self.now(session)),
                false => (
                    self.now(session).await,
                    other.await,
                    self.now(session).await,
                ),
            };
            let home = match (before?, after?) {
                // Nobody has to be able to log in there.
                (None, None) => return Ok(false),
                (Some(before), Some(after)) if !is_another(&before, &after) => after,
                _ => continue,
            };
            let other = other?.attrs;
            if is_another(&home, &other) {
                return Ok(false);
            }
            let is_told = [home, other]
                .iter()
                .all(|folder| folder.mtime.is_some() && folder.permissions.is_some());
            let refusal = || Fault::new(FaultCode::UnsupportedProvider);
            return is_told.then_some(true).ok_or_else(refusal);
        }
        Err(changed())
    }

    /// `None` when it is not there.
    async fn now(&self, session: &Session) -> Result<Option<FileAttributes>, Fault> {
        match session.sftp.stat(&self.0).await.map_err(fault) {
            Ok(home) => Ok(Some(home.attrs)),
            Err(fault) if fault.code == FaultCode::NotFound => Ok(None),
            Err(fault) => Err(fault),
        }
    }
}

/// Whether something differs that is told about both of these folders.
fn is_another(one: &FileAttributes, other: &FileAttributes) -> bool {
    let told = |folder: &FileAttributes| {
        let all = [folder.mtime, folder.permissions, folder.uid, folder.gid];
        all.map(|told| told.map(u64::from))
            .into_iter()
            .chain([folder.size])
    };
    let mut both = told(one).zip(told(other)).filter_map(|(a, b)| a.zip(b));
    both.any(|(one, other)| one != other)
}

/// `None` when the server tells where it leads. That is so for links, and for
/// junctions it says that they are something else.
async fn where_to(session: &Session, path: &ServerPath) -> Result<Option<StatusCode>, Fault> {
    match session.sftp.readlink(path).await {
        Ok(_) => Ok(None),
        // That is no answer to this question.
        Err(error) if !is_refusal(&error) => Err(fault(error)),
        Err(Error::Status(status)) => Ok(Some(status.status_code)),
        Err(error) => Err(fault(error)),
    }
}

/// The same answer, or `None` when it says nothing about what is there.
async fn has_said(
    session: &Session,
    path: &ServerPath,
) -> Result<Option<Option<StatusCode>>, Fault> {
    use StatusCode::{NoSuchFile, OpUnsupported, PermissionDenied};
    match where_to(session, path).await {
        Ok(Some(NoSuchFile | OpUnsupported | PermissionDenied)) => Ok(None),
        Ok(says) => Ok(Some(says)),
        Err(fault) if is_about_all(&fault) => Err(fault),
        Err(_) => Ok(None),
    }
}
