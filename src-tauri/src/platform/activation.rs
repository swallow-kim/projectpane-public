use crate::domain::{AbsolutePath, Fault, FaultCode, LaunchVerb};

/// Opens a file with its default program, the "Open with" dialog or its
/// default program elevated, running in the file's own folder.
pub(crate) fn open_file(path: &str, verb: LaunchVerb, owner: Option<isize>) -> Result<(), Fault> {
    let directory = working_directory(std::path::Path::new(path));
    open_file_from(path, verb, directory, owner)
}

/// The same with a program that runs in the folder `directory`.
pub(crate) fn open_file_from(
    path: &str,
    verb: LaunchVerb,
    directory: Option<&std::path::Path>,
    owner: Option<isize>,
) -> Result<(), Fault> {
    let path = AbsolutePath::new(path.to_owned())?;
    #[cfg(windows)]
    {
        let _apartment = StaApartment::initialize()?;
        use windows_sys::Win32::Foundation::ERROR_NO_ASSOCIATION;
        let file = wide(path.as_path().as_os_str());
        let directory = directory.map(|folder| wide(folder.as_os_str()));
        if verb == LaunchVerb::OpenWith {
            return show_open_with(&file, directory.as_deref(), owner)
                .map_err(|error| Fault::new(launch_fault(error)));
        }
        let shell_verb = verb
            .shell_verb()
            .map(|name| wide(std::ffi::OsStr::new(name)));
        match shell_execute(
            shell_verb.as_deref(),
            &file,
            None,
            directory.as_deref(),
            None,
            owner,
        ) {
            Ok(()) => Ok(()),
            // A file with no program offers the "Open with" dialog instead.
            Err(ERROR_NO_ASSOCIATION) if verb == LaunchVerb::Default => {
                show_open_with(&file, directory.as_deref(), owner)
                    .map_err(|error| Fault::new(open_with_fault(error)))
            }
            Err(error) => Err(Fault::new(launch_fault(error))),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (path, verb, directory, owner);
        Err(Fault::new(FaultCode::InvalidState))
    }
}

/// Shows Windows' "Open with" dialog for `file` and returns without waiting for
/// it to close. Windows registers the dialog's verb only for files no program
/// is registered for (`HKEY_CLASSES_ROOT\Unknown`), so for any other file the
/// verb by itself fails with `ERROR_NO_ASSOCIATION`; that class is named here.
#[cfg(windows)]
fn show_open_with(
    file: &[u16],
    directory: Option<&[u16]>,
    owner: Option<isize>,
) -> Result<(), u32> {
    use windows_sys::Win32::{
        Foundation::ERROR_NO_ASSOCIATION, System::Registry::HKEY_CLASSES_ROOT,
    };
    let unknown = super::explorer::static_verbs::Key::open(HKEY_CLASSES_ROOT, "Unknown")
        .ok_or(ERROR_NO_ASSOCIATION)?;
    let verb = LaunchVerb::OpenWith
        .shell_verb()
        .map(|name| wide(std::ffi::OsStr::new(name)));
    shell_execute(
        verb.as_deref(),
        file,
        None,
        directory,
        Some(unknown.handle()),
        owner,
    )
}

/// A NUL-terminated UTF-16 copy of `value`.
#[cfg(windows)]
pub(crate) fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    value.encode_wide().chain(Some(0)).collect()
}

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
/// `parameters` is a program's command line; a document has none.
#[cfg(windows)]
pub(crate) fn shell_execute(
    verb: Option<&[u16]>,
    file: &[u16],
    parameters: Option<&[u16]>,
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
        lpParameters: parameters.map_or(std::ptr::null(), <[u16]>::as_ptr),
        lpDirectory: directory.map_or(std::ptr::null(), <[u16]>::as_ptr),
        nShow: SW_SHOWNORMAL,
        hkeyClass: class_key.unwrap_or(std::ptr::null_mut()),
        ..Default::default()
    };
    // SAFETY: `info` is sized and initialized for this call; the verb, file,
    // parameter and directory buffers are null or NUL-terminated and outlive the call, and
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

/// The processes of Windows' "Open with" dialog that are running now.
#[cfg(all(test, windows))]
fn open_with_dialogs() -> std::collections::BTreeSet<String> {
    let listed = std::process::Command::new("tasklist")
        .args(["/fi", "imagename eq OpenWith.exe", "/fo", "csv", "/nh"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| line.strip_prefix("\"OpenWith.exe\",\""))
        .filter_map(|rest| rest.split('"').next().map(str::to_owned))
        .collect()
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "shows the Open with dialog of Windows and closes it again"]
fn open_with_shows_the_dialog_with_and_without_a_program() {
    let root = tempfile::tempdir().unwrap();
    // Windows has a program for .txt, and nothing registers the second one.
    for name in ["가 나.txt", "가 나.pp-no-program"] {
        let file = root.path().join(name);
        std::fs::write(&file, "x").unwrap();
        let before = open_with_dialogs();
        // A failed call shows Windows' own message and waits for its button.
        let (done, answer) = std::sync::mpsc::channel();
        let path = file.to_str().unwrap().to_owned();
        std::thread::spawn(move || done.send(open_file(&path, LaunchVerb::OpenWith, None)));
        let result = answer.recv_timeout(std::time::Duration::from_secs(10));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut shown = Vec::new();
        while matches!(result, Ok(Ok(())))
            && shown.is_empty()
            && std::time::Instant::now() < deadline
        {
            shown = open_with_dialogs().difference(&before).cloned().collect();
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        for process in &shown {
            let _ = std::process::Command::new("taskkill")
                .args(["/f", "/pid", process])
                .output();
        }
        assert!(matches!(result, Ok(Ok(()))), "{name}: {result:?}");
        assert!(!shown.is_empty(), "{name}: no dialog");
    }
}
