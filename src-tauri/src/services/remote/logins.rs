//! One login to a server: which question gets a stored password, and which one
//! goes to the person.
//!
//! A stored password is given once per connection, only to the server it was
//! stored for. One that did not work is held back until the person has typed one
//! that does. It stays in Windows, as a server can also mean the code behind it.
//! Everything else that ssh.exe asks is shown to the person: new host keys,
//! codes and the passwords of jump hosts.
use super::{
    ANSWER,
    budget::Budget,
    turns::Turns,
    windows::{Junctions, has_windows},
};
use crate::{
    domain::{
        Fault, FaultCode,
        remote::{CredentialKey, ServerName},
    },
    platform::{
        credentials::{CredentialStore, Secret, Stored},
        ssh::{
            askpass::Question,
            launch::{
                LoginMode, RemoteRun, ResolvedTarget, SshClient, SshEnd, SshStream, SshTarget,
            },
        },
    },
    services::id::new_id,
};
use russh_sftp::client::{Config, RawSftpSession, rawsession::Limits};
use serde::Serialize;
use std::{
    collections::HashMap,
    io, mem,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, atomic::AtomicBool},
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, ReadBuf},
    join,
    sync::{OnceCell, mpsc, oneshot},
    time::{Instant, sleep_until, timeout, timeout_at},
};

/// As long as a person may take for one question.
const PERSON: Duration = Duration::from_secs(600);
/// As long as a server may take between two questions. Most give up by
/// themselves after this time, and some wait for an approval on a phone.
const LOGIN: Duration = Duration::from_secs(120);
/// As long as a server may take for one request after the login.
const REQUEST: Duration = Duration::from_secs(60);

/// `refused`: the last answer or the stored one did not open the server.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PromptKind {
    /// The key of a server that is not known yet. Every answer means yes.
    HostKey {
        host: String,
        algorithm: String,
        fingerprint: String,
    },
    /// The password of the server itself.
    Password { refused: Option<Refused> },
    /// The passphrase of a key file on this PC.
    Passphrase {
        file: String,
        refused: Option<Refused>,
    },
    /// Anything else, such as a code or the password of a jump host. It is
    /// never stored.
    Other { refused: bool },
}

/// The answer before, which did not work.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub struct Refused {
    /// It was the stored one.
    pub stored: bool,
    /// It was to be stored, or was already.
    pub save: bool,
}

#[derive(Debug)]
pub struct LoginAnswer {
    pub secret: Secret,
    /// Store it once the login has worked.
    pub save: bool,
}

/// A question for the person.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    pub id: String,
    pub server: ServerName,
    /// Who logs in where, such as `user@host`.
    pub address: String,
    #[serde(flatten)]
    pub kind: PromptKind,
    /// What ssh.exe asks, word for word.
    pub text: String,
}

#[derive(Debug)]
pub struct LoginPrompt {
    pub prompt: Prompt,
    /// `None` cancels the login. It closes when nobody waits for the answer any
    /// more.
    pub answer: oneshot::Sender<Option<LoginAnswer>>,
}

pub type PromptSender = mpsc::Sender<LoginPrompt>;

/// What it took to get in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoginRecord {
    /// The stored passwords that opened the server.
    pub credentials: Vec<CredentialKey>,
    /// Those of them that this login has stored.
    pub new: Vec<CredentialKey>,
    /// The person typed something that is not stored or touched a security
    /// key, so another login needs them again.
    pub typed: bool,
    /// Windows did not take a password that should have been stored.
    pub not_stored: bool,
}

/// A server that lets us in.
pub struct Session {
    pub sftp: RawSftpSession,
    pub limits: Limits,
    /// What the server can do beyond the basics.
    pub extensions: HashMap<String, String>,
    /// What it says about files is different then.
    pub has_windows: bool,
    /// It can only change permissions by following links, whatever it offers.
    pub(super) is_old: AtomicBool,
    /// Whether it takes what a new link says before the path of that, as OpenSSH
    /// does, once somebody has made one.
    pub(super) says_first: OnceCell<bool>,
    /// How it tells junctions, once somebody had to know it.
    pub(super) junctions: OnceCell<Junctions>,
    /// Whether that is certain, once somebody was to remove something there.
    pub(super) tells_junctions: OnceCell<bool>,
    /// Who has logged in where. The name in the list can be given to another
    /// server while this one is still connected.
    pub(super) address: String,
    /// The same for everybody who logs in there.
    pub(super) machine: String,
    /// The same for all servers.
    pub(super) turns: Arc<Turns>,
    pub(super) budget: Arc<Budget>,
    heard: Arc<Heard>,
    /// Whoever works over it has one of these.
    claims: Arc<()>,
}

