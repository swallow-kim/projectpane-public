use crate::domain::{AbsolutePath, Fault, FaultCode, LaunchVerb};

/// Opens a file with its default program, the "Open with" dialog or its
/// default program elevated, running in the file's own folder.
pub(crate) fn open_file(path: &str, verb: LaunchVerb, owner: Option<isize>) -> Result<(), Fault> {
    let path = AbsolutePath::new(path.to_owned())?;
    #[cfg(windows)]
    {
        let _apartment = StaApartment::initialize()?;
        use windows_sys::Win32::Foundation::ERROR_NO_ASSOCIATION;
        let file = wide(path.as_path().as_os_str());
        let directory = working_directory(path.as_path()).map(|parent| wide(parent.as_os_str()));
        let shell_verb = verb
            .shell_verb()
            .map(|name| wide(std::ffi::OsStr::new(name)));
        match shell_execute(
            shell_verb.as_deref(),
            &file,
            directory.as_deref(),
            None,
            owner,
        ) {
            Ok(()) => Ok(()),
            // A file with no program offers the "Open with" dialog instead.
            Err(ERROR_NO_ASSOCIATION) if verb == LaunchVerb::Default => {
                let open_with = wide(std::ffi::OsStr::new("openas"));
                shell_execute(Some(&open_with), &file, directory.as_deref(), None, owner)
                    .map_err(|error| Fault::new(open_with_fault(error)))
            }
            Err(error) => Err(Fault::new(launch_fault(error))),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (path, verb, owner);
        Err(Fault::new(FaultCode::InvalidState))
    }
}

/// A Windows program the pane menu opens the current folder in.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderProgram {
    Explorer,
    /// Windows PowerShell 5.1, a part of Windows.
    Powershell,
    /// PowerShell 7 or later, where it is installed.
    Powershell7,
}

/// Opens the folder at `path` in `program`.
#[cfg(windows)]
pub fn open_folder_in(
    path: &str,
    program: FolderProgram,
    owner: Option<isize>,
) -> Result<(), Fault> {
    use std::ffi::OsStr;
    let path = AbsolutePath::new(path.to_owned())?;
    let folder = path.as_path().as_os_str();
    let _apartment = StaApartment::initialize()?;
    match program {
        FolderProgram::Explorer => {
            // The trailing separator keeps a program of the same name next to
            // the folder, such as `tool.exe` for `tool`, from being run.
            let mut target = folder.to_owned();
            if !target.to_string_lossy().ends_with(['\\', '/']) {
                target.push("\\");
            }
            let verb = wide(OsStr::new("explore"));
            shell_execute(Some(&verb), &wide(&target), None, None, owner)
        }
        // The folder is only the working directory, never part of a command line.
        FolderProgram::Powershell => shell_execute(
            None,
            &wide(powershell()?.as_os_str()),
            Some(&wide(folder)),
            None,
            owner,
        ),
        FolderProgram::Powershell7 => shell_execute(
            None,
            &wide(
                powershell7()
                    .ok_or_else(|| Fault::new(FaultCode::NotFound))?
                    .as_os_str(),
            ),
            Some(&wide(folder)),
            None,
            owner,
        ),
    }
    .map_err(|error| Fault::new(launch_fault(error)))
}

/// Windows PowerShell under the system folder, never looked up through PATH.
#[cfg(windows)]
fn powershell() -> Result<std::path::PathBuf, Fault> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0u16; 260];
    // SAFETY: the buffer holds the 260 UTF-16 units passed as its size.
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(Fault::new(FaultCode::NotFound));
    }
    Ok(
        std::path::PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length]))
            .join(r"WindowsPowerShell\v1.0\powershell.exe"),
    )
}

/// Whether the pane menu can open a folder in PowerShell 7.
#[cfg(windows)]
pub fn powershell7_installed() -> bool {
    powershell7().is_some()
}

/// PowerShell 7 where its installer or the Microsoft Store registered it, then
/// in its default folder. Never looked up through PATH.
#[cfg(windows)]
fn powershell7() -> Option<std::path::PathBuf> {
    use super::explorer::static_verbs::Key;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    const APP_PATH: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\pwsh.exe";
    let registered = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(|root| Key::open(root, APP_PATH)?.string(None));
    let default = std::env::var("ProgramFiles")
        .ok()
        .map(|folder| format!(r"{folder}\PowerShell\7\pwsh.exe"));
    registered
        .chain(default)
        .find_map(|path| installed_pwsh(&path))
}

