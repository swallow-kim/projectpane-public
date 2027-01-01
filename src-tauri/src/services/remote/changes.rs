//! The requests by which something on a server changes for good. All of them are
//! made here, so that the same holds for each: it is only sent while somebody
//! still wants it, and what comes back means one of three things. The server has
//! refused it, it is done, or nobody knows.
use super::{
    logins::Session,
    names::Unheard,
    paths::ServerPath,
    sftp::{COPY_DATA, Opened, about_name, fault, is_refusal},
    turns::Stop,
};
use crate::domain::{Fault, FaultCode};
use russh_sftp::{
    client::error::Error,
    protocol::{FileAttributes, OpenFlags, Packet, SftpString, StatusCode},
};
use std::sync::Arc;

/// The usual request is about what a link leads to, and this one never is.
pub(super) const LSETSTAT: &str = "lsetstat@openssh.com";

/// Why something is not on a server as it should be.
pub(super) struct WriteError {
    pub(super) fault: Fault,
    pub(super) left: Left,
}

/// What has become of the server when something has not worked.
pub(super) enum Left {
    /// All is as it was.
    Same,
    /// The file that was there is not whole any more.
    Partly,
    /// Nobody knows whether it was done. It can be found out for some files.
    Unclear(Option<Box<Unheard>>),
}

impl From<Fault> for WriteError {
    fn from(fault: Fault) -> Self {
        let left = Left::Same;
        Self { fault, left }
    }
}

impl WriteError {
    pub(super) fn unclear(fault: Fault) -> Self {
        let left = Left::Unclear(None);
        Self { fault, left }
    }

    /// It was about a file that should have got its name.
    pub(super) fn about(self, unheard: impl FnOnce() -> Unheard) -> Self {
        let left = match self.left {
            Left::Unclear(None) => Left::Unclear(Some(Box::new(unheard()))),
            left => left,
        };
        Self { left, ..self }
    }

    pub(super) fn is_unclear(&self) -> bool {
        matches!(self.left, Left::Unclear(_))
    }

    /// For somebody who only waits for this.
    pub(super) fn into_fault(self) -> Fault {
        match self.is_unclear() {
            true => Fault::new(FaultCode::OutcomeUnknown),
            false => self.fault,
        }
    }
}

/// Sends a request, unless nobody wants it any more. Nothing comes between
/// that question and the request.
async fn ask<T>(
    stop: &Stop,
    request: impl Future<Output = Result<T, Error>>,
    say: fn(Error) -> Fault,
) -> Result<T, WriteError> {
    stop.check()?;
    request.await.map_err(|error| {
        let is_refused = is_refusal(&error);
        let fault = say(error);
        match is_refused {
            true => fault.into(),
            false => WriteError::unclear(fault),
        }
    })
}

pub(super) fn permissions(mode: Option<u32>) -> FileAttributes {
    FileAttributes {
        permissions: mode,
        ..FileAttributes::empty()
    }
}

pub(super) async fn make_folder(
    server: &Session,
    path: &ServerPath,
    mode: Option<u32>,
    stop: &Stop,
) -> Result<(), WriteError> {
    let made = server.sftp.mkdir(path, permissions(mode));
    ask(stop, made, about_name).await.map(drop)
}

/// Makes a file and opens it to be written, unless something has the name.
pub(super) async fn make_file(
    server: &Arc<Session>,
    path: &ServerPath,
    mode: Option<u32>,
    stop: &Stop,
) -> Result<Opened, WriteError> {
    let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE;
    open(server, path, flags, mode, stop, about_name).await
}

/// Opens a file to write into what it has. That changes nothing yet.
pub(super) async fn write_into(
    server: &Arc<Session>,
    path: &ServerPath,
    stop: &Stop,
) -> Result<Opened, Fault> {
    let opened = open(server, path, OpenFlags::empty(), None, stop, fault).await;
    opened.map_err(|error| error.fault)
}

