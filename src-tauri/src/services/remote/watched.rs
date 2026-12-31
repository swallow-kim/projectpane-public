//! Folders on servers in which something is about to change for good.
//!
//! A server only knows what is in them by its path. Something else can put a
//! link in the place of such a folder, or of one above it, and nobody has chosen
//! what is there. No request of SFTP prevents that, so there is a look right
//! before each change.
use super::{
    logins::Session,
    paths::ServerPath,
    scan::folded,
    sftp::{fault, stat},
    windows::Junctions,
};
use crate::domain::{EntryKind, Fault, FaultCode};
use std::{sync::Arc, time::Duration};
use tokio::{join, sync::Mutex, time::Instant};

/// Most of the time goes into the work itself when a look holds for as long as
/// this many of them take.
const HOLDS: u32 = 4;
/// But it never holds for longer.
const A_MOMENT: Duration = Duration::from_millis(200);

pub(super) struct Watched {
    /// Without links, as far as the server tells that.
    path: ServerPath,
    /// Not every server tells where a link leads that was chosen.
    may_be_link: bool,
    /// Only for Windows, where nobody is told that one leads elsewhere: folders
    /// on the way that must not be junctions.
    way: Option<(Junctions, Vec<ServerPath>)>,
    seen: Mutex<Seen>,
}

enum Seen {
    Nothing,
    /// What it was, and how long that holds.
    There(EntryKind, Instant),
    Lost(Fault),
}

impl Watched {
    /// The folder of something that was chosen.
    pub(super) fn chosen(path: ServerPath, way: Option<(Junctions, Vec<ServerPath>)>) -> Self {
        Self::new(path, true, way)
    }

    /// One that is in this one.
    pub(super) fn inside(&self, path: ServerPath, may_be_link: bool) -> Self {
        let mut way = self.way.clone();
        if let Some((_, way)) = &mut way {
            way.push(path.clone());
        }
        Self::new(path, may_be_link, way)
    }

    fn new(path: ServerPath, may_be_link: bool, way: Option<(Junctions, Vec<ServerPath>)>) -> Self {
        let seen = Mutex::new(Seen::Nothing);
        Self {
            path,
            may_be_link,
            way,
            seen,
        }
    }

    /// Fails when its path does not lead to it any more. Those that ask at the
    /// same time share one look.
    pub(super) async fn look(&self, session: &Arc<Session>) -> Result<(), Fault> {
        let mut seen = self.seen.lock().await;
        let before = match &*seen {
            Seen::Lost(fault) => return Err(fault.clone()),
            Seen::There(_, end) if Instant::now() < *end => return Ok(()),
            Seen::There(kind, _) => Some(*kind),
            Seen::Nothing => None,
        };
        let start = Instant::now();
        let kind = self.kind(session).await.and_then(|kind| {
            let is_same = match before {
                Some(before) => kind == before,
                None => match kind {
                    EntryKind::File => false,
                    EntryKind::Link => self.may_be_link,
                    // Some servers do not tell what it is.
                    EntryKind::Folder | EntryKind::Unknown => true,
                },
            };
            is_same.then_some(kind).ok_or_else(changed)
        });
        match kind {
            Ok(kind) => {
                let holds = (start.elapsed() * HOLDS).min(A_MOMENT);
                *seen = Seen::There(kind, Instant::now() + holds);
                Ok(())
            }
            Err(fault) => {
                *seen = Seen::Lost(fault.clone());
                Err(fault)
            }
        }
    }

    /// What is there now, unless that is somewhere else.
    async fn kind(&self, session: &Arc<Session>) -> Result<EntryKind, Fault> {
        let (sftp, path) = (&session.sftp, &self.path);
        let junctions = async {
            match &self.way {
                Some((junctions, way)) => junctions.are_there(session, way).await,
                None => Ok(false),
            }
        };
        let (told, real, are_junctions) =
            join!(biased; sftp.lstat(path), sftp.realpath(path), junctions);
        let told = stat(&told.map_err(fault)?.attrs);
        let real = ServerPath::told(real.map_err(fault)?)?;
        let fold = |path: &ServerPath| folded(path.trimmed(), session.has_windows);
        match fold(&real) == fold(path) && !are_junctions? {
            true => Ok(told.kind),
            false => Err(changed()),
        }
    }
}

fn changed() -> Fault {
    Fault::new(FaultCode::RemoteChanged)
}

/// Waits for `others` and for a look at what is about to change. The look is
/// sent last, and once more when the others take longer than a moment. So it is
/// never old when all of this is done.
pub(super) async fn then_look<T, L, F>(
    others: impl Future<Output = Result<T, Fault>>,
    look: impl Fn() -> F,
) -> Result<(T, L), Fault>
where
    F: Future<Output = Result<L, Fault>>,
{
    let first = async {
        let seen = look().await;
        (seen, Instant::now())
    };
    let (others, (seen, then)) = join!(biased; others, first);
    let others = others?;
    let seen = match then.elapsed() < A_MOMENT {
        true => seen,
        false => look().await,
    };
    Ok((others, seen?))
}