impl Session {
    /// As long as this lives the session is in use.
    pub(super) fn claim(&self) -> Arc<()> {
        self.claims.clone()
    }

    pub(super) fn is_in_use(&self) -> bool {
        Arc::strong_count(&self.claims) > 1
    }

    /// `None` when the server says nothing at all for `time`. One that is slow
    /// answers what others have asked before, and is not stuck.
    pub(super) async fn unless_silent<T>(
        &self,
        time: Duration,
        answer: impl Future<Output = T>,
    ) -> Option<T> {
        tokio::pin!(answer);
        let mut since = Instant::now();
        loop {
            if let Ok(answer) = timeout_at(since + time, &mut answer).await {
                return Some(answer);
            }
            since = self.heard.last().filter(|last| *last > since)?;
        }
    }

    /// The answer to something that nobody has to have, unless the server says
    /// nothing at all. A pane can wait behind it when it uses the same connection,
    /// so that is not for long then.
    pub(super) async fn patiently<T>(
        &self,
        answer: impl Future<Output = Result<T, Fault>>,
    ) -> Result<T, Fault> {
        let time = match self.budget.is_shared() {
            true => ANSWER,
            false => REQUEST,
        };
        let answer = self.unless_silent(time, answer).await;
        answer.unwrap_or_else(|| Err(Fault::new(FaultCode::Timeout)))
    }

    #[cfg(test)]
    pub(super) async fn over(stream: tokio::io::DuplexStream) -> Self {
        let heard = Arc::<Heard>::default();
        let (reader, writer) = tokio::io::split(stream);
        let reader = Hearing {
            inner: reader,
            heard: heard.clone(),
        };
        let sftp = RawSftpSession::new(tokio::io::join(reader, writer));
        let version = sftp.init().await.unwrap();
        sftp.set_timeout(REQUEST.as_secs());
        Self {
            sftp,
            limits: Limits::default(),
            extensions: version.extensions,
            has_windows: false,
            is_old: AtomicBool::new(false),
            says_first: OnceCell::new(),
            junctions: OnceCell::new(),
            tells_junctions: OnceCell::new(),
            address: String::new(),
            machine: String::new(),
            turns: Arc::default(),
            budget: Arc::new(Budget::new(true, None)),
            heard,
            claims: Arc::default(),
        }
    }
}

pub struct Connection {
    pub session: Session,
    pub end: SshEnd,
    pub login: LoginRecord,
}

/// Why there is no connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub fault: Fault,
    /// Without the person another login would fail as well, or give a password
    /// again that may be wrong.
    pub needs_person: bool,
}

impl std::convert::From<Fault> for Failure {
    fn from(fault: Fault) -> Self {
        Self {
            fault,
            needs_person: false,
        }
    }
}

pub struct Logins {
    credentials: Arc<dyn CredentialStore>,
    /// Servers whose stored password did not work the last time. The person
    /// types instead: sending it again and again could lock the account.
    held_back: Mutex<HashMap<ServerName, Held>>,
    turns: Arc<Turns>,
}

/// Why a stored password is not given.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    /// The server has not said what was wrong.
    InDoubt,
    Refused,
}

/// An entry of Windows. What is there for somebody else is not used.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    key: CredentialKey,
    user: String,
}

impl Logins {
    pub fn new(credentials: Arc<dyn CredentialStore>) -> Self {
        Self {
            credentials,
            held_back: Mutex::default(),
            turns: Arc::default(),
        }
    }

    /// Ends ssh.exe again when it fails or is dropped before it is done.
    pub async fn connect(
        &self,
        ssh: &SshClient,
        target: &SshTarget,
        mode: LoginMode,
        prompts: &PromptSender,
    ) -> Result<Connection, Failure> {
        self.log_in(ssh, target, mode, prompts, false).await
    }

