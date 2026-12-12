//! The diagnostic log as the window sees it: where it is, opening that folder for a
//! problem report, and the window's own failures. Nothing here leaves the computer.

use super::runtime::DesktopState;
use projectpane_core::{
    domain::{Fault, FaultCode},
    persistence::{EventKind, LogEvent, redact_detail},
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;
use tauri::WebviewWindow;

/// How many events the window may add in one run, so a failure in a loop cannot
/// push the useful lines out of the bounded log.
const CLIENT_EVENT_BUDGET: u32 = 200;

fn main_window(window: &WebviewWindow) -> Result<(), Fault> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err(Fault::new(FaultCode::InvalidRequest))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogLocation {
    /// The folder with `current.jsonl`, `1.jsonl` and `2.jsonl`; `None` when the log could not start.
    directory: Option<String>,
}

#[tauri::command]
pub fn log_location(
    window: WebviewWindow,
    desktop: tauri::State<'_, DesktopState>,
) -> Result<LogLocation, Fault> {
    main_window(&window)?;
    Ok(LogLocation {
        directory: desktop
            .logger
            .as_ref()
            .and_then(|logger| logger.directory())
            .map(|path| path.display().to_string()),
    })
}

/// Opens the log folder in File Explorer.
#[tauri::command]
pub fn open_log_folder(
    window: WebviewWindow,
    desktop: tauri::State<'_, DesktopState>,
) -> Result<(), Fault> {
    main_window(&window)?;
    let directory = desktop
        .logger
        .as_ref()
        .and_then(|logger| logger.directory())
        .ok_or_else(|| Fault::new(FaultCode::InvalidState))?;
    open_folder(directory)
}

#[cfg(windows)]
fn open_folder(directory: &std::path::Path) -> Result<(), Fault> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let path: Vec<u16> = directory.as_os_str().encode_wide().chain(Some(0)).collect();
    let verb: Vec<u16> = "explore".encode_utf16().chain(Some(0)).collect();
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        return Err(Fault::new(FaultCode::IoError));
    }
    Ok(())
}
#[cfg(not(windows))]
fn open_folder(_: &std::path::Path) -> Result<(), Fault> {
    Err(Fault::new(FaultCode::InvalidState))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientEventKind {
    CommandFailed,
    ClientError,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientEvent {
    kind: ClientEventKind,
    command: Option<String>,
    /// A fault code, or another short reason a command gave (such as `open_failed`).
    code: Option<String>,
    detail: Option<String>,
}

fn command_name(name: &str) -> Option<String> {
    (!name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'_'))
    .then(|| name.to_owned())
}

/// Adds the window's own failure to the log. A command name must look like one,
/// and the detail is redacted again here, whatever the window sent.
#[tauri::command]
pub fn record_client_event(
    window: WebviewWindow,
    desktop: tauri::State<'_, DesktopState>,
    event: ClientEvent,
) -> Result<(), Fault> {
    main_window(&window)?;
    let Some(logger) = &desktop.logger else {
        return Ok(());
    };
    if desktop
        .client_events
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
            (count < CLIENT_EVENT_BUDGET).then_some(count + 1)
        })
        .is_err()
    {
        return Ok(());
    }
    let mut line = match event.kind {
        ClientEventKind::CommandFailed => {
            let command = event
                .command
                .as_deref()
                .and_then(command_name)
                .ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
            let reason = event.code.as_deref().and_then(command_name);
            let code = reason.as_deref().and_then(|reason| {
                serde_json::from_value::<FaultCode>(serde_json::Value::from(reason)).ok()
            });
            let mut line = LogEvent::new(EventKind::CommandFailed, None, code);
            line.command = Some(command);
            if code.is_none() {
                line.detail = reason;
            }
            line
        }
        ClientEventKind::ClientError => LogEvent::new(EventKind::ClientError, None, None),
    };
    if let Some(detail) = event
        .detail
        .as_deref()
        .map(redact_detail)
        .filter(|detail| !detail.is_empty())
    {
        line.detail = Some(detail);
    }
    logger.record(line);
    Ok(())
}

/// The Windows release and build, such as `Windows 10 22H2 (19045.6456)`, or `None`.
#[cfg(windows)]
pub fn windows_build() -> Option<String> {
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let key = wide("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let text = |name: &str| {
        let name = wide(name);
        let mut value = [0u16; 128];
        let mut length = std::mem::size_of_val(&value) as u32;
        let result = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                value.as_mut_ptr().cast(),
                &mut length,
            )
        };
        (result == 0 && length >= 2)
            .then(|| String::from_utf16(&value[..length as usize / 2 - 1]).ok())
            .flatten()
    };
    let name = wide("UBR");
    let mut revision = 0u32;
    let mut size = 4u32;
    let revision = (unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut revision as *mut u32).cast(),
            &mut size,
        )
    } == 0)
        .then_some(revision);
    let build = text("CurrentBuildNumber")?;
    // Windows 11 still reports "Windows 10" as its product name; the build tells them apart.
    let family = if build.parse::<u32>().is_ok_and(|number| number >= 22000) {
        "Windows 11"
    } else {
        "Windows 10"
    };
    let release = text("DisplayVersion")
        .map(|value| format!(" {value}"))
        .unwrap_or_default();
    Some(match revision {
        Some(revision) => format!("{family}{release} ({build}.{revision})"),
        None => format!("{family}{release} ({build})"),
    })
}
#[cfg(not(windows))]
pub fn windows_build() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::command_name;

    #[test]
    fn only_command_shaped_names_are_logged() {
        assert_eq!(
            command_name("start_listing").as_deref(),
            Some("start_listing")
        );
        assert_eq!(command_name(""), None);
        assert_eq!(command_name("C:\\x"), None);
        assert_eq!(command_name("Start"), None);
        assert_eq!(command_name(&"a".repeat(65)), None);
    }
}
