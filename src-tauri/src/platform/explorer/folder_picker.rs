//! The Windows dialog to select a folder or a file, shown by a short-lived
//! helper process (`projectpane-read-worker --pick-folder`) so a Shell extension
//! the dialog loads cannot take the app down. The app writes one `PickRequest`
//! line to the helper's stdin and reads one `PickReply` line from its stdout.
//! Nothing else is written to stdout, and no path goes to stderr.
use crate::domain::{Fault, FaultCode, MAX_FRAME};
use crate::platform::worker_job::WorkerJob;
use serde::{Deserialize, Serialize};
use std::{
    io::{self, BufRead, Read, Write},
    path::Path,
    process::Stdio,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
        },
        UI::Shell::{
            FOS_DONTADDTORECENT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
            FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem,
            SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
        },
    },
    core::HSTRING,
};

/// DETACHED_PROCESS, as for the other helpers: no console, pipes stay usable.
const DETACHED_PROCESS: u32 = 0x0000_0008;
/// The longest title the dialog is given.
const MAX_TITLE: usize = 256;

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub enum Wanted {
    Folder,
    File,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct PickRequest {
    /// The window the dialog belongs to; it cannot be used while the dialog is open.
    pub owner: u64,
    pub wanted: Wanted,
    /// The folder the dialog opens in. A folder that cannot be opened is ignored.
    pub start: Option<String>,
    pub title: String,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct PickReply {
    /// The chosen folder or file, or `None` when the dialog was cancelled.
    pub path: Option<String>,
}

pub fn validate(request: &PickRequest) -> Result<(), Fault> {
    let start_ok = request
        .start
        .as_ref()
        .is_none_or(|start| !start.is_empty() && start.len() <= 32_768 && !start.contains('\0'));
    if !start_ok || request.title.len() > MAX_TITLE || request.title.contains('\0') {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    Ok(())
}

/// Where the dialog for a key file opens: beside the file that is named `now`
/// or, without one, in the folder where ssh.exe has its keys.
pub fn key_folder(now: &str, home: Option<&Path>) -> Option<String> {
    let now = Path::new(now);
    let folder = match now.parent().filter(|_| now.is_absolute()) {
        Some(beside) => beside.to_owned(),
        None => home?.join(".ssh"),
    };
    Some(folder.to_string_lossy().into_owned())
}

/// Asks the helper at `executable` to show the dialog and waits for the
/// choice. `Ok(None)` means the dialog was cancelled.
pub async fn pick(executable: &Path, request: PickRequest) -> Result<Option<String>, Fault> {
    validate(&request)?;
    let unavailable = |_| Fault::new(FaultCode::WorkerUnavailable);
    let mut line =
        serde_json::to_vec(&request).map_err(|_| Fault::new(FaultCode::InvalidRequest))?;
    line.push(b'\n');
    let mut command = Command::new(executable);
    command
        .arg("--pick-folder")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .creation_flags(DETACHED_PROCESS);
    // The dialog closes with the app.
    let job = WorkerJob::new().map_err(unavailable)?;
    let mut child = command.spawn().map_err(unavailable)?;
    job.assign(&mut child).await.map_err(unavailable)?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| Fault::new(FaultCode::WorkerUnavailable))?;
    let output = child
        .stdout
        .take()
        .ok_or_else(|| Fault::new(FaultCode::WorkerUnavailable))?;
    input.write_all(&line).await.map_err(unavailable)?;
    drop(input);
    let mut reply = Vec::new();
    output
        .take(MAX_FRAME as u64 + 1)
        .read_to_end(&mut reply)
        .await
        .map_err(unavailable)?;
    let status = child.wait().await.map_err(unavailable)?;
    if !status.success() || reply.len() > MAX_FRAME {
        return Err(Fault::new(FaultCode::IoError));
    }
    serde_json::from_slice::<PickReply>(&reply)
        .map(|reply| reply.path)
        .map_err(|_| Fault::new(FaultCode::IoError))
}

/// The helper side: reads the request from stdin, shows the dialog and
/// writes the reply to stdout.
pub fn run() -> io::Result<()> {
    let mut line = String::new();
    io::stdin()
        .lock()
        .take(MAX_FRAME as u64)
        .read_line(&mut line)?;
    let request: PickRequest =
        serde_json::from_str(&line).map_err(|_| io::Error::other("invalid_request"))?;
    validate(&request).map_err(|_| io::Error::other("invalid_request"))?;
    let path = show(&request).map_err(|_| io::Error::other("dialog_failed"))?;
    let mut reply = serde_json::to_vec(&PickReply { path }).map_err(io::Error::other)?;
    reply.push(b'\n');
    let mut stdout = io::stdout().lock();
    stdout.write_all(&reply)?;
    stdout.flush()
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: pairs with the successful CoInitializeEx of this thread.
        unsafe { CoUninitialize() };
    }
}

fn show(request: &PickRequest) -> windows::core::Result<Option<String>> {
    // SAFETY: first COM use of this thread; the guard below uninitializes it
    // after every COM object of this function is released.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.ok()?;
    let _apartment = Apartment;
    // SAFETY: plain COM calls on objects owned by this function. The strings
    // passed live for each call, and the returned display name is freed once.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let wanted = match request.wanted {
            Wanted::Folder => FOS_PICKFOLDERS,
            // The place of a key is not for the list of recent files.
            Wanted::File => FOS_FILEMUSTEXIST | FOS_DONTADDTORECENT,
        };
        let options = dialog.GetOptions()?;
        dialog.SetOptions(options | wanted | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)?;
        if !request.title.is_empty() {
            dialog.SetTitle(&HSTRING::from(request.title.as_str()))?;
        }
        // A network path is not looked up before the dialog shows: a server that
        // does not answer would hold the dialog back.
        if let Some(start) = request
            .start
            .as_ref()
            .filter(|start| !start.starts_with("\\\\"))
        {
            // A start folder that is gone leaves the dialog's own default.
            let item: windows::core::Result<IShellItem> =
                SHCreateItemFromParsingName(&HSTRING::from(start.as_str()), None);
            if let Ok(item) = item {
                let _ = dialog.SetFolder(&item);
            }
        }
        let owner = usize::try_from(request.owner)
            .ok()
            .filter(|owner| *owner != 0);
        let shown = dialog.Show(owner.map(|owner| HWND(owner as *mut core::ffi::c_void)));
        if let Err(error) = shown {
            return if error.code() == ERROR_CANCELLED.to_hresult() {
                Ok(None)
            } else {
                Err(error)
            };
        }
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = name.to_string();
        CoTaskMemFree(Some(name.0.cast()));
        Ok(Some(path?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_and_reply_are_one_json_line_each() {
        let request = PickRequest {
            owner: 0x1234,
            wanted: Wanted::Folder,
            start: Some("C:\\work".into()),
            title: "폴더 선택".into(),
        };
        let line = serde_json::to_string(&request).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(serde_json::from_str::<PickRequest>(&line).unwrap(), request);
        let reply = PickReply { path: None };
        assert_eq!(serde_json::to_string(&reply).unwrap(), r#"{"path":null}"#);
    }

    #[test]
    fn validate_refuses_empty_start_long_title_and_nul() {
        let request = |start: Option<&str>, title: &str| PickRequest {
            owner: 0,
            wanted: Wanted::File,
            start: start.map(str::to_owned),
            title: title.to_owned(),
        };
        assert_eq!(validate(&request(None, "")), Ok(()));
        assert_eq!(validate(&request(Some("C:\\"), "t")), Ok(()));
        let invalid = Err(Fault::new(FaultCode::InvalidRequest));
        assert_eq!(validate(&request(Some(""), "t")), invalid);
        assert_eq!(validate(&request(Some("C:\\a\0"), "t")), invalid);
        assert_eq!(
            validate(&request(None, &"t".repeat(MAX_TITLE + 1))),
            invalid
        );
    }

    #[test]
    fn a_key_file_is_looked_for_beside_the_last_one_or_in_the_folder_of_ssh() {
        let home = Path::new(r"C:\Users\tester");
        let start = |now: &str, home| key_folder(now, home);
        assert_eq!(
            start(r"D:\keys\id_ed25519", Some(home)),
            Some(r"D:\keys".into())
        );
        for nothing_useful in ["", "id_ed25519", r"D:\", r"keys\id"] {
            assert_eq!(
                start(nothing_useful, Some(home)),
                Some(r"C:\Users\tester\.ssh".into()),
                "{nothing_useful}"
            );
        }
        assert_eq!(start("", None), None);
    }

    #[tokio::test]
    async fn a_missing_helper_is_reported_as_unavailable() {
        let missing = std::env::temp_dir().join("projectpane-no-such-helper.exe");
        let request = PickRequest {
            owner: 0,
            wanted: Wanted::Folder,
            start: None,
            title: String::new(),
        };
        assert_eq!(
            pick(&missing, request).await,
            Err(Fault::new(FaultCode::WorkerUnavailable))
        );
    }
}
