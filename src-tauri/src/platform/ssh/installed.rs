//! Which ssh.exe of this PC the app uses.
//!
//! One before 8.6 does not say that it is the server who asks something. A
//! server could ask for the passphrase of a key file in the words of ssh.exe,
//! and it would get the stored one. 7.7 does not even find the helper that
//! brings the questions here.
use crate::{
    domain::{Fault, FaultCode},
    platform::{programs::system_folder, version_info::VersionInfo},
};
use std::{
    env,
    path::{Path, PathBuf},
};

/// `(9, 5)`, and `9.5p1` as OpenSSH writes it.
type Version = ((u32, u32), String);

/// The messages of the window name it as well (`ssh_outdated`).
const NEEDED: (u32, u32) = (8, 6);

#[derive(Debug, PartialEq, Eq)]
enum Installed {
    Nothing,
    /// The version of the newest one, if it says so.
    Outdated(Option<String>),
    Ready(PathBuf),
}

/// The one of Windows, or the one of the installer. Never one that is only in
/// PATH.
fn folders() -> Result<Vec<PathBuf>, Fault> {
    let mut folders = vec![system_folder()?];
    folders.extend(env::var_os("ProgramFiles").map(PathBuf::from));
    Ok(folders)
}

pub(super) fn find_ssh() -> Result<PathBuf, Fault> {
    match find(&folders()?, version_of) {
        Installed::Ready(program) => Ok(program),
        Installed::Outdated(_) => Err(Fault::new(FaultCode::SshOutdated)),
        Installed::Nothing => Err(Fault::new(FaultCode::SshMissing)),
    }
}

/// The version of OpenSSH on this PC, if it is too old and says which it is.
pub fn outdated_version() -> Option<String> {
    match find(&folders().ok()?, version_of) {
        Installed::Outdated(version) => version,
        _ => None,
    }
}

fn find(folders: &[PathBuf], version_of: impl Fn(&Path) -> Option<Version>) -> Installed {
    let programs = folders.iter().map(|folder| folder.join(r"OpenSSH\ssh.exe"));
    let mut newest: Option<Option<Version>> = None;
    for program in programs.filter(|program| program.is_file()) {
        let version = version_of(&program);
        if version
            .as_ref()
            .is_some_and(|(number, _)| *number >= NEEDED)
        {
            return Installed::Ready(program);
        }
        newest = newest.max(Some(version));
    }
    newest.map_or(Installed::Nothing, |version| {
        Installed::Outdated(version.map(|(_, text)| text))
    })
}

fn version_of(program: &Path) -> Option<Version> {
    let information = VersionInfo::read(program)?;
    let mut texts = information.texts("ProductVersion");
    texts.find_map(|text| version_in(&text))
}

/// Reads `OpenSSH_9.5p1 for Windows`.
fn version_in(text: &str) -> Option<Version> {
    let start = text.find(|letter: char| letter.is_ascii_digit())?;
    let version = text[start..].split([' ', ',']).next()?;
    let (major, rest) = version.split_once('.')?;
    let minor = rest.split(|letter: char| !letter.is_ascii_digit()).next()?;
    let number = (major.parse().ok()?, minor.parse().ok()?);
    Some((number, version.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn openssh_says_its_version() {
        for (text, number, version) in [
            ("OpenSSH_7.7p1 for Windows", (7, 7), "7.7p1"),
            ("OpenSSH_8.1p1 for Windows", (8, 1), "8.1p1"),
            ("OpenSSH_8.6p1 for Windows", (8, 6), "8.6p1"),
            ("OpenSSH_9.5p1 for Windows", (9, 5), "9.5p1"),
            ("OpenSSH_10.0p2 for Windows", (10, 0), "10.0p2"),
            ("OpenSSH_10.12p1 for Windows", (10, 12), "10.12p1"),
            // The words of `ssh -V`.
            ("OpenSSH_for_Windows_9.5p1, LibreSSL 3.8.2", (9, 5), "9.5p1"),
        ] {
            assert_eq!(version_in(text), Some((number, version.into())), "{text}");
        }
        for text in ["", "OpenSSH for Windows", "OpenSSH_9 for Windows", "9.x"] {
            assert_eq!(version_in(text), None, "{text}");
        }
    }

    #[test]
    fn the_first_ssh_that_is_new_enough_is_used() {
        const WINDOWS: usize = 0;
        const INSTALLER: usize = 1;
        let outdated = |version: &str| Err(Some(version.to_owned()));
        for (versions, wanted) in [
            ([Some("9.5p1"), Some("10.0p2")], Ok(WINDOWS)),
            ([Some("8.6p1"), None], Ok(WINDOWS)),
            ([Some("7.7p1"), Some("9.8p3")], Ok(INSTALLER)),
            ([None, Some("10.0p2")], Ok(INSTALLER)),
            // The newest one is the one to tell about.
            ([Some("7.7p1"), Some("8.1p1")], outdated("8.1p1")),
            ([Some("8.5p1"), Some("7.7p1")], outdated("8.5p1")),
            // It says nothing about itself, so nobody knows what it does.
            ([Some(""), None], Err(None)),
            ([Some(""), Some("7.7p1")], outdated("7.7p1")),
            ([Some(""), Some("9.5p1")], Ok(INSTALLER)),
        ] {
            let folders = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
            let folders = folders.each_ref().map(|folder| folder.path().to_owned());
            let programs = folders.each_ref().map(|one| one.join(r"OpenSSH\ssh.exe"));
            for (program, version) in programs.iter().zip(versions) {
                fs::create_dir(program.parent().unwrap()).unwrap();
                if let Some(version) = version {
                    fs::write(program, version).unwrap();
                }
            }

            let found = find(&folders, |program| {
                version_in(&fs::read_to_string(program).unwrap())
            });

            let wanted = match wanted {
                Ok(place) => Installed::Ready(programs[place].clone()),
                Err(version) => Installed::Outdated(version),
            };
            assert_eq!(found, wanted, "{versions:?}");
        }
        assert_eq!(find(&[], version_of), Installed::Nothing);
    }

    #[test]
    fn the_program_file_says_the_version() {
        let ssh = system_folder().unwrap().join(r"OpenSSH\ssh.exe");
        let ((major, _), version) = version_of(&ssh).expect("the OpenSSH client of Windows");
        assert!(version.starts_with(&format!("{major}.")), "{version}");
        assert_eq!(version_of(Path::new(r"C:\no such folder\ssh.exe")), None);
    }
}
