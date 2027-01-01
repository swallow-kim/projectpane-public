//! Folders on servers in which something is about to change.
//!
//! A server only knows what is in them by its path. Something else can put a
//! link in the place of such a folder, or of one above it, and nobody has chosen
//! what is there. No request of SFTP prevents that, so there is a look right
//! before each change.
use super::{
    logins::Session,
    paths::ServerPath,
    scan::{Leads, folded, says},
    sftp::{fault, is_about_all, stat},
    windows::Way,
};
use crate::domain::{EntryKind, Fault, FaultCode};
use std::{
    ptr,
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{join, sync::Mutex, time::Instant};

/// Most of the time goes into the work itself when a look holds for as long as
/// this many of them take.
const HOLDS: u32 = 4;
/// But it never holds for longer.
pub(super) const A_MOMENT: Duration = Duration::from_millis(200);

#[derive(Debug)]
pub(super) struct Watched {
    /// Without links, as far as the server tells that.
    path: ServerPath,
    /// Not every server tells where a link leads that was chosen. Then it can be
    /// one all the same.
    may_be_link: bool,
    /// Only for Windows, where nobody is told that one leads elsewhere.
    way: Option<Way>,
    /// What is done in it cannot be undone.
    is_for_good: bool,
    /// Or why nothing more is done in it.
    seen: Mutex<Result<Seen, Fault>>,
}

/// What a folder was at the last look.
#[derive(Debug)]
struct Seen {
    /// It is not known before the first one.
    itself: Option<Itself>,
    last: Option<Last>,
}

/// When that look was, and until when it holds.
#[derive(Debug)]
struct Last {
    /// It says nothing to another connection. That can lead to another machine,
    /// and nobody has heard anything until it was there.
    session: Weak<Session>,
    start: Instant,
    end: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Itself {
    Folder,
    /// Some servers do not tell what it is.
    Unknown,
    /// With what it says.
    Link(Box<[u8]>),
}

impl Last {
    fn new(session: &Arc<Session>, start: Instant, holds: Duration) -> Self {
        Self {
            session: Arc::downgrade(session),
            start,
            end: start + holds,
        }
    }

    /// As long as this is there no other one can have the same address.
    fn is_over(&self, session: &Arc<Session>) -> bool {
        ptr::eq(self.session.as_ptr(), Arc::as_ptr(session))
    }
}

impl Watched {
    /// The folder of something that was chosen to be copied, whatever it is.
    pub(super) fn only_read(path: ServerPath, way: Option<Way>) -> Self {
        let first = None;
        Self {
            may_be_link: true,
            ..Self::new(path, way, first)
        }
    }

    /// The same when something else is done with what was chosen.
    pub(super) fn chosen(path: ServerPath, way: Option<Way>) -> Self {
        Self {
            is_for_good: true,
            ..Self::only_read(path, way)
        }
    }

    /// A folder that files go into. At the plan it was this, or a folder that
    /// does not lead elsewhere.
    pub(super) fn planned(path: ServerPath, leads: Option<&Leads>, way: Option<Way>) -> Self {
        let first = match leads {
            Some(Leads::Says(says)) => Some(Itself::Link(says.clone())),
            _ => None,
        };
        Self::new(path, way, first)
    }

    fn new(path: ServerPath, way: Option<Way>, first: Option<Itself>) -> Self {
        Self {
            path,
            may_be_link: false,
            way,
            is_for_good: false,
            seen: Mutex::new(Ok(Seen {
                itself: first,
                last: None,
            })),
        }
    }

    /// One that is in this one.
    pub(super) fn inside(&self, path: ServerPath, leads: Option<&Leads>) -> Self {
        let mut way = self.way.clone();
        if let Some(way) = &mut way {
            let junction = match leads {
                Some(Leads::Somewhere(junction)) => Some(*junction),
                _ => None,
            };
            way.push(path.clone(), junction);
        }
        Self {
            is_for_good: self.is_for_good,
            ..Self::planned(path, leads, way)
        }
    }

    /// We have just made it. So it is a folder, and needs no look for a moment.
    pub(super) async fn is_made(&self, session: &Arc<Session>) {
        let itself = None;
        let last = Some(Last::new(session, Instant::now(), A_MOMENT));
        *self.seen.lock().await = Ok(Seen { itself, last });
    }

    /// Why nothing more is done in it, if somebody has seen that.
    pub(super) async fn lost(&self) -> Option<Fault> {
        self.seen.lock().await.as_ref().err().cloned()
    }

    /// Fails when its path does not lead to it any more. Those that ask at the
    /// same time share one look, and it holds for a moment.
    pub(super) async fn look(&self, session: &Arc<Session>) -> Result<(), Fault> {
        self.look_unless(session, |last| Instant::now() < last.end)
            .await
    }

    /// The same for somebody who has just been told what is in it, or that
    /// something is not. An earlier look does not say that this was about the
    /// same folder.
    pub(super) async fn look_anew(&self, session: &Arc<Session>) -> Result<(), Fault> {
        let asked = Instant::now();
        self.look_unless(session, |last| asked < last.start).await
    }

    async fn look_unless(
        &self,
        session: &Arc<Session>,
        holds: impl Fn(&Last) -> bool,
    ) -> Result<(), Fault> {
        let mut seen = self.seen.lock().await;
        let before = match &*seen {
            Err(fault) => return Err(fault.clone()),
            Ok(Seen {
                last: Some(last), ..
            }) if last.is_over(session) && holds(last) => {
                return Ok(());
            }
            Ok(Seen { itself, .. }) => itself.clone(),
        };
        let start = Instant::now();
        let now = self.itself(session).await.and_then(|now| {
            let is_right = match &before {
                Some(before) => now == *before,
                None => self.may_be_link || !matches!(now, Itself::Link(_)),
            };
            is_right.then_some(now).ok_or_else(changed)
        });
        match now {
            Ok(now) => {
                let holds = match self.is_for_good {
                    true => (start.elapsed() * HOLDS).min(A_MOMENT),
                    false => A_MOMENT,
                };
                *seen = Ok(Seen {
                    itself: Some(now),
                    last: Some(Last::new(session, start, start.elapsed() + holds)),
                });
                Ok(())
            }
            Err(fault) => {
                // Another connection can still tell it.
                if !is_about_all(&fault) {
                    *seen = Err(fault.clone());
                }
                Err(fault)
            }
        }
    }

    /// What is there now, unless that is somewhere else.
    async fn itself(&self, session: &Arc<Session>) -> Result<Itself, Fault> {
        let (sftp, path) = (&session.sftp, &self.path);
        let way = async {
            match &self.way {
                Some(way) => way.look(session).await,
                None => Ok(()),
            }
        };
        let (told, real, way) = join!(biased; sftp.lstat(path), sftp.realpath(path), way);
        let told = stat(&told.map_err(fault)?.attrs);
        let real = ServerPath::told(real.map_err(fault)?)?;
        way?;
        let fold = |path: &ServerPath| folded(path.trimmed(), session.has_windows);
        if fold(&real) != fold(path) {
            return Err(changed());
        }
        match told.kind {
            EntryKind::Folder => Ok(Itself::Folder),
            EntryKind::Unknown => Ok(Itself::Unknown),
            EntryKind::Link => says(session, path).await.map(Itself::Link),
            EntryKind::File => Err(changed()),
        }
    }
}

pub(super) fn changed() -> Fault {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::remote::{RemotePath, ServerName};
    use russh_sftp::{
        protocol::{Attrs, File, FileAttributes, Name, SftpString, StatusCode},
        server::{Handler, run},
    };
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::duplex;

    /// On this server each path leads to a folder, or else to a link.
    #[derive(Clone, Default)]
    struct Folders {
        are_links: Arc<AtomicBool>,
    }

    impl Folders {
        async fn connect(&self) -> Arc<Session> {
            let (ours, its) = duplex(1 << 10);
            run(its, self.clone()).await;
            Arc::new(Session::over(ours).await)
        }

        fn become_links(&self) {
            self.are_links.store(true, Ordering::Relaxed);
        }
    }

    impl Handler for Folders {
        type Error = StatusCode;

        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }

        async fn lstat(&mut self, id: u32, _: SftpString) -> Result<Attrs, StatusCode> {
            let mode = match self.are_links.load(Ordering::Relaxed) {
                true => 0o120_777,
                false => 0o040_755,
            };
            let attrs = FileAttributes {
                permissions: Some(mode),
                ..FileAttributes::empty()
            };
            Ok(Attrs { id, attrs })
        }

        async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
            let files = vec![File::dummy(path)];
            Ok(Name { id, files })
        }

        async fn readlink(&mut self, id: u32, _: SftpString) -> Result<Name, StatusCode> {
            let files = vec![File::dummy("/data")];
            Ok(Name { id, files })
        }
    }

    fn site() -> Watched {
        let server = ServerName::parse("web").unwrap();
        let site = RemotePath::new(server, "/srv/site").unwrap();
        Watched::planned(ServerPath::from(&site), None, None)
    }

    /// The next connection can lead to another machine, and until it was there
    /// nobody has heard anything.
    #[tokio::test(start_paused = true)]
    async fn a_look_does_not_hold_for_another_connection() {
        for is_made in [false, true] {
            let server = Folders::default();
            let (one, other) = (server.connect().await, server.connect().await);
            let site = site();
            match is_made {
                true => site.is_made(&one).await,
                false => site.look(&one).await.unwrap(),
            }

            server.become_links();

            assert_eq!(site.look(&one).await, Ok(()), "{is_made}");
            assert_eq!(site.look(&other).await, Err(changed()), "{is_made}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_look_for_what_was_just_told_is_never_older_than_that() {
        let server = Folders::default();
        let session = server.connect().await;
        let site = site();
        site.look(&session).await.unwrap();
        site.look_anew(&session).await.unwrap();

        server.become_links();

        assert_eq!(site.look(&session).await, Ok(()));
        assert_eq!(site.look_anew(&session).await, Err(changed()));
    }
}
