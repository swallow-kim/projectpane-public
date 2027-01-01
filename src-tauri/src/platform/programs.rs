//! Programs the pane menu opens folders and files in, found where their
//! installers register them. Never looked up through PATH, and never a path
//! the page sends.

use super::{
    activation::{StaApartment, launch_fault, shell_execute, wide},
    explorer::static_verbs::{Key, extension},
};
use crate::domain::{AbsolutePath, ActivationKind, ActivationTarget, Fault, FaultCode};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

/// The longest command line passed on, in UTF-16 units with its NUL. Windows
/// refuses a little more than 32,000; the rest is room for the program's path.
const MAX_ARGUMENT_UNITS: usize = 30_000;
/// How long the Visual Studio locator may take to answer.
const LOCATE_TIMEOUT: Duration = Duration::from_secs(3);

/// A Windows program the pane menu opens the current folder in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderProgram {
    Explorer,
    /// Windows PowerShell 5.1, a part of Windows.
    Powershell,
    /// PowerShell 7 or later, where it is installed.
    Powershell7,
    Vscode,
    VisualStudio,
}

/// A program the pane menu opens the selected files and folders in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemProgram {
    Vscode,
    VisualStudio,
}

/// Opens the folder at `path` in `program`.
pub fn open_folder_in(
    path: &str,
    program: FolderProgram,
    owner: Option<isize>,
) -> Result<(), Fault> {
    let path = AbsolutePath::new(path.to_owned())?;
    let folder = path.as_path().as_os_str();
    let _apartment = StaApartment::initialize()?;
    let shell = |program: PathBuf| {
        // The folder is only the working directory, never part of a command line.
        shell_execute(
            None,
            &wide(program.as_os_str()),
            None,
            Some(&wide(folder)),
            None,
            owner,
        )
        .map_err(|error| Fault::new(launch_fault(error)))
    };
    let item = || {
        [ActivationTarget {
            kind: ActivationKind::Folder,
            path: path.as_path().to_string_lossy().into_owned(),
        }]
    };
    match program {
        FolderProgram::Explorer => {
            // The trailing separator keeps a program of the same name next to
            // the folder, such as `tool.exe` for `tool`, from being run.
            let mut target = folder.to_owned();
            if !target.to_string_lossy().ends_with(['\\', '/']) {
                target.push("\\");
            }
            let verb = wide(OsStr::new("explore"));
            shell_execute(Some(&verb), &wide(&target), None, None, None, owner)
                .map_err(|error| Fault::new(launch_fault(error)))
        }
        FolderProgram::Powershell => shell(powershell()?),
        FolderProgram::Powershell7 => shell(powershell7().ok_or_else(missing)?),
        FolderProgram::Vscode => open_items_in(&item(), ItemProgram::Vscode, owner),
        FolderProgram::VisualStudio => open_items_in(&item(), ItemProgram::VisualStudio, owner),
    }
}