/// `path` as a program to run: an existing `pwsh.exe` with a full path.
#[cfg(windows)]
fn installed_pwsh(path: &str) -> Option<std::path::PathBuf> {
    let path = std::path::PathBuf::from(path.trim().trim_matches('"'));
    let named = path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("pwsh.exe"));
    (named && path.is_absolute() && path.is_file()).then_some(path)
}

/// A NUL-terminated UTF-16 copy of `value`.
#[cfg(windows)]
pub(crate) fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    value.encode_wide().chain(Some(0)).collect()
}

#[cfg(windows)]
fn working_directory(path: &std::path::Path) -> Option<&std::path::Path> {
    path.parent()
}

#[cfg(windows)]
pub(crate) fn launch_fault(win32: u32) -> FaultCode {
    match win32 {
        2 | 3 => FaultCode::NotFound,
        5 => FaultCode::AccessDenied,
        1223 => FaultCode::LaunchCancelled,
        1155 => FaultCode::NoAssociation,
        _ => FaultCode::LaunchFailed,
    }
}

/// The fault of the "Open with" retry for a file with no program: closing the
/// dialog is a cancellation, anything else leaves the file without a program.
#[cfg(windows)]
fn open_with_fault(win32: u32) -> FaultCode {
    match win32 {
        1223 => FaultCode::LaunchCancelled,
        _ => FaultCode::NoAssociation,
    }
}

