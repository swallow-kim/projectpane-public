//! What a file from a server is edited with on this PC. Whatever a server has
//! sent is only opened, and never run.
use super::{
    activation::{open_file_from, wide},
    programs::{arguments, start, system_folder, vscode},
};
use crate::domain::{Fault, FaultCode, LaunchVerb};
use serde::Deserialize;
use std::{env, ffi::OsStr, path::Path};
use windows_sys::Win32::UI::Shell::AssocIsDangerous;

/// What the person wants to edit files with, as a setting or for one file.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub enum EditorChoice {
    /// Visual Studio Code if it is there, and Notepad if not.
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "vscode")]
    VsCode,
    #[serde(rename = "notepad")]
    Notepad,
    /// What Windows opens such a file with.
    #[serde(rename = "windows")]
    WindowsDefault,
    /// Windows asks.
    #[serde(rename = "open_with")]
    OpenWith,
}

/// What a file is opened with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Editor {
    VsCode,
    Notepad,
    WindowsDefault,
    OpenWith,
}

/// How much of a file tells what it is.
pub const HEAD: usize = 8 << 10;

/// Files that are nothing but programs to Windows, or that start one.
const PROGRAMS: &[&str] = &[
    "appinstaller",
    "application",
    "appref-ms",
    "appx",
    "appxbundle",
    "bat",
    "cmd",
    "com",
    "cpl",
    "exe",
    "hta",
    "jse",
    "lnk",
    "msc",
    "msi",
    "msix",
    "msixbundle",
    "msp",
    "pif",
    "ps1",
    "reg",
    "scr",
    "url",
    "vbe",
    "vbs",
    "wsf",
    "wsh",
];

/// Files that programs which are often on a PC would run, and of which Windows
/// does not say that they are dangerous.
const SCRIPTS: &[&str] = &[
    "ahk", "au3", "bash", "cjs", "fish", "groovy", "jar", "js", "kts", "lua", "mjs", "php", "pl",
    "ps1xml", "psd1", "psm1", "py", "pyc", "pyw", "pyz", "pyzw", "rb", "rbw", "sh", "tcl", "zsh",
];

/// The text after the last dot of a name, as Windows takes it.
fn extension(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, extension)| extension)
}

fn is_one_of(name: &str, list: &[&str]) -> bool {
    let extension = extension(name);
    list.iter().any(|it| it.eq_ignore_ascii_case(extension))
}

/// Whether a file is a program by its name. Then nobody has to read it.
pub fn is_program(name: &str) -> bool {
    is_one_of(name, PROGRAMS)
}

/// Whether Windows could run the file when it only should open it.
fn runs(name: &str) -> bool {
    if is_one_of(name, SCRIPTS) {
        return true;
    }
    let extension = extension(name);
    if extension.is_empty() {
        // Windows asks what it is, but calls "." dangerous below.
        return false;
    }
    let extension = wide(OsStr::new(&format!(".{extension}")));
    // SAFETY: it only reads the text, which ends with a NUL.
    unsafe { AssocIsDangerous(extension.as_ptr()) != 0 }
}

/// Whether a file that begins with `head` can be edited as text.
pub fn looks_like_text(head: &[u8]) -> bool {
    let begins = |marks: &[&[u8]]| marks.iter().any(|mark| head.starts_with(mark));
    // Both orders of UTF-16. Every other character of it has a zero in it.
    let is_utf16 = begins(&[b"\xff\xfe", b"\xfe\xff"]);
    // Nobody edits these in the way that they are written.
    let is_document = begins(&[b"%PDF-", b"{\\rtf"]);
    is_utf16 || !is_document && !head.contains(&0)
}

/// What a file called `name` that begins with `head` is opened with. Programs
/// are refused, and so is what only a program could be meant to open that would
/// run it.
pub fn editor_for(
    choice: EditorChoice,
    name: &str,
    head: &[u8],
    has_vscode: bool,
) -> Result<Editor, Fault> {
    let refused = Err(Fault::new(FaultCode::ProgramNotOpened));
    if is_program(name) || head.starts_with(b"MZ") {
        return refused;
    }
    if choice == EditorChoice::OpenWith {
        return Ok(Editor::OpenWith);
    }
    match (looks_like_text(head), runs(name)) {
        (false, true) => refused,
        (false, false) => Ok(Editor::WindowsDefault),
        (true, false) if choice == EditorChoice::WindowsDefault => Ok(Editor::WindowsDefault),
        (true, _) if has_vscode && choice != EditorChoice::Notepad => Ok(Editor::VsCode),
        (true, _) => Ok(Editor::Notepad),
    }
}

/// Whether Visual Studio Code can be used.
pub fn has_vscode() -> bool {
    vscode().is_some()
}