/// Opens `items` together in `program`. Visual Studio takes one folder or any
/// number of files; anything else is refused with `InvalidRequest`.
pub fn open_items_in(
    items: &[ActivationTarget],
    program: ItemProgram,
    owner: Option<isize>,
) -> Result<(), Fault> {
    if items.is_empty() {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    for item in items {
        AbsolutePath::new(item.path.clone())?;
    }
    let (arguments, program) = match program {
        ItemProgram::Vscode => (arguments(&[], &paths(items))?, vscode()),
        ItemProgram::VisualStudio => (visual_studio_arguments(items)?, visual_studio()),
    };
    start(&program.ok_or_else(missing)?, &arguments, owner)
}

/// Starts `program` in its own folder, so that it does not keep the user's
/// folder in use after the files are closed.
pub(super) fn start(program: &Path, arguments: &[u16], owner: Option<isize>) -> Result<(), Fault> {
    let _apartment = StaApartment::initialize()?;
    let directory = program.parent().map(|folder| wide(folder.as_os_str()));
    shell_execute(
        None,
        &wide(program.as_os_str()),
        Some(arguments),
        directory.as_deref(),
        None,
        owner,
    )
    .map_err(|error| Fault::new(launch_fault(error)))
}

/// The program is not installed, or was removed since the menu listed it.
fn missing() -> Fault {
    Fault::new(FaultCode::NotFound)
}

fn paths(items: &[ActivationTarget]) -> Vec<&str> {
    items.iter().map(|item| item.path.as_str()).collect()
}

/// A folder or a solution is opened as such, other files in an editor of the
/// Visual Studio that is already running, if any.
fn visual_studio_arguments(items: &[ActivationTarget]) -> Result<Vec<u16>, Fault> {
    let options: &[&str] = match items {
        [
            ActivationTarget {
                kind: ActivationKind::Folder,
                ..
            },
        ] => &[],
        [only] if ["sln", "slnx"].contains(&extension(&only.path).to_lowercase().as_str()) => &[],
        [] => return Err(Fault::new(FaultCode::InvalidRequest)),
        files if files.iter().any(|item| item.kind == ActivationKind::Folder) => {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
        _ => &["/Edit"],
    };
    arguments(options, &paths(items))
}

/// `options` and then `paths`, each in quotes, as a NUL-terminated command line.
pub(super) fn arguments(options: &[&str], paths: &[&str]) -> Result<Vec<u16>, Fault> {
    let mut parts: Vec<String> = options.iter().map(|&option| option.to_owned()).collect();
    for path in paths {
        // Windows allows neither in a name; a quote would end the argument.
        if path.contains(['"', '\0']) {
            return Err(Fault::new(FaultCode::InvalidPath));
        }
        // Backslashes before the closing quote would escape it, so they are doubled.
        let trailing = &path[path.trim_end_matches('\\').len()..];
        parts.push(format!("\"{path}{trailing}\""));
    }
    let line: Vec<u16> = parts.join(" ").encode_utf16().chain(Some(0)).collect();
    if line.len() > MAX_ARGUMENT_UNITS {
        return Err(Fault::new(FaultCode::ResourceLimit));
    }
    Ok(line)
}

/// Windows PowerShell under the system folder, never looked up through PATH.
fn powershell() -> Result<PathBuf, Fault> {
    Ok(system_folder()?.join(r"WindowsPowerShell\v1.0\powershell.exe"))
}

pub(crate) fn system_folder() -> Result<PathBuf, Fault> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0u16; 260];
    // SAFETY: the buffer holds the 260 UTF-16 units passed as its size.
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(missing());
    }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(
        &buffer[..length],
    )))
}

/// PowerShell 7 where its installer or the Microsoft Store registered it, then
/// in its default folder.
pub(crate) fn powershell7() -> Option<PathBuf> {
    find("pwsh.exe", &[("ProgramFiles", r"PowerShell\7")])
}

/// Windows Terminal where the Microsoft Store registered it.
pub(crate) fn windows_terminal() -> Option<PathBuf> {
    find("wt.exe", &[("LOCALAPPDATA", r"Microsoft\WindowsApps")])
}

/// Visual Studio Code where its installer registered it, for this user or for
/// every user, then in its default folders.
pub(crate) fn vscode() -> Option<PathBuf> {
    find(
        "Code.exe",
        &[
            ("LOCALAPPDATA", r"Programs\Microsoft VS Code"),
            ("ProgramFiles", "Microsoft VS Code"),
        ],
    )
}

/// The newest installed Visual Studio with an IDE, as its own locator reports
/// it. The Build Tools alone are not one.
pub(crate) fn visual_studio() -> Option<PathBuf> {
    let locator = PathBuf::from(std::env::var_os("ProgramFiles(x86)")?)
        .join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    if !locator.is_file() {
        return None;
    }
    newest_devenv(|options| {
        let mut command = Command::new(&locator);
        command
            .args(["-latest", "-utf8", "-property", "productPath"])
            .args(options);
        output_within(&mut command, LOCATE_TIMEOUT)
    })
}

/// The IDE that `ask`, the locator with these further options, reports. It
/// leaves out previews unless told otherwise, so they are asked for only where
/// no release has an IDE.
fn newest_devenv(ask: impl Fn(&[&str]) -> Option<String>) -> Option<PathBuf> {
    located_devenv(&ask(&[])?).or_else(|| located_devenv(&ask(&["-prerelease"])?))
}

