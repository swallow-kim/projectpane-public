//! One login to a server: which question gets a stored password, and which one
//! goes to the person.
//!
//! A stored password is given once per connection, only to the server it was
//! stored for, and never again after a server refused it. Everything else that
//! ssh.exe asks is shown to the person: new host keys, codes and the passwords
//! of jump hosts.
use crate::{
    domain::{
        Fault, FaultCode,
        remote::{CredentialKey, ServerName},
    },
    platform::{
        credentials::{CredentialStore, Secret},
        ssh::{
            askpass::Question,
            launch::{LoginMode, RemoteRun, ResolvedTarget, SshClient, SshEnd, SshTarget},
        },
    },
    services::id::new_id,
};
use russh_sftp::client::{Config, RawSftpSession, rawsession::Limits};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    io,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, ReadBuf},
    sync::{mpsc, oneshot},
    time::{Instant, sleep_until, timeout},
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
    Password { refused: bool },
    /// The passphrase of a key file on this PC.
    Passphrase { file: String, refused: bool },
    /// Anything else, such as a code or the password of a jump host. It is
    /// never stored.
    Other { refused: bool },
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
    /// The person typed something that is not stored, so another login asks
    /// again.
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
}

pub struct Connection {
    pub session: Session,
    pub end: SshEnd,
    pub login: LoginRecord,
}

pub struct Logins {
    credentials: Arc<dyn CredentialStore>,
    /// Stored passwords that did not open their server. Sending them again and
    /// again could lock the account.
    refused: Mutex<HashSet<CredentialKey>>,
}

impl Logins {
    pub fn new(credentials: Arc<dyn CredentialStore>) -> Self {
        Self {
            credentials,
            refused: Mutex::default(),
        }
    }

    /// Ends ssh.exe again when it fails or is dropped before it is done.
    pub async fn connect(
        &self,
        ssh: &SshClient,
        target: &SshTarget,
        mode: LoginMode,
        prompts: &PromptSender,
    ) -> Result<Connection, Fault> {
        let (sender, mut questions) = mpsc::channel(1);
        let (resolved, mut stream) = tokio::try_join!(
            ssh.resolve(target),
            ssh.open(target, mode, RemoteRun::Sftp, sender)
        )?;
        let mut login = Login {
            logins: self,
            server: target.name(),
            target: &resolved,
            silent: mode != LoginMode::Ask,
            prompts,
            own: stream.end.process,
            answers: Vec::new(),
        };

        let first = Arc::new(OnceLock::new());
        let reader = FirstByte {
            inner: stream.reader,
            first: first.clone(),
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
                            secret = login.answer(&question) => secret?,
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
            if first.get().is_some_and(|byte| *byte != 0) {
                return Err(Fault::new(FaultCode::RemoteNoise));
            }
            return Err(Fault::new(login.failed(stream.end.reason().await)));
        };
        stream.end.logged_in();
        sftp.set_timeout(REQUEST.as_secs());
        let mut limits = Limits::default();
        if version.extensions.contains_key("limits@openssh.com") {
            let told = sftp.limits().await;
            limits = told
                .map_err(|_| Fault::new(FaultCode::RemoteDisconnected))?
                .into();
            sftp.set_limits(limits);
        }
        // Last, so that nothing is stored for a login that is given up.
        let record = login.succeeded();
        Ok(Connection {
            session: Session {
                sftp,
                limits,
                extensions: version.extensions,
            },
            end: stream.end,
            login: record,
        })
    }

    /// Removes a stored password.
    pub fn forget(&self, key: &CredentialKey) -> Result<(), Fault> {
        self.credentials.remove(key)?;
        self.refused().remove(key);
        Ok(())
    }

    /// These are known to be right, whatever the last login looked like.
    pub fn trust(&self, keys: &[CredentialKey]) {
        self.refused().retain(|key| !keys.contains(key));
    }

    fn refused(&self) -> MutexGuard<'_, HashSet<CredentialKey>> {
        self.refused.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// When Windows cannot read it, the person types.
    fn stored(&self, key: &CredentialKey) -> Option<Secret> {
        self.credentials.read(key).ok().flatten()
    }