/// Opens the file at `path`. Windows shows its own questions above the window
/// `owner`.
pub fn open(editor: Editor, path: &Path, owner: Option<isize>) -> Result<(), Fault> {
    let text = text(path)?;
    let verb = match editor {
        Editor::VsCode => return start(&code()?, &arguments(&[], &[text])?, owner),
        Editor::Notepad => {
            let notepad = system_folder()?.join("notepad.exe");
            return start(&notepad, &arguments(&[], &[text])?, owner);
        }
        Editor::WindowsDefault => LaunchVerb::Default,
        Editor::OpenWith => LaunchVerb::OpenWith,
    };
    // In its own folder it would keep that in use for as long as it runs.
    let home = env::home_dir();
    open_file_from(text, verb, home.as_deref(), owner)
}

/// Shows the differences between the file of the server and the own one, which
/// can be edited there.
pub fn compare(theirs: &Path, mine: &Path, owner: Option<isize>) -> Result<(), Fault> {
    let paths = [text(theirs)?, text(mine)?];
    start(&code()?, &arguments(&["--diff"], &paths)?, owner)
}

fn code() -> Result<std::path::PathBuf, Fault> {
    vscode().ok_or_else(|| Fault::new(FaultCode::NotFound))
}

fn text(path: &Path) -> Result<&str, Fault> {
    path.to_str()
        .ok_or_else(|| Fault::new(FaultCode::InvalidPath))
}

#[cfg(test)]
mod tests {
    use super::{EditorChoice::*, *};

    const TEXT: &[u8] = b"server {\n}\n";
    const PICTURE: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn editor(choice: EditorChoice, name: &str, head: &[u8]) -> Option<Editor> {
        editor_for(choice, name, head, true).ok()
    }

    #[test]
    fn text_is_opened_in_the_editor_that_was_chosen() {
        for (choice, with_vscode, without) in [
            (Auto, Editor::VsCode, Editor::Notepad),
            (VsCode, Editor::VsCode, Editor::Notepad),
            (Notepad, Editor::Notepad, Editor::Notepad),
            (
                WindowsDefault,
                Editor::WindowsDefault,
                Editor::WindowsDefault,
            ),
            (OpenWith, Editor::OpenWith, Editor::OpenWith),
        ] {
            for name in ["nginx.conf", "Makefile", ".bashrc", "한글.txt"] {
                let has = |has_vscode| editor_for(choice, name, TEXT, has_vscode);
                assert_eq!(has(true), Ok(with_vscode), "{choice:?} {name}");
                assert_eq!(has(false), Ok(without), "{choice:?} {name}");
            }
        }
    }

    #[test]
    fn what_is_no_text_is_opened_as_windows_does_it() {
        for choice in [Auto, VsCode, Notepad, WindowsDefault] {
            for name in ["logo.png", "data", "report.docx"] {
                let editor = editor(choice, name, PICTURE);
                assert_eq!(editor, Some(Editor::WindowsDefault), "{choice:?} {name}");
            }
        }
        assert_eq!(
            editor(OpenWith, "logo.png", PICTURE),
            Some(Editor::OpenWith)
        );
    }

    /// A double click must not run what a server has sent.
    #[test]
    fn scripts_are_only_opened_as_text() {
        for name in ["a.js", "b.py", "c.SH", "d.php", "e.pl", "f.inf", "g.rb"] {
            let editor = editor(WindowsDefault, name, TEXT);
            assert_eq!(editor, Some(Editor::VsCode), "{name}");
        }
        for name in ["a.jar", "b.pyc", "c.chm"] {
            assert_eq!(editor(WindowsDefault, name, PICTURE), None, "{name}");
        }
    }

    #[test]
    fn programs_are_refused_whatever_they_are_called() {
        for name in ["a.exe", "b.BAT", "c.ps1", "d.lnk", ".bat", "e.tar.cmd"] {
            for choice in [Auto, WindowsDefault, OpenWith] {
                let refused = editor_for(choice, name, TEXT, true);
                assert_eq!(
                    refused,
                    Err(Fault::new(FaultCode::ProgramNotOpened)),
                    "{name}"
                );
            }
            assert!(is_program(name), "{name}");
        }
        assert_eq!(editor(OpenWith, "photo.jpg", b"MZ\x90\0"), None);
        for name in ["exe", "bat", "program.exe.txt", "a.executable"] {
            assert!(!is_program(name), "{name}");
        }
    }

    #[test]
    fn text_is_known_by_how_a_file_begins() {
        for text in [
            &b""[..],
            TEXT,
            "한글\n".as_bytes(),
            b"\xff\xfeh\0i\0",
            b"\xfe\xff\0h\0i",
            // EUC-KR
            b"\xc7\xd1\xb1\xdb",
        ] {
            assert!(looks_like_text(text), "{text:?}");
        }
        for other in [
            PICTURE,
            b"\x7fELF\x02\x01\x01\0",
            b"%PDF-1.7\n",
            b"{\\rtf1\\ansi",
        ] {
            assert!(!looks_like_text(other), "{other:?}");
        }
    }
}