    /// One more connection to a server that one is open to, without the person.
    /// Some servers turn the second one down, so a failure says nothing about
    /// the stored password that has opened the first.
    pub async fn connect_again(
        &self,
        ssh: &SshClient,
        target: &SshTarget,
        saved: bool,
    ) -> Result<Connection, Fault> {
        let (prompts, _nobody) = mpsc::channel(1);
        let mode = LoginMode::Silent { saved };
        let result = self.log_in(ssh, target, mode, &prompts, true).await;
        result.map_err(|failure| failure.fault)
    }

    async fn log_in(
        &self,
        ssh: &SshClient,
        target: &SshTarget,
        mode: LoginMode,
        prompts: &PromptSender,
        again: bool,
    ) -> Result<Connection, Failure> {
        let (sender, questions) = mpsc::channel(1);
        let (resolved, stream) = tokio::try_join!(
            ssh.resolve(target),
            ssh.open(target, mode, RemoteRun::Sftp, sender)
        )?;
        let mut login = Login {
            logins: self,
            server: target.name(),
            target: &resolved,
            mode,
            again,
            prompts,
            own: stream.end.process,
            answers: Vec::new(),
            in_doubt: false,
            held_back: false,
            touched: false,
        };
        let result = login.get_in(stream, questions).await;
        result.map_err(|fault| login.failure(&fault))
    }

    /// Removes a stored password.
    pub fn forget(&self, key: &CredentialKey) -> Result<(), Fault> {
        self.credentials.remove(key)?;
        self.release(key);
        Ok(())
    }

    /// The server did not take its stored password. Also for what is known from
    /// an earlier run of the app.
    pub fn refuse(&self, server: &ServerName) {
        self.held_back().insert(server.clone(), Held::Refused);
    }

    pub fn is_refused(&self, server: &ServerName) -> bool {
        self.held_back().get(server) == Some(&Held::Refused)
    }

    fn is_held_back(&self, server: &ServerName) -> bool {
        self.held_back().contains_key(server)
    }

    fn release(&self, key: &CredentialKey) {
        if let CredentialKey::Server(server) = key {
            self.held_back().remove(server);
        }
    }

    /// Gives a stored password another name.
    pub fn rename(&self, from: &CredentialKey, to: &CredentialKey) -> Result<(), Fault> {
        if let Some(Stored { user, secret }) = self.credentials.read(from)? {
            self.credentials.write(to, &user, &secret)?;
        }
        self.forget(from)
    }

    /// Whether Windows has this entry, for whomever it is.
    pub fn has(&self, key: &CredentialKey) -> bool {
        // One that cannot be read now is still there.
        self.credentials
            .read(key)
            .map_or(true, |stored| stored.is_some())
    }

    fn held_back(&self) -> MutexGuard<'_, HashMap<ServerName, Held>> {
        self.held_back
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// When Windows cannot read it, the person types.
    fn stored(&self, entry: &Entry) -> Option<Secret> {
        let stored = self.credentials.read(&entry.key).ok()??;
        (stored.user == entry.user).then_some(stored.secret)
    }

    /// Stores a password that has just worked, if that is wanted.
    fn keep(&self, entry: &Entry, secret: &Secret, save: bool) -> Result<Kept, Fault> {
        let Entry { key, user } = entry;
        let known = self.stored(entry);
        let kept = if known.is_some_and(|known| known.expose() == secret.expose()) {
            Kept::Before
        } else if save {
            self.credentials.write(key, user, secret)?;
            Kept::Now
        } else {
            // What is stored did not work, or nobody would have been asked.
            let _ = self.credentials.remove(key);
            Kept::Not
        };
        self.release(key);
        Ok(kept)
    }
}

/// Since when a password is stored.
enum Kept {
    Not,
    Before,
    Now,
}

/// The questions of one ssh.exe and what they were answered.
struct Login<'a> {
    logins: &'a Logins,
    server: &'a ServerName,
    target: &'a ResolvedTarget,
    mode: LoginMode,
    /// The server has let us in a moment ago.
    again: bool,
    prompts: &'a PromptSender,
    /// The ssh.exe that logs in to the server itself. It starts others for
    /// jump hosts.
    own: u32,
    answers: Vec<Answer>,
    /// The stored password was given last, and nothing shows yet that the server
    /// took it.
    in_doubt: bool,
    /// The server wants the password, and the stored one is not given.
    held_back: bool,
    /// A security key waited for the person.
    touched: bool,
}

