//! The questions of ssh.exe: passwords, codes and new host keys.
//!
//! ssh.exe starts `SSH_ASKPASS` with the question as its only argument and
//! reads one line from its output. That program is this app's own helper, which
//! hands the question to the app over a pipe and prints the answer. The helper
//! knows its part from an environment variable and never from an argument: the
//! question can hold any text a server chose.
use super::pipe::{OwnerOnly, random_name};
use crate::platform::{
    credentials::Secret,
    worker_job::{WorkerJob, parent_of},
};
use std::{
    env,
    ffi::OsStr,
    fs::OpenOptions,
    future::pending,
    io::{self, Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::timeout,
};
use windows_sys::Win32::{
    Foundation::ERROR_PIPE_BUSY, Storage::FileSystem::SECURITY_IDENTIFICATION,
    System::Pipes::GetNamedPipeClientProcessId,
};

pub(super) const PIPE_ENV: &str = "PROJECTPANE_ASKPASS_PIPE";
const MAX_QUESTION_BYTES: usize = 64 * 1024;
/// ssh.exe reads no more of an answer, and would send what it has read.
pub const MAX_ANSWER_BYTES: usize = 1023;
/// For the steps between the two programs, where nobody has to think.
const SOON: Duration = Duration::from_secs(5);

/// Runs as the helper when ssh.exe started this program as one, and gives the
/// exit code. Any other code than 0 means to ssh.exe that there is no answer.
pub fn helper_main() -> Option<i32> {
    let pipe = env::var_os(PIPE_ENV)?;
    // Not a question: ssh.exe says that a security key waits for a touch, and
    // Windows shows its own window for that. The app only hears that it is so.
    if env::var_os("SSH_ASKPASS_PROMPT").is_some_and(|kind| kind == "none") {
        let _ = ask(&pipe, b"");
        return Some(0);
    }
    let question = env::args_os().nth(1).unwrap_or_default();
    let answered = ask(&pipe, question.to_string_lossy().as_bytes()).and_then(|answer| {
        let mut out = io::stdout();
        out.write_all(answer.expose().as_bytes())?;
        out.write_all(b"\n")?;
        out.flush()
    });
    Some(i32::from(answered.is_err()))
}

fn ask(pipe: &OsStr, question: &[u8]) -> io::Result<Secret> {
    let deadline = Instant::now() + SOON;
    let mut stream = loop {
        let opened = OpenOptions::new()
            .read(true)
            .write(true)
            // The other end may see who this is, but not act in their name.
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(pipe);
        match opened {
            Err(error)
                if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                    && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(20));
            }
            other => break other?,
        }
    };
    stream.write_all(&(question.len() as u32).to_le_bytes())?;
    stream.write_all(question)?;
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let mut answer = vec![0; u32::from_le_bytes(length) as usize];
    stream.read_exact(&mut answer)?;
    String::from_utf8(answer)
        .map(Secret::new)
        .map_err(io::Error::other)
}

/// One question. ssh.exe waits until it is answered or ended. Without an answer
/// it has to be ended: it would take no answer for an empty password and send
/// that.
#[derive(Debug)]
pub struct Question {
    /// Empty when a security key waits for a touch. Any answer will do then.
    pub text: String,
    /// The process that asks: the ssh.exe the app started, or one that this
    /// one started for a jump host.
    pub asked_by: u32,
    pub answer: oneshot::Sender<Secret>,
}

/// Takes the questions of one ssh.exe until it is dropped.
pub(super) struct Asking {
    pub(super) pipe: String,
    task: JoinHandle<()>,
}

impl Drop for Asking {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Asking {
    /// Only processes of `job` are heard. It holds ssh.exe and what that
    /// starts.
    pub(super) fn start(
        job: Arc<WorkerJob>,
        security: Arc<OwnerOnly>,
        questions: mpsc::Sender<Question>,
    ) -> io::Result<Self> {
        let pipe = random_name()?;
        let mut waiting = security.create(ServerOptions::new().first_pipe_instance(true), &pipe)?;
        let name = pipe.clone();
        let task = tokio::spawn(async move {
            while waiting.connect().await.is_ok() {
                let Ok(next) = security.create(&mut ServerOptions::new(), &name) else {
                    break;
                };
                let helper = std::mem::replace(&mut waiting, next);
                // One at a time, as ssh.exe asks them.
                let _ = serve(helper, &job, &questions).await;
            }
        });
        Ok(Self { pipe, task })
    }
}

async fn serve(
    mut helper: NamedPipeServer,
    job: &WorkerJob,
    questions: &mpsc::Sender<Question>,
) -> io::Result<()> {
    let mut process = 0;
    // SAFETY: the handle is a connected pipe that lives across the call.
    if unsafe { GetNamedPipeClientProcessId(helper.as_raw_handle(), &mut process) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if !job.contains(process) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let length = timeout(SOON, helper.read_u32_le()).await?? as usize;
    if length > MAX_QUESTION_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut text = vec![0; length];
    timeout(SOON, helper.read_exact(&mut text)).await??;

    let (answer, answered) = oneshot::channel();
    let question = Question {
        text: String::from_utf8_lossy(&text).into_owned(),
        asked_by: parent_of(process).unwrap_or_default(),
        answer,
    };
    let answered = match questions.send(question).await {
        Ok(()) => answered.await.ok(),
        Err(_) => None,
    };
    let Some(answer) = answered else {
        // Keeps the helper waiting until ssh.exe is ended.
        return pending().await;
    };
    let answer = answer.expose().as_bytes();
    helper.write_u32_le(answer.len() as u32).await?;
    helper.write_all(answer).await?;
    // The helper closes its end once it has read the answer.
    let _ = timeout(SOON, helper.read(&mut [0])).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_program_that_ssh_did_not_start_is_not_heard() {
        let (questions, mut asked) = mpsc::channel(1);
        let job = Arc::new(WorkerJob::new().unwrap());
        let security = Arc::new(OwnerOnly::new().unwrap());
        let asking = Asking::start(job, security, questions).unwrap();
        // This process is not in the job.
        let pipe = asking.pipe.clone();
        let answer = tokio::task::spawn_blocking(move || ask(OsStr::new(&pipe), b"Password: "));
        let answer = timeout(Duration::from_secs(20), answer).await.unwrap();
        assert!(answer.unwrap().is_err());
        assert!(asked.try_recv().is_err());
    }
}