    /// Stores a password that has just worked, if that is wanted.
    fn keep(&self, key: &CredentialKey, secret: &Secret, save: bool) -> Result<Kept, Fault> {
        let known = self.stored(key);
        let kept = if known.is_some_and(|known| known.expose() == secret.expose()) {
            Kept::Before
        } else if save {
            self.credentials.write(key, secret)?;
            Kept::Now
        } else {
            // What is stored did not work, or nobody would have been asked.
            let _ = self.credentials.remove(key);
            Kept::Not
        };
        self.refused().remove(key);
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
    silent: bool,
    prompts: &'a PromptSender,
    /// The ssh.exe that logs in to the server itself. It starts others for
    /// jump hosts.
    own: u32,
    answers: Vec<Answer>,
}

struct Answer {
    asked_by: u32,
    text: String,
    key: Option<CredentialKey>,
    from: From,
}

enum From {
    Store,
    Person { secret: Secret, save: bool },
}

impl Answer {
    /// The same question again means that the answer was wrong. A server that
    /// takes a password in two ways asks for it in two ways.
    fn is_asked_again_by(&self, later: &Self) -> bool {
        self.asked_by == later.asked_by
            && (self.text == later.text || self.key.is_some() && self.key == later.key)
    }
}

impl Login<'_> {
    async fn answer(&mut self, question: &Question) -> Result<Secret, Fault> {
        if let Some(host_key) = new_host_key(&question.text) {
            if self.silent {
                return Err(Fault::new(FaultCode::LoginNeeded));
            }
            self.ask(host_key, &question.text).await?;
            return Ok(Secret::new("yes"));
        }
        let asked_by = question.asked_by;
        let mut answer = Answer {
            asked_by,
            text: question.text.clone(),
            // A passphrase opens a file on this PC, whichever server it is for.
            key: credential_for(&question.text, self.target)
                .filter(|key| asked_by == self.own || matches!(key, CredentialKey::KeyFile { .. })),
            from: From::Store,
        };
        let mut refused = false;
        for before in &self.answers {
            if before.is_asked_again_by(&answer) {
                refused = true;
                self.refuse(before);
            }
        }
        if let Some(key) = &answer.key {
            refused |= self.logins.refused().contains(key);
            if !refused && let Some(secret) = self.logins.stored(key) {
                self.answers.push(answer);
                return Ok(secret);
            }
        }
        if self.silent {
            return Err(Fault::new(FaultCode::LoginNeeded));
        }
        let kind = match &answer.key {
            Some(CredentialKey::Login { .. }) => PromptKind::Password { refused },
            Some(CredentialKey::KeyFile { path }) => PromptKind::Passphrase {
                file: path.clone(),
                refused,
            },
            None => PromptKind::Other { refused },
        };
        let LoginAnswer { secret, save } = self.ask(kind, &question.text).await?;
        let typed = Secret::new(secret.expose());
        answer.from = From::Person { secret, save };
        self.answers.push(answer);
        Ok(typed)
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

    fn refuse(&self, answer: &Answer) {
        if let Answer {
            key: Some(key),
            from: From::Store,
            ..
        } = answer
        {
            self.logins.refused().insert(key.clone());
        }
    }

    /// What to tell the person. `code` is why ssh.exe ended.
    fn failed(&self, code: FaultCode) -> FaultCode {
        // The answers before the last one were good enough to go on. Some
        // servers hang up after a wrong password without a word, and then the
        // next login has to ask as well.
        if code != FaultCode::SftpUnavailable
            && let Some(last) = self.answers.last()
        {
            self.refuse(last);
        }
        match code {
            // A person can answer what was not asked.
            FaultCode::AuthFailed | FaultCode::KeyFileExposed | FaultCode::HostKeyRejected
                if self.silent =>
            {
                FaultCode::LoginNeeded
            }
            code => code,
        }
    }

    fn succeeded(&self) -> LoginRecord {
        let mut record = LoginRecord::default();
        for (n, answer) in self.answers.iter().enumerate() {
            let mut later = self.answers[n + 1..].iter();
            if later.any(|later| answer.is_asked_again_by(later)) {
                continue;
            }
            match (&answer.key, &answer.from) {
                (Some(key), From::Store) => record.credentials.push(key.clone()),
                (Some(key), From::Person { secret, save }) => {
                    match self.logins.keep(key, secret, *save) {
                        Ok(Kept::Before) => record.credentials.push(key.clone()),
                        Ok(Kept::Now) => {
                            record.credentials.push(key.clone());
                            record.new.push(key.clone());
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
    let (before, after) = rest.split_once(" key fingerprint is ")?;
    let fingerprint = after.split_whitespace().next()?.trim_end_matches('.');
    Some(PromptKind::HostKey {
        // Its address stands behind it.
        host: host.split(" (").next()?.to_owned(),
        algorithm: before.split_whitespace().next_back()?.to_owned(),
        fingerprint: fingerprint.to_owned(),
    })
}

/// What a question asks for, if that can be stored. Anything that does not
/// clearly ask for the password of `target` or the passphrase of a key can not.
pub fn credential_for(prompt: &str, target: &ResolvedTarget) -> Option<CredentialKey> {
    let prompt = prompt.trim_end();
    if let Some(rest) = prompt.strip_prefix("Enter passphrase for key '") {
        return CredentialKey::key_file(rest.strip_suffix("':")?);
    }
    let shown = target.alias.as_deref().unwrap_or(&target.host);
    let is_target = |who: &str| {
        who.rsplit_once('@')
            .is_some_and(|(user, host)| user == target.user && host.eq_ignore_ascii_case(shown))
    };
    let asked = if let Some(who) = prompt.strip_suffix("'s password:") {
        // Names that are longer are cut off, and then they are not compared.
        is_target(who)
    } else {
        // What the server itself asks. ssh.exe says who asks since version 8.7.
        let words = match prompt
            .strip_prefix('(')
            .and_then(|text| text.split_once(") "))
        {
            Some((who, words)) if is_target(who) => words,
            None if target.direct => prompt,
            _ => return None,
        }
        .to_lowercase();
        ["password:", "password for ", "암호:", "비밀번호:"]
            .iter()
            .any(|start| words.starts_with(start))
    };
    asked
        .then(|| CredentialKey::login(&target.user, &target.host, target.port))
        .flatten()
}

/// Remembers the first byte of a stream.
struct FirstByte<R> {
    inner: R,
    first: Arc<OnceLock<u8>>,
}

impl<R: AsyncRead + Unpin> AsyncRead for FirstByte<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        let result = Pin::new(&mut self.inner).poll_read(context, buffer);
        if let Some(byte) = buffer.filled().get(before) {
            let _ = self.first.set(*byte);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(direct: bool) -> ResolvedTarget {
        ResolvedTarget {
            user: "deploy".into(),
            host: "db.example.com".into(),
            alias: None,
            port: 22,
            direct,
        }
    }

    #[test]
    fn only_a_question_for_the_target_gets_its_password() {
        let login = CredentialKey::login("deploy", "db.example.com", 22);
        let key = CredentialKey::key_file(r"C:\keys\id");
        for (prompt, jump_host, wanted) in [
            (
                "deploy@db.example.com's password: ",
                "with or without",
                &login,
            ),
            (
                "(deploy@db.example.com) Password: ",
                "with or without",
                &login,
            ),
            (
                "(deploy@db.example.com) Password for deploy@db: ",
                "with or without",
                &login,
            ),
            ("(deploy@db.example.com) 암호: ", "with or without", &login),
            ("Password: ", "without", &login),
            ("Password: ", "with", &None),
            (
                "deploy@jump.example.com's password: ",
                "with or without",
                &None,
            ),
            (
                "(deploy@jump.example.com) Password: ",
                "with or without",
                &None,
            ),
            ("root@db.example.com's password: ", "with or without", &None),
            (
                "Deploy@db.example.com's password: ",
                "with or without",
                &None,
            ),
            (
                "(deploy@db.example.com) Verification code: ",
                "with or without",
                &None,
            ),
            (
                "(deploy@db.example.com) New password: ",
                "with or without",
                &None,
            ),
            (
                "(deploy@db.example.com) Password & code: ",
                "with or without",
                &None,
            ),
            ("Verification code: ", "without", &None),
            ("", "without", &None),
            (
                r"Enter passphrase for key 'C:\keys\id': ",
                "with or without",
                &key,
            ),
        ] {
            for direct in [true, false] {
                let word = if direct { "without" } else { "with" };
                if jump_host.split(" or ").any(|text| text == word) {
                    let got = credential_for(prompt, &target(direct));
                    assert_eq!(&got, wanted, "{prompt:?} {word} a jump host");
                }
            }
        }
    }

    #[test]
    fn a_server_with_an_alias_is_asked_for_by_that_name() {
        let target = ResolvedTarget {
            alias: Some("Main-DB".into()),
            ..target(false)
        };
        assert_eq!(
            credential_for("deploy@main-db's password: ", &target),
            CredentialKey::login("deploy", "db.example.com", 22)
        );
        assert_eq!(
            credential_for("deploy@db.example.com's password: ", &target),
            None
        );
    }

    #[test]
    fn the_fingerprint_is_found_in_the_question() {
        let text = "The authenticity of host '[127.0.0.1]:2222 ([127.0.0.1]:2222)' can't be \
            established.\nED25519 key fingerprint is SHA256:OdBNyMRYFOuWaj7Ahb+NV4huzi2iDGh0.\n\
            This key is not known by any other names.\n\
            Are you sure you want to continue connecting (yes/no/[fingerprint])? ";
        let wanted = PromptKind::HostKey {
            host: "[127.0.0.1]:2222".into(),
            algorithm: "ED25519".into(),
            fingerprint: "SHA256:OdBNyMRYFOuWaj7Ahb+NV4huzi2iDGh0".into(),
        };
        assert_eq!(new_host_key(text), Some(wanted));
        // A server can ask whatever it likes, but not in the name of ssh.exe.
        assert_eq!(new_host_key(&format!("(deploy@db) {text}")), None);
        assert_eq!(new_host_key("(deploy@db) Continue (yes/no)? "), None);
    }
}