struct Answer {
    asked_by: u32,
    text: String,
    /// Where it can be stored.
    entry: Option<Entry>,
    from: From,
}

enum From {
    Store,
    Person { secret: Secret, save: bool },
}

const STORED: Refused = Refused {
    stored: true,
    save: true,
};

impl Answer {
    /// What to tell the person if it did not work.
    fn refused(&self) -> Refused {
        match self.from {
            From::Store => STORED,
            From::Person { save, .. } => Refused {
                stored: false,
                save,
            },
        }
    }

    /// The same question again means that the answer was wrong. A server that
    /// takes a password in two ways asks for it in two ways.
    fn is_asked_again_by(&self, later: &Self) -> bool {
        self.asked_by == later.asked_by
            && (self.text == later.text || self.entry.is_some() && self.entry == later.entry)
    }
}

impl Login<'_> {
    async fn get_in(
        &mut self,
        mut stream: SshStream,
        mut questions: mpsc::Receiver<Question>,
    ) -> Result<Connection, Fault> {
        let heard = Arc::<Heard>::default();
        let reader = Hearing {
            inner: stream.reader,
            heard: heard.clone(),
        };
        let mut sftp = RawSftpSession::new_with_config(
            tokio::io::join(reader, stream.writer),
            Config {
                // The first answer comes after the whole login, and `LOGIN` and
                // `PERSON` limit that.
                request_timeout_secs: 24 * 60 * 60,
                ..Config::default()
            },
        );
        let answered = {
            let version = sftp.init();
            tokio::pin!(version);
            let mut patience = Instant::now() + LOGIN;
            loop {
                tokio::select! {
                    version = &mut version => break version,
                    Some(question) = questions.recv() => {
                        let secret = tokio::select! {
                            // ssh.exe is gone, so nobody needs the answer.
                            version = &mut version => break version,
                            secret = self.answer(&question) => secret?,
                        };
                        let _ = question.answer.send(secret);
                        patience = Instant::now() + LOGIN;
                    }
                    () = sleep_until(patience) => {
                        return Err(Fault::new(FaultCode::HostUnreachable));
                    }
                }
            }
        };
        let Ok(version) = answered else {
            // An SFTP answer begins with its length, so with a zero.
            if heard.first.get().is_some_and(|byte| *byte != 0) {
                return Err(Fault::new(FaultCode::RemoteNoise));
            }
            return Err(Fault::new(stream.end.reason().await));
        };
        self.in_doubt = false;
        stream.end.logged_in();
        sftp.set_timeout(REQUEST.as_secs());
        let ask_limits = async {
            match version.extensions.contains_key("limits@openssh.com") {
                true => sftp.limits().await.map(|told| Some(told.into())),
                false => Ok(None),
            }
        };
        let (limits, has_windows) = join!(biased; ask_limits, has_windows(&sftp));
        let gone = |_| Fault::new(FaultCode::RemoteDisconnected);
        let (limits, has_windows) = (limits.map_err(gone)?, has_windows.map_err(gone)?);
        if let Some(limits) = limits {
            sftp.set_limits(limits);
        }
        let limits = limits.unwrap_or_default();
        // Last, so that nothing is stored for a login that is given up.
        let record = self.succeeded();
        Ok(Connection {
            session: Session {
                sftp,
                limits,
                extensions: version.extensions,
                has_windows,
                is_old: AtomicBool::new(false),
                says_first: OnceCell::new(),
                junctions: OnceCell::new(),
                tells_junctions: OnceCell::new(),
                address: self.target.identity(),
                machine: self.target.machine(),
                turns: self.logins.turns.clone(),
                // Another one is only for jobs.
                budget: Arc::new(Budget::new(!self.again, limits.open_handles)),
                heard,
                claims: Arc::default(),
            },
            end: stream.end,
            login: record,
        })
    }

    fn is_silent(&self) -> bool {
        self.mode != LoginMode::Ask
    }

    async fn answer(&mut self, question: &Question) -> Result<Secret, Fault> {
        // It was good enough to go on, or the same is asked again.
        let in_doubt = mem::take(&mut self.in_doubt);
        if question.text.is_empty() {
            if self.is_silent() {
                return Err(Fault::new(FaultCode::LoginNeeded));
            }
            self.touched = true;
            return Ok(Secret::new(""));
        }
        if let Some(host_key) = new_host_key(&question.text) {
            if self.is_silent() {
                return Err(Fault::new(FaultCode::LoginNeeded));
            }
            self.ask(host_key, &question.text).await?;
            return Ok(Secret::new("yes"));
        }
        let asked_by = question.asked_by;
        let mut answer = Answer {
            asked_by,
            text: question.text.clone(),
            entry: self.entry_for(question),
            from: From::Store,
        };
        let mut refused = self.last_answer_to(&answer).map(Answer::refused);
        if refused == Some(STORED) && in_doubt && !self.again {
            // With another question in between, that answer can be the wrong one.
            self.logins.refuse(self.server);
            self.held_back = true;
        }
        if refused.is_none()
            && let Some(entry) = &answer.entry
            && let Some(secret) = self.logins.stored(entry)
        {
            let is_password = matches!(entry.key, CredentialKey::Server(_));
            if !is_password || !self.logins.is_held_back(self.server) {
                // A passphrase only goes to ssh.exe, which tries it on the file
                // and asks again for a wrong one.
                self.in_doubt = is_password;
                self.answers.push(answer);
                return Ok(secret);
            }
            self.held_back = true;
            refused = Some(STORED);
        }
        if self.is_silent() {
            return Err(Fault::new(FaultCode::LoginNeeded));
        }
        let kind = match (&answer.entry, key_file_of(&question.text)) {
            (None, _) => PromptKind::Other {
                refused: refused.is_some(),
            },
            (Some(_), None) => PromptKind::Password { refused },
            (Some(_), Some(file)) => PromptKind::Passphrase {
                file: file.to_owned(),
                refused,
            },
        };
        let LoginAnswer { secret, save } = self.ask(kind, &question.text).await?;
        let typed = Secret::new(secret.expose());
        answer.from = From::Person { secret, save };
        self.answers.push(answer);
        Ok(typed)
    }

    fn entry_for(&self, question: &Question) -> Option<Entry> {
        let key = credential_for(&question.text, self.server, self.target)?;
        let user = match &key {
            // The one that asks can also be a jump host.
            CredentialKey::Server(_) if question.asked_by != self.own => return None,
            CredentialKey::Server(_) => self.target.identity(),
            // This opens a file on this PC, whichever server it is for.
            CredentialKey::KeyFile { path } => path.clone(),
        };
        Some(Entry { key, user })
    }

    async fn ask(&self, kind: PromptKind, text: &str) -> Result<LoginAnswer, Fault> {
        let cancelled = || Fault::new(FaultCode::Cancelled);
        let (answer, answered) = oneshot::channel();
        let prompt = LoginPrompt {
            prompt: Prompt {
                id: new_id()?,
                server: self.server.clone(),
                address: self.target.address(),
                kind,
                text: text.to_owned(),
            },
            answer,
        };
        self.prompts.send(prompt).await.map_err(|_| cancelled())?;
        match timeout(PERSON, answered).await {
            Ok(Ok(Some(answer))) => Ok(answer),
            Ok(_) => Err(cancelled()),
            // The person has not closed the question, but is not there.
            Err(_) => Err(Fault::new(FaultCode::LoginNeeded)),
        }
    }

    /// The last answer to the same question. It did not work.
    fn last_answer_to(&self, asked: &Answer) -> Option<&Answer> {
        let mut answers = self.answers.iter().rev();
        answers.find(|before| before.is_asked_again_by(asked))
    }

    /// What a login that did not work says about the next one, and what to tell
    /// the person.
    fn failure(&self, fault: &Fault) -> Failure {
        // Here the login has worked, and something else has not.
        let let_in = matches!(
            fault.code,
            FaultCode::SftpUnavailable | FaultCode::RemoteNoise
        );
        let in_doubt = self.in_doubt && !let_in && !self.again;
        if in_doubt {
            // Some servers hang up after a wrong password without a word.
            let held = match fault.code {
                FaultCode::AuthFailed => Held::Refused,
                _ => Held::InDoubt,
            };
            self.logins.held_back().insert(self.server.clone(), held);
        }
        let code = match fault.code {
            // A person can answer what was not asked.
            FaultCode::AuthFailed | FaultCode::KeyFileExposed | FaultCode::HostKeyRejected
                if self.is_silent() =>
            {
                FaultCode::LoginNeeded
            }
            code => code,
        };
        let is_known = self.mode == LoginMode::Silent { saved: true };
        Failure {
            fault: Fault::new(code),
            needs_person: in_doubt || self.held_back || is_known && code == FaultCode::LoginNeeded,
        }
    }

    fn succeeded(&self) -> LoginRecord {
        let mut record = LoginRecord {
            typed: self.touched,
            ..LoginRecord::default()
        };
        for (n, answer) in self.answers.iter().enumerate() {
            let mut later = self.answers[n + 1..].iter();
            if later.any(|later| answer.is_asked_again_by(later)) {
                continue;
            }
            match (&answer.entry, &answer.from) {
                (Some(entry), From::Store) => record.credentials.push(entry.key.clone()),
                (Some(entry), From::Person { secret, save }) => {
                    match self.logins.keep(entry, secret, *save) {
                        Ok(Kept::Before) => record.credentials.push(entry.key.clone()),
                        Ok(Kept::Now) => {
                            record.credentials.push(entry.key.clone());
                            record.new.push(entry.key.clone());
                        }
                        Ok(Kept::Not) => record.typed = true,
                        Err(_) => {
                            record.typed = true;
                            record.not_stored = true;
                        }
                    }
                }
                (None, _) => record.typed = true,
            }
        }
        record
    }
}