/// The IDE in the locator's answer, which is one path or nothing.
fn located_devenv(answer: &str) -> Option<PathBuf> {
    installed_exe(answer.lines().next()?, "devenv.exe")
}

/// `name` where Windows' "App Paths" says it is, then under `defaults`: an
/// environment variable that names a folder, and a folder below it.
fn find(name: &str, defaults: &[(&str, &str)]) -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let app_path = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{name}");
    let registered = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(|root| Key::open(root, &app_path)?.string(None));
    let defaults = defaults.iter().filter_map(|(variable, folder)| {
        let base = std::env::var(variable).ok()?;
        Some(format!(r"{base}\{folder}\{name}"))
    });
    registered
        .chain(defaults)
        .find_map(|path| installed_exe(&path, name))
}

/// `path` as a program to run: an existing file called `name` with a full path.
fn installed_exe(path: &str, name: &str) -> Option<PathBuf> {
    let path = PathBuf::from(path.trim().trim_matches('"'));
    let named = path
        .file_name()
        .is_some_and(|file| file.eq_ignore_ascii_case(name));
    (named && path.is_absolute() && path.is_file()).then_some(path)
}

/// What `command` prints, or `None` when it fails or is still running after
/// `limit`; it is then ended. Only for a few lines of output, which are read
/// after it ends. No window is shown.
fn output_within(command: &mut Command, limit: Duration) -> Option<String> {
    use std::{io::Read, os::windows::process::CommandExt, process::Stdio};
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
    let mut child = command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut output = String::new();
    child.stdout.take()?.read_to_string(&mut output).ok()?;
    status.success().then_some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: Vec<u16>) -> String {
        assert_eq!(line.last(), Some(&0), "the line ends with a NUL");
        String::from_utf16(&line[..line.len() - 1]).unwrap()
    }

    fn item(kind: ActivationKind, path: &str) -> ActivationTarget {
        ActivationTarget {
            kind,
            path: path.into(),
        }
    }

    #[test]
    fn arguments_quote_paths() {
        assert_eq!(
            text(arguments(&["/Edit"], &[r"C:\a b.txt", r"C:\c.txt"]).unwrap()),
            r#"/Edit "C:\a b.txt" "C:\c.txt""#
        );
        assert_eq!(
            text(arguments(&[], &[r"C:\한글 & x"]).unwrap()),
            r#""C:\한글 & x""#
        );
    }

    #[test]
    fn a_trailing_backslash_is_doubled() {
        assert_eq!(text(arguments(&[], &[r"D:\"]).unwrap()), r#""D:\\""#);
    }

    #[test]
    fn a_path_that_would_leave_its_quotes_is_refused() {
        for path in ["C:\\a\" /Command \"x", "C:\\a\0b"] {
            assert_eq!(
                arguments(&[], &[path]).unwrap_err().code,
                FaultCode::InvalidPath
            );
        }
    }

    #[test]
    fn a_line_over_30000_units_is_refused() {
        // Two quotes and the NUL come on top of the path.
        let longest = "x".repeat(MAX_ARGUMENT_UNITS - 3);
        assert_eq!(arguments(&[], &[&longest]).unwrap().len(), 30_000);
        let longer = format!("{longest}x");
        assert_eq!(
            arguments(&[], &[&longer]).unwrap_err().code,
            FaultCode::ResourceLimit
        );
    }

    #[test]
    fn powershell_is_the_one_in_the_system_folder() {
        let path = powershell().unwrap();
        assert!(path.is_absolute());
        assert!(path.is_file(), "{path:?}");
    }

    #[test]
    fn a_program_is_only_an_existing_file_of_its_name_with_a_full_path() {
        let root = tempfile::tempdir().unwrap();
        let pwsh = root.path().join("pwsh.exe");
        let other = root.path().join("other.exe");
        let installed_pwsh = |path: &str| installed_exe(path, "pwsh.exe");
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

    #[test]
    fn visual_studio_is_only_devenv() {
        let root = tempfile::tempdir().unwrap();
        let command_prompt = root.path().join("LaunchDevCmd.bat");
        let devenv = root.path().join("devenv.exe");
        std::fs::write(&command_prompt, "").unwrap();
        std::fs::write(&devenv, "").unwrap();
        // What the locator prints for the Build Tools and for an edition with an IDE.
        assert_eq!(
            located_devenv(&format!("{}\r\n", command_prompt.display())),
            None
        );
        assert_eq!(
            located_devenv(&format!("{}\r\n", devenv.display())),
            Some(devenv)
        );
        assert_eq!(located_devenv(""), None);
    }

    #[test]
    fn a_preview_of_visual_studio_is_used_only_without_a_release() {
        let root = tempfile::tempdir().unwrap();
        let install = |edition: &str| {
            let folder = root.path().join(edition);
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("devenv.exe"), "").unwrap();
            folder.join("devenv.exe")
        };
        let (release, preview) = (install("Community"), install("Preview"));
        let line = |path: &PathBuf| Some(format!("{}\r\n", path.display()));
        let answer = |released: Option<String>| {
            newest_devenv(|options| {
                if options.contains(&"-prerelease") {
                    line(&preview)
                } else {
                    released.clone()
                }
            })
        };
        assert_eq!(answer(line(&release)), Some(release.clone()));
        assert_eq!(answer(Some(String::new())), Some(preview.clone()));
        // A locator that did not answer in time is not asked again.
        assert_eq!(answer(None), None);
    }

    #[test]
    fn visual_studio_opens_one_folder_or_files() {
        use ActivationKind::{File, Folder};
        let line = |items: &[ActivationTarget]| visual_studio_arguments(items).map(text);
        assert_eq!(line(&[item(Folder, r"C:\src")]).unwrap(), r#""C:\src""#);
        for solution in [r"C:\a\App.sln", r"C:\a\App.SLNX"] {
            assert_eq!(
                line(&[item(File, solution)]).unwrap(),
                format!("\"{solution}\"")
            );
        }
        assert_eq!(
            line(&[item(File, r"C:\a.cs")]).unwrap(),
            r#"/Edit "C:\a.cs""#
        );
        assert_eq!(
            line(&[item(File, r"C:\a.cs"), item(File, r"C:\App.sln")]).unwrap(),
            r#"/Edit "C:\a.cs" "C:\App.sln""#
        );
        for refused in [
            vec![item(Folder, r"C:\a"), item(Folder, r"C:\b")],
            vec![item(File, r"C:\a.cs"), item(Folder, r"C:\b")],
            vec![],
        ] {
            assert_eq!(
                line(&refused).unwrap_err().code,
                FaultCode::InvalidRequest,
                "{refused:?}"
            );
        }
    }

    #[test]
    fn a_locator_that_does_not_answer_is_stopped() {
        let ping = system_folder().unwrap().join("ping.exe");
        let started = Instant::now();
        let mut command = Command::new(ping);
        command.args(["-n", "20", "127.0.0.1"]);
        assert_eq!(
            output_within(&mut command, Duration::from_millis(200)),
            None
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_relative_path_is_refused() {
        for program in [
            FolderProgram::Explorer,
            FolderProgram::Powershell,
            FolderProgram::Powershell7,
            FolderProgram::Vscode,
            FolderProgram::VisualStudio,
        ] {
            let refused = open_folder_in("relative", program, None);
            assert_eq!(refused.unwrap_err().code, FaultCode::InvalidPath);
        }
        for program in [ItemProgram::Vscode, ItemProgram::VisualStudio] {
            let refused = open_items_in(&[item(ActivationKind::File, "a.txt")], program, None);
            assert_eq!(refused.unwrap_err().code, FaultCode::InvalidPath);
        }
    }

    #[test]
    fn nothing_selected_opens_nothing() {
        for program in [ItemProgram::Vscode, ItemProgram::VisualStudio] {
            assert_eq!(
                open_items_in(&[], program, None).unwrap_err().code,
                FaultCode::InvalidRequest
            );
        }
    }
}