/// Empties a file to write it anew.
pub(super) async fn write_anew(
    server: &Arc<Session>,
    path: &ServerPath,
    stop: &Stop,
) -> Result<Opened, WriteError> {
    let opened = open(server, path, OpenFlags::TRUNCATE, None, stop, fault).await;
    opened.map_err(|error| WriteError {
        // It can be empty by now when nobody knows.
        left: match error.is_unclear() {
            true => Left::Partly,
            false => Left::Same,
        },
        fault: error.fault,
    })
}

/// It is not enough to ask `stop` before this, as the request is sent by a task
/// that may have to wait until it has its turn.
async fn open(
    server: &Arc<Session>,
    path: &ServerPath,
    flags: OpenFlags,
    mode: Option<u32>,
    stop: &Stop,
    say: fn(Error) -> Fault,
) -> Result<Opened, WriteError> {
    let (asked, file, stop) = (server.clone(), SftpString::from(path), stop.clone());
    let open = async move {
        let flags = OpenFlags::WRITE | flags;
        ask(&stop, asked.sftp.open(file, flags, permissions(mode)), say).await
    };
    Opened::when(server.clone(), path.into(), open).await
}

/// Writes into a file. Something of it can be there also when this fails, see
/// `Opened::is_changed`.
pub(super) async fn write(file: &Opened, at: u64, data: Vec<u8>, stop: &Stop) -> Result<(), Fault> {
    let write = async {
        if !data.is_empty() {
            file.begins_to_change();
        }
        file.session.sftp.write(file.handle(), at, data).await
    };
    let written = ask(stop, write, fault).await;
    written.map(drop).map_err(|error| error.fault)
}

/// The server itself writes `length` bytes of `from`, from `at` on, to the same
/// place in `to`. That it has worked does not say that all of them are there.
pub(super) async fn copy(
    from: &Opened,
    to: &Opened,
    at: u64,
    length: u64,
    stop: &Stop,
) -> Result<(), Fault> {
    let mut request = Vec::new();
    for (file, numbers) in [(from, &[at, length][..]), (to, &[at])] {
        let handle = file.handle();
        request.extend((handle.as_ref().len() as u32).to_be_bytes());
        request.extend(handle.as_ref());
        request.extend(numbers.iter().flat_map(|number| number.to_be_bytes()));
    }
    let copy = async {
        to.begins_to_change();
        done(from.session.sftp.extended(COPY_DATA, request).await?)
    };
    let say = |error| match &error {
        // It has become shorter.
        Error::Status(status) if status.status_code == StatusCode::Eof => {
            Fault::new(FaultCode::RemoteChanged)
        }
        _ => fault(error),
    };
    ask(stop, copy, say).await.map_err(|error| error.fault)
}

/// Gives a file another owner, other permissions or another time. Nothing is
/// asked when there is nothing in `attributes`.
pub(super) async fn set(
    file: &Opened,
    attributes: FileAttributes,
    stop: &Stop,
) -> Result<(), Fault> {
    let FileAttributes {
        uid,
        permissions,
        mtime,
        ..
    } = attributes;
    if uid.or(permissions).or(mtime).is_none() {
        return Ok(());
    }
    let set = async {
        if uid.is_some() {
            file.forget_owner();
        }
        file.session.sftp.fsetstat(file.handle(), attributes).await
    };
    let set = ask(stop, set, fault).await;
    set.map(drop).map_err(|error| error.fault)
}

/// Gives a file a second name, which must be free.
pub(super) async fn add_name(
    server: &Session,
    file: &ServerPath,
    name: &ServerPath,
    stop: &Stop,
) -> Result<(), WriteError> {
    let added = server.sftp.hardlink(file, name);
    ask(stop, added, about_name).await.map(drop)
}

/// Not every server refuses this when the new name is taken.
pub(super) async fn rename(
    server: &Session,
    from: &ServerPath,
    to: &ServerPath,
    stop: &Stop,
) -> Result<(), WriteError> {
    let renamed = server.sftp.rename(from, to);
    ask(stop, renamed, about_name).await.map(drop)
}