/// What the question whether to trust a server is about.
fn new_host_key(text: &str) -> Option<PromptKind> {
    if !text.contains("(yes/no") {
        return None;
    }
    let rest = text.strip_prefix("The authenticity of host '")?;
    let (host, _) = rest.split_once("' can't be established")?;
    // Since 10.1 there is a colon behind it, and no full stop at the end.
    let (before, after) = rest.split_once(" key fingerprint is")?;
    let after = after.strip_prefix(':').unwrap_or(after);
    let fingerprint = after.split_whitespace().next()?.trim_end_matches('.');
    Some(PromptKind::HostKey {
        // Its address stands behind it.
        host: host.split(" (").next()?.to_owned(),
        algorithm: before.split_whitespace().next_back()?.to_owned(),
        fingerprint: fingerprint.to_owned(),
    })
}

/// The key file whose passphrase a question asks for.
fn key_file_of(prompt: &str) -> Option<&str> {
    let file = prompt.strip_prefix("Enter passphrase for key '")?;
    file.trim_end().strip_suffix("':")
}

/// What a question asks for, if that can be stored. Anything that does not
/// clearly ask for the password of `server`, which is at `target`, or for the
/// passphrase of a key can not.
pub fn credential_for(
    prompt: &str,
    server: &ServerName,
    target: &ResolvedTarget,
) -> Option<CredentialKey> {
    if let Some(file) = key_file_of(prompt) {
        return CredentialKey::key_file(file);
    }
    let prompt = prompt.trim_end();
    let shown = target.alias.as_deref().unwrap_or(&target.host);
    let is_target = |who: &str| {
        who.rsplit_once('@')
            .is_some_and(|(user, host)| user == target.user && host.eq_ignore_ascii_case(shown))
    };
    let asked = if let Some(who) = prompt.strip_suffix("'s password:") {
        // Names that are longer are cut off, and then they are not compared.
        is_target(who)
    } else {
        // What the server itself asks, behind the words of ssh.exe about who
        // that is.
        let (who, words) = prompt.strip_prefix('(')?.split_once(") ")?;
        let words = words.to_lowercase();
        let mut starts = ["password:", "password for ", "암호:", "비밀번호:"].iter();
        is_target(who) && starts.any(|start| words.starts_with(start))
    };
    asked.then(|| CredentialKey::Server(server.clone()))
}

