use crate::domain::{AbsolutePath, Fault, FaultCode};

/// Opens a file with its default verb, running in the file's own folder.
pub(crate) fn open_file(path: &str, owner: Option<isize>) -> Result<(), Fault> {
    let path = AbsolutePath::new(path.to_owned())?;
    #[cfg(windows)]
    {
        let _apartment = StaApartment::initialize()?;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::ERROR_NO_ASSOCIATION;
        let wide =
            |value: &std::ffi::OsStr| -> Vec<u16> { value.encode_wide().chain(Some(0)).collect() };
        let file = wide(path.as_path().as_os_str());
        let directory = working_directory(path.as_path()).map(|parent| wide(parent.as_os_str()));
        match shell_execute(std::ptr::null(), &file, directory.as_deref(), owner) {
            Ok(()) => Ok(()),
            Err(ERROR_NO_ASSOCIATION) => shell_execute(
                windows_sys::w!("openas"),
                &file,
                directory.as_deref(),
                owner,
            )
            .map_err(|_| Fault::new(FaultCode::NoAssociation)),
            Err(error) => Err(Fault::new(launch_fault(error))),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (path, owner);
        Err(Fault::new(FaultCode::InvalidState))
    }
}

#[cfg(windows)]
fn working_directory(path: &std::path::Path) -> Option<&std::path::Path> {
    path.parent()
}

#[cfg(windows)]
fn launch_fault(win32: u32) -> FaultCode {
    match win32 {
        2 | 3 => FaultCode::NotFound,
        5 => FaultCode::AccessDenied,
        1223 => FaultCode::LaunchCancelled,
        1155 => FaultCode::NoAssociation,
        _ => FaultCode::LaunchFailed,
    }
}

/// Runs one `ShellExecuteExW` call; a null verb selects the file's default verb.
#[cfg(windows)]
fn shell_execute(
    verb: *const u16,
    file: &[u16],
    directory: Option<&[u16]>,
    owner: Option<isize>,
) -> Result<(), u32> {
    use windows_sys::Win32::{
        Foundation::GetLastError,
        UI::{
            Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    };
    let info_size = u32::try_from(std::mem::size_of::<SHELLEXECUTEINFOW>()).map_err(|_| 0u32)?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: info_size,
        // No SEE_MASK_FLAG_NO_UI: Windows keeps its own prompts, such as the
        // security warning for downloaded programs.
        fMask: SEE_MASK_NOASYNC,
        hwnd: owner.map_or(std::ptr::null_mut(), |handle| handle as _),
        lpVerb: verb,
        lpFile: file.as_ptr(),
        lpDirectory: directory.map_or(std::ptr::null(), <[u16]>::as_ptr),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: `info` is sized and initialized for this call; the verb is null or
    // a static NUL-terminated literal, and the file and directory buffers are
    // NUL-terminated and outlive the call. The owner handle is only passed through.
    if unsafe { ShellExecuteExW(&mut info) } != 0 {
        return Ok(());
    }
    // SAFETY: reads this thread's last-error value immediately after the failed call.
    Err(unsafe { GetLastError() })
}

#[cfg(windows)]
struct StaApartment(std::marker::PhantomData<std::rc::Rc<()>>);

#[cfg(windows)]
impl StaApartment {
    fn initialize() -> Result<Self, Fault> {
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
    let result = open_file(script.to_str().unwrap(), None);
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