/// Puts a file or a link in the place of the one at `to`, in one go.
pub(super) async fn swap(
    server: &Session,
    from: &ServerPath,
    to: &ServerPath,
    stop: &Stop,
) -> Result<(), WriteError> {
    let swapped = server.sftp.posix_rename(from, to);
    ask(stop, swapped, fault).await.map(drop)
}

/// Makes a link that says `says`. Some servers take the two for each other.
pub(super) async fn make_link(
    server: &Session,
    says: &SftpString,
    at: &ServerPath,
    stop: &Stop,
) -> Result<(), WriteError> {
    let made = server.sftp.symlink(says, at);
    ask(stop, made, about_name).await.map(drop)
}

/// Removes a file or a link.
pub(super) async fn remove(
    server: &Session,
    path: &ServerPath,
    stop: &Stop,
) -> Result<(), WriteError> {
    let removed = server.sftp.remove(path);
    ask(stop, removed, fault).await.map(drop)
}

/// It must be empty.
pub(super) async fn remove_folder(
    server: &Session,
    path: &ServerPath,
    stop: &Stop,
) -> Result<(), WriteError> {
    let removed = server.sftp.rmdir(path);
    ask(stop, removed, fault).await.map(drop)
}

/// Of a link it is what that leads to.
pub(super) async fn set_mode(
    server: &Session,
    path: &ServerPath,
    mode: u32,
    stop: &Stop,
) -> Result<(), WriteError> {
    let set = server.sftp.setstat(path, permissions(Some(mode)));
    ask(stop, set, fault).await.map(drop)
}

/// It is refused for a link. Only for servers with `LSETSTAT`.
pub(super) async fn set_own_mode(
    server: &Session,
    path: &ServerPath,
    mode: u32,
    stop: &Stop,
) -> Result<(), WriteError> {
    let attributes = russh_sftp::ser::to_bytes(&permissions(Some(mode)));
    let attributes = attributes.map_err(|_| Fault::new(FaultCode::ProtocolError))?;
    let mut request = (path.len() as u32).to_be_bytes().to_vec();
    request.extend_from_slice(path);
    request.extend_from_slice(&attributes);
    let set = async { done(server.sftp.extended(LSETSTAT, request).await?) };
    ask(stop, set, fault).await
}

/// What the answer to one of the extensions here means.
fn done(answer: Packet) -> Result<(), Error> {
    match answer {
        Packet::Status(status) if status.status_code == StatusCode::Ok => Ok(()),
        Packet::Status(status) => Err(status.into()),
        _ => Err(Error::UnexpectedPacket),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    /// Whoever sends one of these from somewhere else could forget to ask whether
    /// it is still wanted, or take a strange answer for a refusal.
    #[test]
    fn nothing_changes_on_a_server_by_a_request_from_somewhere_else() {
        let requests = [
            ".mkdir(",
            ".rmdir(",
            ".symlink(",
            ".hardlink(",
            ".posix_rename(",
            ".setstat(",
            ".fsetstat(",
            ".extended(LSETSTAT",
            ".extended(COPY_DATA",
            "sftp.write(",
            "sftp.open(",
            "sftp.remove(",
            "sftp.rename(",
            "OpenFlags::WRITE",
        ];
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/src/services/remote");
        let mut here = 0;
        for file in fs::read_dir(folder).unwrap() {
            let path = file.unwrap().path();
            let source = fs::read_to_string(&path).unwrap();
            let source: String = source.split_whitespace().collect();
            // The tests can have a server of their own.
            let source = source.split("#[cfg(test)]modtests{").next().unwrap();
            let name = path.file_name().unwrap().to_string_lossy();
            let is_here = |request: &&&str| source.contains(**request);
            let found: Vec<_> = requests.iter().filter(is_here).collect();
            match &*name {
                "changes.rs" => here = found.len(),
                // Only to read them.
                "sftp.rs" => assert_eq!(found, [&"sftp.open("]),
                // It is a server.
                "in_memory.rs" => {}
                _ => assert_eq!(found, [&""; 0], "{name}"),
            }
        }
        // Otherwise this looks for something that is not called so any more.
        assert_eq!(here, requests.len());
    }
}