/// Runs one `ShellExecuteExW` call. No verb selects the file's default verb;
/// a class key makes Windows look the verb up under that open registry key.
#[cfg(windows)]
pub(crate) fn shell_execute(
    verb: Option<&[u16]>,
    file: &[u16],
    directory: Option<&[u16]>,
    class_key: Option<windows_sys::Win32::System::Registry::HKEY>,
    owner: Option<isize>,
) -> Result<(), u32> {
    use windows_sys::Win32::{
        Foundation::GetLastError,
        UI::{
            Shell::{SEE_MASK_CLASSKEY, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    };
    let info_size = u32::try_from(std::mem::size_of::<SHELLEXECUTEINFOW>()).map_err(|_| 0u32)?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: info_size,
        // No SEE_MASK_FLAG_NO_UI: Windows keeps its own prompts, such as the
        // security warning for downloaded programs.
        fMask: SEE_MASK_NOASYNC | class_key.map_or(0, |_| SEE_MASK_CLASSKEY),
        hwnd: owner.map_or(std::ptr::null_mut(), |handle| handle as _),
        lpVerb: verb.map_or(std::ptr::null(), <[u16]>::as_ptr),
        lpFile: file.as_ptr(),
        lpDirectory: directory.map_or(std::ptr::null(), <[u16]>::as_ptr),
        nShow: SW_SHOWNORMAL,
        hkeyClass: class_key.unwrap_or(std::ptr::null_mut()),
        ..Default::default()
    };
    // SAFETY: `info` is sized and initialized for this call; the verb, file and
    // directory buffers are null or NUL-terminated and outlive the call, and
    // SEE_MASK_CLASSKEY is set only with a class key the caller keeps open for
    // the call. The owner handle is only passed through.
    if unsafe { ShellExecuteExW(&mut info) } != 0 {
        return Ok(());
    }
    // SAFETY: reads this thread's last-error value immediately after the failed call.
    Err(unsafe { GetLastError() })
}

#[cfg(windows)]
pub(crate) struct StaApartment(std::marker::PhantomData<std::rc::Rc<()>>);

#[cfg(windows)]
impl StaApartment {
    pub(crate) fn initialize() -> Result<Self, Fault> {
        use windows_sys::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
        };
        let flags = u32::try_from(COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
            .map_err(|_| Fault::new(FaultCode::InvalidState))?;
        // SAFETY: COM receives the required null reserved argument on this
        // dedicated thread; successful initialization is balanced on the same thread.
        let result = unsafe { CoInitializeEx(std::ptr::null(), flags) };
        if result < 0 {
            return Err(Fault::new(FaultCode::IoError));
        }
        Ok(Self(std::marker::PhantomData))
    }
}

#[cfg(windows)]
impl Drop for StaApartment {
    fn drop(&mut self) {
        // SAFETY: this non-Send guard exists only after successful initialization
        // and balances exactly one COM initialization on its originating thread.
        unsafe { windows_sys::Win32::System::Com::CoUninitialize() };
    }
}

#[cfg(all(test, windows))]
#[test]
fn sta_initialization_balances_nested_guards_on_a_dedicated_thread() {
    std::thread::spawn(|| {
        let first = StaApartment::initialize().unwrap();
        let nested = StaApartment::initialize().unwrap();
        drop(nested);
        drop(first);
        let _fresh = StaApartment::initialize().unwrap();
    })
    .join()
    .unwrap();
}

#[cfg(all(test, windows))]
#[test]
fn launch_fault_maps_win32_codes() {
    assert_eq!(launch_fault(2), FaultCode::NotFound);
    assert_eq!(launch_fault(3), FaultCode::NotFound);
    assert_eq!(launch_fault(5), FaultCode::AccessDenied);
    assert_eq!(launch_fault(1223), FaultCode::LaunchCancelled);
    assert_eq!(launch_fault(1155), FaultCode::NoAssociation);
    assert_eq!(launch_fault(1260), FaultCode::LaunchFailed);
}

#[cfg(all(test, windows))]
#[test]
fn powershell_is_the_one_in_the_system_folder() {
    let path = powershell().unwrap();
    assert!(path.is_absolute());
    assert!(path.is_file(), "{path:?}");
}

#[cfg(all(test, windows))]
#[test]
fn powershell_7_is_only_an_existing_pwsh_with_a_full_path() {
    let root = tempfile::tempdir().unwrap();
    let pwsh = root.path().join("pwsh.exe");
    let other = root.path().join("other.exe");
    assert_eq!(installed_pwsh(pwsh.to_str().unwrap()), None);
    std::fs::write(&pwsh, "").unwrap();
    std::fs::write(&other, "").unwrap();
    assert_eq!(installed_pwsh(pwsh.to_str().unwrap()), Some(pwsh.clone()));
    let quoted = format!("\"{}\"", pwsh.display());
    assert_eq!(installed_pwsh(&quoted), Some(pwsh));
    for refused in [
        other.to_str().unwrap(),
        "pwsh.exe",
        "",
        r"%ProgramFiles%\pwsh.exe",
    ] {
        assert_eq!(installed_pwsh(refused), None, "{refused}");
    }
}

#[cfg(all(test, windows))]
#[test]
fn open_folder_in_refuses_a_relative_path() {
    for program in [
        FolderProgram::Explorer,
        FolderProgram::Powershell,
        FolderProgram::Powershell7,
    ] {
        let refused = open_folder_in("relative", program, None);
        assert_eq!(refused.unwrap_err().code, FaultCode::InvalidPath);
    }
}

#[cfg(all(test, windows))]
#[test]
fn working_directory_is_the_parent_folder() {
    assert_eq!(
        working_directory(std::path::Path::new(r"C:\a b\런.cmd")),
        Some(std::path::Path::new(r"C:\a b"))
    );
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "launches a .cmd fixture through the Windows shell"]
fn default_verb_runs_a_cmd_fixture_in_its_own_folder() {
    let root = tempfile::Builder::new()
        .prefix("pp-open-")
        .tempdir_in(std::env::temp_dir())
        .unwrap();
    let folder = root.path().join("열기 시험 dir");
    std::fs::create_dir(&folder).unwrap();
    let script = folder.join("where am i.cmd");
    std::fs::write(
        &script,
        "@if /i \"%CD%\\\"==\"%~dp0\" (echo ok> \"%~dp0cwd.txt\") else (echo no> \"%~dp0cwd.txt\")\r\n",
    )
    .unwrap();
    let marker = folder.join("cwd.txt");
    let result = open_file(script.to_str().unwrap(), LaunchVerb::Default, None);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut written = None;
    while written.is_none() && std::time::Instant::now() < deadline {
        written = std::fs::read_to_string(&marker)
            .ok()
            .filter(|text| text.ends_with('\n'));
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // The console may still hold the folder as its working directory for a moment.
    let cleanup = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::fs::remove_dir_all(root.path()).is_err() && std::time::Instant::now() < cleanup {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let removed = !root.path().exists();
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(written.as_deref().map(str::trim), Some("ok"));
    assert!(removed);
}

#[cfg(all(test, windows))]
#[test]
fn cancelling_open_with_is_not_a_missing_association() {
    // The "Open with" retry after the default verb found no program.
    assert_eq!(open_with_fault(1223), FaultCode::LaunchCancelled);
    assert_eq!(open_with_fault(1155), FaultCode::NoAssociation);
    assert_eq!(open_with_fault(1260), FaultCode::NoAssociation);
    // An asked-for "Open with" or "Run as administrator" reports its own failure.
    assert_eq!(launch_fault(1223), FaultCode::LaunchCancelled);
}
