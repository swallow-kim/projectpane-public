//! A terminal of Windows that is logged in to a server. ssh.exe asks the person
//! there by itself: the app gives no stored password, and no program of the app
//! stays in use as long as the window is open.
use super::{
    installed::find_ssh,
    launch::{SshTarget, own_arguments},
};
use crate::{
    domain::{Fault, FaultCode, remote::RemotePath},
    platform::{
        activation::{StaApartment, launch_fault, shell_execute, wide},
        programs::{system_folder, windows_terminal},
    },
};
use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// What cmd.exe takes is 8,191, with its own name.
const MAX_LINE_UNITS: usize = 8_000;

/// Goes to the folder in `$1`, see `in_octal`, and becomes the shell of the
/// person. If the folder does not open they read why and are at home.
///
/// Whichever shell the login has gets this in single quotes, which all of them
/// read alike. It has no `"`, `%` or `;`, as these mean something to cmd.exe or
/// to Windows Terminal, and so the folder cannot be in quotes: without `IFS` and
/// with `-f` its name stays in one piece.
const STAY_IN: &str = "set -f && IFS= && cd $(printf $1) && exec $SHELL -l || exec $SHELL -l";

/// Opens a terminal in the folder `path`. `owner` is the window that owns what
/// Windows may ask.
pub fn open(target: &SshTarget, path: &RemotePath, owner: Option<isize>) -> Result<(), Fault> {
    let ssh = find_ssh()?;
    let arguments = terminal_arguments(target, path.path());
    let (program, line) = match windows_terminal() {
        Some(program) => (program, windows_terminal_line(&ssh, &arguments)?),
        None => (
            system_folder()?.join("cmd.exe"),
            console_line(&ssh, &arguments)?,
        ),
    };
    // Otherwise the folder of the app would be in use as long as the window is
    // open, and could not be updated.
    let home = env::home_dir().filter(|home| home.is_dir());
    let folder = home.map_or_else(system_folder, Ok::<PathBuf, Fault>)?;
    let _apartment = StaApartment::initialize()?;
    shell_execute(
        None,
        &wide(program.as_os_str()),
        Some(&wide(OsStr::new(&line))),
        Some(&wide(folder.as_os_str())),
        None,
        owner,
    )
    .map_err(|error| Fault::new(launch_fault(error)))
}

/// The arguments of ssh.exe for a person at a terminal. What the ssh config says
/// counts as if they had typed it, except for a command of its own.
fn terminal_arguments(target: &SshTarget, path: &str) -> Vec<String> {
    let (own, host) = own_arguments(target);
    let mut arguments: Vec<String> = ["-t", "-o", "RemoteCommand=none"].map(Into::into).into();
    arguments.extend(own);
    arguments.extend(["--".into(), host.into()]);
    // A server with Windows has no `sh`. Its prompt says where it is.
    if !has_drive(path) {
        arguments.push(format!("sh -c '{STAY_IN}' sh '{}'", in_octal(path)));
    }
    arguments
}

/// `/C:/Users`, as OpenSSH for Windows writes it.
fn has_drive(path: &str) -> bool {
    let first = path.split('/').nth(1).unwrap_or_default();
    matches!(first.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic())
}

/// `path` for `printf`, without anything that means something else to any
/// program on the way. Its folders are named by whoever can write on the server.
fn in_octal(path: &str) -> String {
    let code = |byte: u8| match byte {
        b'/' | b'.' | b'_' | b'-' => char::from(byte).to_string(),
        byte if byte.is_ascii_alphanumeric() => char::from(byte).to_string(),
        byte => format!("\\{byte:03o}"),
    };
    path.bytes().map(code).collect()
}

/// For wt.exe. It begins another command at `;`, unless a backslash is before it.
fn windows_terminal_line(ssh: &Path, arguments: &[String]) -> Result<String, Fault> {
    let quoted = in_quotes(ssh, arguments)?;
    fitting(format!("new-tab {}", quoted.replace(';', r"\;")))
}

/// For cmd.exe. ssh.exe ends with 255 when the login fails, and with -1 when the
/// server goes away. The person has to read why before the window closes.
fn console_line(ssh: &Path, arguments: &[String]) -> Result<String, Fault> {
    let quoted = in_quotes(ssh, arguments)?;
    fitting(format!(
        "/d /v:off /s /c \"{quoted} & if errorlevel 255 (pause) else if not errorlevel 0 pause\""
    ))
}

/// ssh.exe and its arguments, each in quotes. None can have one inside, and none
/// ends with a backslash.
fn in_quotes(ssh: &Path, arguments: &[String]) -> Result<String, Fault> {
    let ssh = ssh.to_str().ok_or(Fault::new(FaultCode::InvalidPath))?;
    let parts = std::iter::once(ssh).chain(arguments.iter().map(String::as_str));
    let quoted = parts.map(|part| {
        if part.contains('"') || part.ends_with('\\') {
            return Err(Fault::new(FaultCode::InvalidPath));
        }
        Ok(format!("\"{part}\""))
    });
    Ok(quoted.collect::<Result<Vec<_>, Fault>>()?.join(" "))
}