/// Remembers the first byte of a stream.
struct Hearing<R> {
    inner: R,
    heard: Arc<Heard>,
}

/// The first thing that the server has said, and when it has said the last one.
#[derive(Default)]
struct Heard {
    first: OnceLock<u8>,
    last: Mutex<Option<Instant>>,
}

impl Heard {
    fn lock(&self) -> MutexGuard<'_, Option<Instant>> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn last(&self) -> Option<Instant> {
        *self.lock()
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for Hearing<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        let result = Pin::new(&mut self.inner).poll_read(context, buffer);
        let new = &buffer.filled()[before..];
        if let Some(byte) = new.first() {
            let _ = self.heard.first.set(*byte);
            *self.heard.lock() = Some(Instant::now());
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::pending;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt, duplex},
        time::sleep,
    };

    fn target() -> ResolvedTarget {
        ResolvedTarget {
            user: "deploy".into(),
            host: "db.example.com".into(),
            alias: None,
            port: 22,
        }
    }

    fn web() -> ServerName {
        ServerName::parse("web").unwrap()
    }

    /// What others have asked before can still be answered.
    #[tokio::test(start_paused = true)]
    async fn a_server_is_silent_from_the_last_thing_that_it_has_said() {
        let (ours, mut its) = duplex(1 << 10);
        let began = Instant::now();
        tokio::spawn(async move {
            let length = its.read_u32().await.unwrap();
            its.read_exact(&mut vec![0; length as usize]).await.unwrap();
            its.write_all(&[0, 0, 0, 5, 2, 0, 0, 0, 3]).await.unwrap();
            sleep(Duration::from_secs(5)).await;
            // The answer to something that nobody waits for any more.
            let status = [101, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            its.write_u32(status.len() as u32).await.unwrap();
            its.write_all(&status).await.unwrap();
            pending::<()>().await;
        });
        let session = Session::over(ours).await;

        let answer = session.unless_silent(ANSWER, pending::<()>()).await;

        assert_eq!(answer, None);
        assert_eq!(began.elapsed().as_secs(), 5 + ANSWER.as_secs());
    }

    #[test]
    fn only_a_question_for_the_target_gets_its_password() {
        let password = Some(CredentialKey::Server(web()));
        let key = CredentialKey::key_file(r"C:\keys\id");
        for (prompt, wanted) in [
            ("deploy@db.example.com's password: ", &password),
            ("(deploy@db.example.com) Password: ", &password),
            (
                "(deploy@db.example.com) Password for deploy@db: ",
                &password,
            ),
            ("(deploy@db.example.com) 암호: ", &password),
            ("deploy@jump.example.com's password: ", &None),
            ("(deploy@jump.example.com) Password: ", &None),
            ("root@db.example.com's password: ", &None),
            ("Deploy@db.example.com's password: ", &None),
            ("(deploy@db.example.com) Verification code: ", &None),
            ("(deploy@db.example.com) New password: ", &None),
            ("(deploy@db.example.com) Password & code: ", &None),
            // ssh.exe always says who asks.
            ("Password: ", &None),
            ("Verification code: ", &None),
            ("", &None),
            (r"Enter passphrase for key 'C:\keys\id': ", &key),
        ] {
            let got = credential_for(prompt, &web(), &target());
            assert_eq!(&got, wanted, "{prompt:?}");
        }
    }

    #[test]
    fn a_server_with_an_alias_is_asked_for_by_that_name() {
        let target = ResolvedTarget {
            alias: Some("Main-DB".into()),
            ..target()
        };
        let asked = |prompt| credential_for(prompt, &web(), &target);
        assert_eq!(
            asked("deploy@main-db's password: "),
            Some(CredentialKey::Server(web()))
        );
        assert_eq!(asked("deploy@db.example.com's password: "), None);
    }

    #[test]
    fn the_fingerprint_is_found_in_the_question() {
        // The second way is the one of 10.1 and newer.
        for told in [
            "is SHA256:OdBNyMRYFOuWaj7Ahb+NV4huzi2iDGh0.",
            "is: SHA256:OdBNyMRYFOuWaj7Ahb+NV4huzi2iDGh0",
        ] {
            let text = format!(
                "The authenticity of host '[127.0.0.1]:2222 ([127.0.0.1]:2222)' can't be \
                 established.\nED25519 key fingerprint {told}\n\
                 This key is not known by any other names.\n\
                 Are you sure you want to continue connecting (yes/no/[fingerprint])? "
            );
            let wanted = PromptKind::HostKey {
                host: "[127.0.0.1]:2222".into(),
                algorithm: "ED25519".into(),
                fingerprint: "SHA256:OdBNyMRYFOuWaj7Ahb+NV4huzi2iDGh0".into(),
            };
            assert_eq!(new_host_key(&text), Some(wanted));
            // A server can ask whatever it likes, but not in the name of ssh.exe.
            assert_eq!(new_host_key(&format!("(deploy@db) {text}")), None);
        }
        assert_eq!(new_host_key("(deploy@db) Continue (yes/no)? "), None);
    }
}