fn fitting(line: String) -> Result<String, Fault> {
    if line.encode_utf16().count() > MAX_LINE_UNITS {
        return Err(Fault::new(FaultCode::ResourceLimit));
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::remote::{SavedServer, ServerAuth, ServerName};
    use std::{
        fs,
        os::windows::process::CommandExt,
        path::PathBuf,
        process::{Command, Stdio},
    };

    /// The shells that come with git.
    fn shells() -> PathBuf {
        let output = Command::new("git").arg("--exec-path").output().unwrap();
        let path = String::from_utf8(output.stdout).unwrap();
        let mut folders = Path::new(path.trim())
            .ancestors()
            .map(|folder| folder.join(r"usr\bin"));
        let folder = folders.find(|folder| folder.join("dash.exe").is_file());
        folder.expect("git brings its shells")
    }

    /// `C:\a` as these shells write it.
    fn unix(path: &Path) -> String {
        let path = path.to_str().unwrap().replace('\\', "/");
        let (drive, rest) = path.split_once(':').unwrap();
        format!("/{}{rest}", drive.to_lowercase())
    }

    fn config_host() -> SshTarget {
        SshTarget::ConfigHost(ServerName::parse("test-server").unwrap())
    }

    /// The last argument of ssh.exe, which the server gives to the login shell.
    fn remote_command(path: &str) -> String {
        terminal_arguments(&config_host(), path).pop().unwrap()
    }

    /// Where a login shell ends up, and what it says on the way. `login` reads
    /// the command and `sh` is what it finds under that name.
    fn opened(home: &Path, login: &str, sh: &str, path: &str) -> (String, String) {
        let shells = shells();
        let command = remote_command(path).replacen("sh ", &format!("{sh} "), 1);
        let shown = home.join("shown");
        // Takes the place of the shell that the person would see.
        fs::write(&shown, "#!/bin/sh\npwd\n").unwrap();
        let output = Command::new(shells.join(login))
            .args(["-c", &command])
            .env("PATH", &shells)
            .env("SHELL", unix(&shown))
            .current_dir(home)
            .output()
            .unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap().trim_end().to_owned();
        (text(output.stdout), text(output.stderr))
    }

    #[test]
    fn a_terminal_opens_in_the_folder_whatever_its_name_is() {
        let root = tempfile::tempdir().unwrap();
        let (home, folders) = (root.path().join("home"), root.path().join("folders"));
        fs::create_dir(&home).unwrap();
        fs::create_dir(&folders).unwrap();
        // What `[ab]` would find if it were a pattern.
        fs::create_dir(folders.join("a")).unwrap();
        for name in [
            "  it's  a",
            "-n",
            "[ab]",
            "x;touch pwned $(touch pwned) `touch pwned` ' && touch pwned && '",
            "~ $HOME 100%s %PATH% {a,b} !! #1 한글",
        ] {
            let folder = folders.join(name);
            fs::create_dir(&folder).unwrap();
            let path = unix(&folder);
            for (login, sh) in [("sh.exe", "sh"), ("dash.exe", "dash")] {
                let opened = opened(&home, login, sh, &path);
                assert_eq!(opened, (path.clone(), String::new()), "{login}");
            }
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 0, "{name}");
        }
        assert_eq!(fs::read_dir(&home).unwrap().count(), 1);
    }

    #[test]
    fn a_folder_that_is_gone_leaves_the_person_at_home() {
        let home = tempfile::tempdir().unwrap();
        for (login, sh) in [("sh.exe", "sh"), ("dash.exe", "dash")] {
            let (place, said) = opened(home.path(), login, sh, "/not here");
            assert!(place.ends_with(home.path().file_name().unwrap().to_str().unwrap()));
            assert!(said.contains("/not here"), "{said}");
        }
    }

    #[test]
    fn a_name_means_nothing_to_any_program_on_the_way() {
        for (path, wanted) in [
            ("/srv/a-b_c.d", "/srv/a-b_c.d"),
            // Another shell than sh can take a backslash before a quote for
            // something else.
            (
                r"/a\' && touch pwned && '",
                r"/a\134\047\040\046\046\040touch\040pwned\040\046\046\040\047",
            ),
            // Three digits always, or the next one would belong to them.
            ("/1 2", r"/1\0402"),
            (r#"/"%;*"#, r"/\042\045\073\052"),
            ("/가\n", r"/\352\260\200\012"),
        ] {
            assert_eq!(in_octal(path), wanted);
            let command = remote_command(path);
            assert!(command.ends_with(&format!("'{wanted}'")), "{command}");
            assert!(!command.contains(['"', '%', ';']), "{command}");
        }
    }

    #[test]
    fn ssh_goes_where_the_server_of_the_tab_is() {
        let arguments = |target: &SshTarget| {
            let mut arguments = terminal_arguments(target, "/srv");
            assert!(arguments.pop().unwrap().starts_with("sh -c "));
            arguments.join(" ")
        };
        assert_eq!(
            arguments(&config_host()),
            "-t -o RemoteCommand=none -- test-server"
        );
        let saved = SshTarget::Saved(SavedServer {
            name: ServerName::parse("test-server").unwrap(),
            host: "db.example.com".into(),
            port: 2222,
            user: "deploy".into(),
            start_path: String::new(),
            auth: ServerAuth::KeyFile {
                path: r"C:\my keys\id".into(),
            },
        });
        assert_eq!(
            arguments(&saved),
            r"-t -o RemoteCommand=none -p 2222 -l deploy -i C:\my keys\id -o IdentitiesOnly=yes -- db.example.com"
        );
    }

    #[test]
    fn a_server_with_windows_opens_its_own_shell() {
        // There is no `sh`. The prompt says where it is.
        for path in ["/C:/Users/deploy", "/d:"] {
            let arguments = terminal_arguments(&config_host(), path);
            assert_eq!(arguments.last().unwrap(), "test-server", "{path}");
        }
        assert!(remote_command("/C:x").starts_with("sh -c "));
    }

    /// Takes a command line apart as Windows does when no quote is escaped.
    fn apart(line: &str) -> Vec<String> {
        assert!(!line.contains("\\\""), "{line}");
        let (mut arguments, mut quoted) = (vec![String::new()], false);
        for letter in line.chars() {
            match letter {
                '"' => quoted = !quoted,
                ' ' if !quoted => arguments.push(String::new()),
                letter => arguments.last_mut().unwrap().push(letter),
            }
        }
        assert!(!quoted, "{line}");
        arguments
    }

    const SSH: &str = r"C:\Program Files\OpenSSH\ssh.exe";

    fn example() -> Vec<String> {
        let arguments = ["-t", "-i", r"C:\my;keys\id 1", "--", "test-server"];
        let mut arguments: Vec<_> = arguments.map(str::to_owned).into();
        arguments.push(remote_command("/x;calc.exe"));
        arguments
    }

    #[test]
    fn windows_terminal_starts_ssh_and_nothing_else() {
        let line = windows_terminal_line(Path::new(SSH), &example()).unwrap();
        // What it does with its command line, from its source: `;` begins
        // another command unless a backslash is before it, arguments with a
        // space get quotes again, and `%NAME%` is replaced.
        let mut arguments = apart(&line);
        assert_eq!(arguments.remove(0), "new-tab");
        let again = arguments.iter().map(|argument| {
            assert!(!argument.replace(r"\;", "").contains(';'), "{argument}");
            match argument.replace(r"\;", ";") {
                spaced if spaced.contains(' ') => format!("\"{spaced}\""),
                other => other,
            }
        });
        let again = again.collect::<Vec<_>>().join(" ");
        assert!(!again.contains('%'), "{again}");
        let mut started = apart(&again);
        assert_eq!(started.remove(0), SSH);
        assert_eq!(started, example());
    }

    #[test]
    fn a_console_starts_ssh_and_nothing_else() {
        let line = console_line(Path::new(SSH), &example()).unwrap();
        // cmd.exe takes the first and the last quote away.
        let command = line.strip_prefix("/d /v:off /s /c \"").unwrap();
        let command = command.strip_suffix('"').unwrap();
        let (command, _) = command.split_once(" & if errorlevel ").unwrap();
        // Whatever means something to it is in quotes.
        for (place, part) in command.split('"').enumerate() {
            assert!(place % 2 == 1 || part.trim().is_empty(), "{part}");
        }
        let mut started = apart(command);
        assert_eq!(started.remove(0), SSH);
        assert_eq!(started, example());
    }

    #[test]
    fn a_console_waits_for_a_key_only_when_ssh_itself_failed() {
        // ssh.exe ends with 255 when the login fails, and with -1 when the
        // server goes away. Everything else comes from the shell there.
        let shell = system_folder().unwrap();
        let shell = shell.join(r"WindowsPowerShell\v1.0\powershell.exe");
        for (code, waits) in [
            (255, true),
            (-1, true),
            (0, false),
            (1, false),
            (130, false),
        ] {
            let end = [
                "-NoProfile".into(),
                "-Command".into(),
                format!("exit {code}"),
            ];
            let line = console_line(&shell, &end).unwrap();
            let mut console = Command::new("cmd.exe");
            // Without a keyboard it says that it waits and goes on.
            let console = console.raw_arg(line).stdin(Stdio::null()).output();
            assert_eq!(!console.unwrap().stdout.is_empty(), waits, "{code}");
        }
    }

    #[test]
    fn a_path_that_does_not_fit_in_a_command_line_is_refused() {
        let arguments =
            |length| terminal_arguments(&config_host(), &format!("/{}", "x".repeat(length)));
        for line in [windows_terminal_line, console_line] {
            assert!(line(Path::new(SSH), &arguments(4_096)).is_ok());
            let refused = line(Path::new(SSH), &arguments(9_000)).unwrap_err();
            assert_eq!(refused.code, FaultCode::ResourceLimit);
        }
    }
}
