//! Static Shell verbs registered for a file type, folders or the folder background.
//!
//! Only verbs Windows runs from a plain `command` line are listed: verbs carried
//! out by a COM handler, hidden or turned-off verbs and the verbs the pane menu
//! offers itself are left out. Command lines are never read for anything but
//! being non-empty: a verb runs through `ShellExecuteExW` by its name.

use crate::{
    domain::{AbsolutePath, ActivationKind, Fault, FaultCode, StaticVerb},
    platform::{
        activation::{StaApartment, launch_fault, shell_execute, wide},
        programs,
    },
};
use std::{collections::HashSet, ffi::OsStr, ptr};
use windows_sys::Win32::{
    Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS},
    System::Registry::{
        HKEY, HKEY_CLASSES_ROOT, KEY_READ, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
        RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegQueryValueExW,
    },
    UI::Shell::SHLoadIndirectString,
};

/// The most verbs one menu lists.
pub(crate) const MAX_STATIC_VERBS: usize = 64;
/// The `program` of a verb registered for one file type only.
pub(crate) const VERB_TYPE: &str = "verb-type";
/// Verb keys read under one `shell` key.
const MAX_ENUMERATED: u32 = 256;
/// The longest registry string read, in UTF-16 units.
const MAX_VALUE_UNITS: usize = 32 * 1024;
/// The buffer for a label loaded from a resource, in UTF-16 units.
const MAX_INDIRECT_UNITS: usize = 1024;
/// The longest label shown, in characters.
const MAX_LABEL_CHARS: usize = 200;
/// Verbs the pane menu offers itself, or that only Explorer should run.
const BUILTIN: [&str; 8] = [
    "open", "openas", "runas", "print", "printto", "edit", "explore", "find",
];
/// The same, for the folder background only.
const BUILTIN_BACKGROUND: [&str; 1] = ["powershell"];
/// Visual Studio's "Open in Visual Studio" and VS Code's own verb, which the
/// pane menu's items for the two programs stand in for.
const VISUAL_STUDIO_VERB: &str = "anycode";
const VSCODE_VERB: &str = "vscode";
/// The verbs of every file: `HKCR\*\shell`.
const ANY_FILE_SHELL: &str = r"*\shell";
/// Values that mark a verb run by a COM handler, hidden or turned off.
const SKIPPED_VALUES: [&str; 4] = [
    "ExplorerCommandHandler",
    "ProgrammaticAccessOnly",
    "LegacyDisable",
    "Extended",
];

/// Where Windows registers the verbs of one kind of item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerbScope<'a> {
    /// A file; `extension` has no dot and is empty for a name without one.
    File {
        extension: &'a str,
    },
    Folder,
    /// The empty space of an open folder.
    Background,
}

impl<'a> VerbScope<'a> {
    /// The scope of a listed entry at `path`.
    pub fn of_entry(kind: ActivationKind, path: &'a str) -> Self {
        match kind {
            ActivationKind::File => Self::File {
                extension: extension(path),
            },
            ActivationKind::Folder => Self::Folder,
        }
    }

    /// The first part of a verb id.
    fn name(self) -> &'static str {
        match self {
            Self::File { .. } => "file",
            Self::Folder => "folder",
            Self::Background => "background",
        }
    }

    /// The `shell` keys under `root`, in the order Windows looks a verb up.
    fn shell_keys(self, root: HKEY) -> Vec<String> {
        match self {
            Self::File { extension } => {
                let mut keys = Vec::with_capacity(3);
                if !extension.is_empty() {
                    let prog_id = Key::open(root, &format!(".{extension}"))
                        .and_then(|key| key.string(None))
                        .filter(|prog_id| !prog_id.trim().is_empty());
                    if let Some(prog_id) = prog_id {
                        keys.push(format!(r"{prog_id}\shell"));
                    }
                    keys.push(format!(r"SystemFileAssociations\.{extension}\shell"));
                }
                keys.push(ANY_FILE_SHELL.to_owned());
                keys
            }
            Self::Folder => vec![r"Directory\shell".to_owned(), r"Folder\shell".to_owned()],
            Self::Background => vec![r"Directory\Background\shell".to_owned()],
        }
    }
}

/// The text after the last dot of the file name at `path`; empty without one.
pub(crate) fn extension(path: &str) -> &str {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    name.rsplit_once('.').map_or("", |(_, extension)| extension)
}

/// The static verbs of `scope` registered under `root`, which stands for
/// `HKEY_CLASSES_ROOT`. A verb name is listed once, from the first key that has it.
/// With `vscode`, the app opens VS Code itself and leaves out VS Code's own verb.
pub(crate) fn list(root: HKEY, scope: VerbScope<'_>, vscode: bool) -> Vec<StaticVerb> {
    let mut verbs = Vec::new();
    let any_file = Key::open(root, ANY_FILE_SHELL);
    // A file's verb belongs to a program of its own only if every file has it.
    let for_one_type = |name: &str| {
        matches!(scope, VerbScope::File { .. })
            && any_file
                .as_ref()
                .is_none_or(|shell| static_label(shell, name).is_none())
    };
    // Windows runs a verb name from the first key that registers it, so a
    // later key never stands in for a skipped earlier one.
    let mut seen = HashSet::new();
    for path in scope.shell_keys(root) {
        let Some(shell) = Key::open(root, &path) else {
            continue;
        };
        for name in shell.subkeys() {
            if verbs.len() == MAX_STATIC_VERBS {
                return verbs;
            }
            let folded = name.to_lowercase();
            let offered = BUILTIN.contains(&folded.as_str())
                || (scope == VerbScope::Background
                    && BUILTIN_BACKGROUND.contains(&folded.as_str()))
                || folded == VISUAL_STUDIO_VERB
                || (vscode && folded == VSCODE_VERB);
            if offered || !seen.insert(folded.clone()) {
                continue;
            }
            if let Some(label) = static_label(&shell, &name) {
                verbs.push(StaticVerb {
                    id: format!("{}|{name}", scope.name()),
                    label,
                    program: if for_one_type(&name) {
                        VERB_TYPE.to_owned()
                    } else {
                        format!("verb:{folded}")
                    },
                });
            }
        }
    }
    verbs
}

/// The static verbs of `scope` registered on this computer.
pub fn registered(scope: VerbScope<'_>) -> Vec<StaticVerb> {
    list(HKEY_CLASSES_ROOT, scope, programs::vscode().is_some())
}

/// Where Windows is told to look a verb up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lookup {
    /// Where the item's own type comes first.
    Item,
    /// Among the verbs of every file only.
    EveryFile,
}

/// Where to look up the verb `verb_id` that a menu offered for an item of
/// `scope`, or none if it is not registered. The menu takes the verbs of every
/// file from one list for all types, so a file's type can have a verb of its own
/// with the same name; the one whose label was shown is run.
fn lookup(root: HKEY, scope: VerbScope<'_>, verb_id: &str, vscode: bool) -> Option<Lookup> {
    let find = |scope| {
        list(root, scope, vscode)
            .into_iter()
            .find(|verb| verb.id == verb_id)
    };
    let own = find(scope);
    let shared = match scope {
        VerbScope::File { extension } if !extension.is_empty() => {
            find(VerbScope::File { extension: "" })
        }
        _ => None,
    };
    match (own, shared) {
        (own, Some(shared)) if own.as_ref().is_none_or(|own| own.label != shared.label) => {
            Some(Lookup::EveryFile)
        }
        (own, _) => own.map(|_| Lookup::Item),
    }
}

/// Runs the registered verb `verb_id` on the item at `path`. Only a verb that
/// `registered` lists for the same scope, or for every file, runs; any other id
/// is refused.
pub fn run(
    path: &str,
    scope: VerbScope<'_>,
    verb_id: &str,
    owner: Option<isize>,
) -> Result<(), Fault> {
    let refused = || Fault::new(FaultCode::InvalidRequest);
    let (scope_name, name) = verb_id.split_once('|').ok_or_else(refused)?;
    if scope_name != scope.name() || name.is_empty() {
        return Err(refused());
    }
    let vscode = programs::vscode().is_some();
    let place = lookup(HKEY_CLASSES_ROOT, scope, verb_id, vscode).ok_or_else(refused)?;
    let path = AbsolutePath::new(path.to_owned())?;
    let _apartment = StaApartment::initialize()?;
    let file = wide(path.as_path().as_os_str());
    let verb = wide(OsStr::new(name));
    let (directory, class) = match scope {
        // Background verbs run in the open folder and are looked up under
        // its background key rather than the folder's own verbs.
        VerbScope::Background => (
            Some(file.clone()),
            Some(
                Key::open(HKEY_CLASSES_ROOT, r"Directory\Background")
                    .ok_or_else(|| Fault::new(FaultCode::NoAssociation))?,
            ),
        ),
        VerbScope::File { .. } | VerbScope::Folder => (
            path.as_path()
                .parent()
                .map(|parent| wide(parent.as_os_str())),
            match place {
                Lookup::Item => None,
                Lookup::EveryFile => Some(
                    Key::open(HKEY_CLASSES_ROOT, "*")
                        .ok_or_else(|| Fault::new(FaultCode::NoAssociation))?,
                ),
            },
        ),
    };
    shell_execute(
        Some(&verb),
        &file,
        None,
        directory.as_deref(),
        class.as_ref().map(|key| key.0),
        owner,
    )
    .map_err(|error| Fault::new(launch_fault(error)))
}

/// The label of the verb `name` under `shell`, if Windows runs it from a
/// plain command line.
fn static_label(shell: &Key, name: &str) -> Option<String> {
    let verb = Key::open(shell.0, name)?;
    if SKIPPED_VALUES.iter().any(|value| verb.has_value(value))
        || Key::open(verb.0, "DropTarget").is_some()
    {
        return None;
    }
    let command = Key::open(verb.0, "command")?;
    let runs_a_command_line = command
        .string(None)
        .is_some_and(|line| !line.trim().is_empty());
    if command.has_value("DelegateExecute") || !runs_a_command_line {
        return None;
    }
    Some(
        [verb.string(Some("MUIVerb")), verb.string(None)]
            .into_iter()
            .flatten()
            .find_map(|text| display_text(&text))
            .unwrap_or_else(|| name.to_owned()),
    )
}

/// `text` as a menu label: a resource reference loaded, accelerator marks
/// removed and blanks trimmed; `None` when nothing is left.
fn display_text(text: &str) -> Option<String> {
    let text = if text.starts_with('@') {
        load_indirect(text)?
    } else {
        text.to_owned()
    };
    tidy_label(&text)
}

/// `text` on one line without access keys and blanks around it; `None` when
/// nothing is left.
pub(crate) fn tidy_label(text: &str) -> Option<String> {
    let label: String = without_access_keys(text)
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    let label = label.trim();
    (!label.is_empty()).then(|| label.chars().take(MAX_LABEL_CHARS).collect())
}

/// Removes the `&` that marks an access key, and the whole `(&X)` that labels
/// without Latin letters carry; `&&` stands for one `&`.
fn without_access_keys(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut label = String::with_capacity(text.len());
    let mut rest = characters.as_slice();
    while let [character, after @ ..] = rest {
        rest = match rest {
            ['(', '&', key, ')', after @ ..] if *key != '&' => after,
            ['&', '&', after @ ..] => {
                label.push('&');
                after
            }
            ['&', after @ ..] => after,
            _ => {
                label.push(*character);
                after
            }
        };
    }
    label
}

/// Loads an `@file,-id` resource string.
fn load_indirect(source: &str) -> Option<String> {
    let source = wide(OsStr::new(source));
    let mut buffer = vec![0u16; MAX_INDIRECT_UNITS];
    let capacity = u32::try_from(buffer.len()).ok()?;
    // SAFETY: the source is NUL-terminated and the output buffer holds
    // `capacity` UTF-16 units; both outlive the call, and the reserved
    // argument is null as required.
    let result = unsafe {
        SHLoadIndirectString(source.as_ptr(), buffer.as_mut_ptr(), capacity, ptr::null())
    };
    if result < 0 {
        return None;
    }
    let end = buffer.iter().position(|&unit| unit == 0)?;
    String::from_utf16(&buffer[..end]).ok()
}

/// An open registry key, closed on drop.
pub(crate) struct Key(HKEY);

impl Key {
    pub(crate) fn open(parent: HKEY, path: &str) -> Option<Self> {
        let path = wide(OsStr::new(path));
        let mut key = ptr::null_mut();
        // SAFETY: the path is NUL-terminated and outlives the call; the handle
        // written on success is owned and closed by the returned guard.
        let status = unsafe { RegOpenKeyExW(parent, path.as_ptr(), 0, KEY_READ, &mut key) };
        (status == ERROR_SUCCESS).then_some(Self(key))
    }

    /// The handle, for opening keys below this one.
    pub(crate) fn handle(&self) -> HKEY {
        self.0
    }

    pub(crate) fn has_value(&self, name: &str) -> bool {
        let name = wide(OsStr::new(name));
        // SAFETY: the key is open and the name is NUL-terminated; no type or
        // data buffers are passed, so the call only reports whether the value exists.
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        status == ERROR_SUCCESS
    }

    /// A string value; `None` reads the key's default value.
    pub(crate) fn string(&self, name: Option<&str>) -> Option<String> {
        self.text(name, RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND)
    }

    /// The same, with the environment variables in it replaced.
    pub(crate) fn expanded_string(&self, name: Option<&str>) -> Option<String> {
        self.text(name, RRF_RT_REG_SZ)
    }

    fn text(&self, name: Option<&str>, kinds: u32) -> Option<String> {
        let name = name.map(|name| wide(OsStr::new(name)));
        let name = name.as_ref().map_or(ptr::null(), |name| name.as_ptr());
        let mut buffer = vec![0u16; 256];
        loop {
            let mut bytes = u32::try_from(buffer.len() * 2).ok()?;
            // SAFETY: the key is open, the name is null or NUL-terminated, and
            // `bytes` is the byte size of the buffer, which outlives the call.
            let status = unsafe {
                RegGetValueW(
                    self.0,
                    ptr::null(),
                    name,
                    kinds,
                    ptr::null_mut(),
                    buffer.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            let units = usize::try_from(bytes).ok()? / 2;
            match status {
                ERROR_SUCCESS => {
                    let text = &buffer[..units.min(buffer.len())];
                    let end = text
                        .iter()
                        .position(|&unit| unit == 0)
                        .unwrap_or(text.len());
                    return String::from_utf16(&text[..end]).ok();
                }
                ERROR_MORE_DATA if units < MAX_VALUE_UNITS => buffer.resize(units + 1, 0),
                _ => return None,
            }
        }
    }

    /// The names of the first `MAX_ENUMERATED` subkeys.
    pub(crate) fn subkeys(&self) -> Vec<String> {
        let mut names = Vec::new();
        for index in 0..MAX_ENUMERATED {
            // A key name has at most 255 characters.
            let mut name = [0u16; 256];
            let mut length = name.len() as u32;
            // SAFETY: the key is open and `length` is the capacity of `name`
            // in UTF-16 units; the optional class and time outputs are null.
            let status = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    name.as_mut_ptr(),
                    &mut length,
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            // A name that is not valid UTF-16 could not be run by name.
            if let Ok(name) = String::from_utf16(&name[..(length as usize).min(name.len())]) {
                names.push(name);
            }
        }
        names
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by `Key::open` and is closed once here.
        unsafe { RegCloseKey(self.0) };
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::domain::{FaultCode, StaticVerb};
    use std::{
        sync::atomic::{AtomicU32, Ordering},
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_ALL_ACCESS, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegDeleteKeyW, RegDeleteTreeW, RegOpenKeyExW, RegSetValueExW,
    };

    // The throwaway tree stands in for HKEY_CLASSES_ROOT, so `list` reads the
    // same relative keys from it as from the real one:
    /// `HKCR\.txt`; its default value names the ProgID.
    const EXTENSION: &str = ".txt";
    const PROG_ID: &str = "ProjectPaneTest.File";
    /// Stands for `HKCR\<ProgID of .txt>\shell`.
    const PROG_ID_SHELL: &str = r"ProjectPaneTest.File\shell";
    /// Stands for `HKCR\SystemFileAssociations\.txt\shell`.
    const SYSTEM_SHELL: &str = r"SystemFileAssociations\.txt\shell";
    /// Stands for `HKCR\Directory\shell`.
    const FOLDER_SHELL: &str = r"Directory\shell";
    /// Stands for `HKCR\Folder\shell`.
    const FOLDER_CLASS_SHELL: &str = r"Folder\shell";
    /// Stands for `HKCR\Directory\Background\shell`.
    const BACKGROUND_SHELL: &str = r"Directory\Background\shell";
    const TXT: VerbScope<'static> = VerbScope::File { extension: "txt" };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    /// A name no other test run uses.
    fn unique(prefix: &str) -> String {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.subsec_nanos());
        format!(
            "{prefix}-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
    }

    fn create(parent: HKEY, subkey: &str) -> HKEY {
        let subkey = wide(subkey);
        let mut key = std::ptr::null_mut();
        // SAFETY: the subkey is NUL-terminated and outlives the call; the
        // output handle is written by the call and closed by the caller.
        let status = unsafe {
            RegCreateKeyExW(
                parent,
                subkey.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_ALL_ACCESS,
                std::ptr::null(),
                &mut key,
                std::ptr::null_mut(),
            )
        };
        assert_eq!(status, 0, "RegCreateKeyExW");
        key
    }

    /// Sets a string value; an empty name is the key's default value.
    fn set(key: HKEY, name: &str, value: &str) {
        let name = (!name.is_empty()).then(|| wide(name));
        let value = wide(value);
        let bytes = u32::try_from(value.len() * 2).unwrap();
        // SAFETY: the name is null or NUL-terminated, and `bytes` is the size
        // of the NUL-terminated UTF-16 value, which outlives the call.
        let status = unsafe {
            RegSetValueExW(
                key,
                name.as_ref().map_or(std::ptr::null(), |name| name.as_ptr()),
                0,
                REG_SZ,
                value.as_ptr().cast(),
                bytes,
            )
        };
        assert_eq!(status, 0, "RegSetValueExW");
    }

    fn close(key: HKEY) {
        // SAFETY: `key` was opened by `create` and is closed once.
        unsafe { RegCloseKey(key) };
    }

    /// Deletes `HKCU\<path>` and everything under it.
    fn delete_tree(path: &str) {
        let path = wide(path);
        // SAFETY: the path is NUL-terminated and names a key under HKCU that
        // only these tests create.
        unsafe {
            RegDeleteTreeW(HKEY_CURRENT_USER, path.as_ptr());
            RegDeleteKeyW(HKEY_CURRENT_USER, path.as_ptr());
        }
    }

    fn exists(path: &str) -> bool {
        let path = wide(path);
        let mut key = std::ptr::null_mut();
        // SAFETY: the path is NUL-terminated; a key opened here is closed at once.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                path.as_ptr(),
                0,
                KEY_ALL_ACCESS,
                &mut key,
            )
        };
        if status == 0 {
            close(key);
        }
        status == 0
    }

    /// The throwaway tree under `HKCU\Software\ProjectPaneTest-<n>` that stands in
    /// for `HKEY_CLASSES_ROOT`, removed on drop.
    pub(crate) struct TestRoot {
        pub(crate) key: HKEY,
        path: String,
    }

    impl TestRoot {
        pub(crate) fn new() -> Self {
            let path = format!(r"Software\{}", unique("ProjectPaneTest"));
            let root = Self {
                key: create(HKEY_CURRENT_USER, &path),
                path,
            };
            root.set(EXTENSION, "", PROG_ID);
            root
        }

        /// Sets a value of `subkey`, creating the key.
        pub(crate) fn set(&self, subkey: &str, name: &str, value: &str) {
            let key = create(self.key, subkey);
            set(key, name, value);
            close(key);
        }

        /// Registers `<shell>\<verb>` with `values`; `command` is the default
        /// value of its `command` subkey.
        fn verb(&self, shell: &str, verb: &str, command: Option<&str>, values: &[(&str, &str)]) {
            let key = create(self.key, &format!(r"{shell}\{verb}"));
            for (name, value) in values {
                set(key, name, value);
            }
            close(key);
            if let Some(command) = command {
                self.set(&format!(r"{shell}\{verb}\command"), "", command);
            }
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            close(self.key);
            delete_tree(&self.path);
        }
    }

    fn ids(verbs: Vec<StaticVerb>) -> Vec<String> {
        let mut ids: Vec<_> = verbs.into_iter().map(|verb| verb.id).collect();
        ids.sort();
        ids
    }

    fn labels(verbs: Vec<StaticVerb>) -> Vec<String> {
        let mut labels: Vec<_> = verbs.into_iter().map(|verb| verb.label).collect();
        labels.sort();
        labels
    }

    #[test]
    fn a_test_root_is_removed_when_dropped() {
        let root = TestRoot::new();
        root.verb(ANY_FILE_SHELL, "code", Some("x.exe"), &[]);
        let path = root.path.clone();
        assert!(exists(&path));
        drop(root);
        assert!(!exists(&path));
    }

    #[test]
    fn static_commands_are_listed_with_labels() {
        let root = TestRoot::new();
        root.verb(
            ANY_FILE_SHELL,
            "Code",
            Some(r#"x.exe "%1""#),
            &[("MUIVerb", "Code로 열기")],
        );
        assert_eq!(
            list(root.key, TXT, false),
            [StaticVerb {
                id: "file|Code".into(),
                label: "Code로 열기".into(),
                program: "verb:code".into()
            }]
        );
    }

    #[test]
    fn a_command_for_every_file_runs_for_a_type_that_hides_or_replaces_its_name() {
        let root = TestRoot::new();
        for name in ["CODE", "hidden", "same", "relabeled"] {
            root.verb(ANY_FILE_SHELL, name, Some("x.exe"), &[]);
        }
        root.verb(PROG_ID_SHELL, "code", Some("y.exe"), &[]);
        root.verb(PROG_ID_SHELL, "hidden", Some("y.exe"), &[("Extended", "")]);
        root.verb(PROG_ID_SHELL, "same", Some("y.exe"), &[]);
        root.verb(PROG_ID_SHELL, "relabeled", Some("y.exe"), &[("", "Other")]);
        root.verb(PROG_ID_SHELL, "typed", Some("y.exe"), &[]);
        let found = |id| lookup(root.key, TXT, id, false);
        assert_eq!(found("file|CODE"), Some(Lookup::EveryFile));
        assert_eq!(found("file|hidden"), Some(Lookup::EveryFile));
        assert_eq!(found("file|relabeled"), Some(Lookup::EveryFile));
        // The same name and label: Windows runs what it finds first, as always.
        assert_eq!(found("file|same"), Some(Lookup::Item));
        assert_eq!(found("file|typed"), Some(Lookup::Item));
        assert_eq!(found("file|missing"), None);
        assert_eq!(
            lookup(root.key, VerbScope::Folder, "file|CODE", false),
            None
        );
    }

    #[test]
    fn a_label_loses_its_access_key() {
        for (text, label) in [
            ("&Open", "Open"),
            ("명령 창 열기(&W)", "명령 창 열기"),
            ("보내기(&S)...", "보내기..."),
            ("R&&D (&&)", "R&D (&)"),
            ("Paste (x)", "Paste (x)"),
        ] {
            assert_eq!(tidy_label(text).as_deref(), Some(label));
        }
    }

    #[test]
    fn delegate_and_extended_verbs_are_skipped() {
        let root = TestRoot::new();
        root.verb(ANY_FILE_SHELL, "delegated", Some("x.exe"), &[]);
        root.set(
            &format!(r"{ANY_FILE_SHELL}\delegated\command"),
            "DelegateExecute",
            "{00000000-0000-0000-0000-000000000001}",
        );
        root.verb(ANY_FILE_SHELL, "dropped", Some("x.exe"), &[]);
        root.set(
            &format!(r"{ANY_FILE_SHELL}\dropped\DropTarget"),
            "Clsid",
            "{00000000-0000-0000-0000-000000000002}",
        );
        for value in [
            "Extended",
            "ExplorerCommandHandler",
            "ProgrammaticAccessOnly",
            "LegacyDisable",
        ] {
            root.verb(
                ANY_FILE_SHELL,
                &format!("with-{value}"),
                Some("x.exe"),
                &[(value, "")],
            );
        }
        root.verb(ANY_FILE_SHELL, "without-command", None, &[]);
        root.verb(ANY_FILE_SHELL, "empty-command", Some(""), &[]);
        root.verb(ANY_FILE_SHELL, "kept", Some("x.exe"), &[]);
        assert_eq!(ids(list(root.key, TXT, false)), ["file|kept"]);
    }

    #[test]
    fn builtin_verbs_are_skipped() {
        let root = TestRoot::new();
        for verb in [
            "open", "openas", "runas", "print", "printto", "edit", "explore", "find",
        ] {
            root.verb(ANY_FILE_SHELL, verb, Some("x.exe"), &[]);
        }
        root.verb(SYSTEM_SHELL, "RunAs", Some("x.exe"), &[]);
        root.verb(PROG_ID_SHELL, "PrintTo", Some("x.exe /pt"), &[]);
        assert_eq!(list(root.key, TXT, false), []);
    }

    #[test]
    fn powershell_is_skipped_only_where_the_pane_menu_offers_it() {
        let root = TestRoot::new();
        for shell in [BACKGROUND_SHELL, FOLDER_SHELL] {
            root.verb(shell, "Powershell", Some("x.exe"), &[]);
        }
        assert_eq!(list(root.key, VerbScope::Background, false), []);
        assert_eq!(
            ids(list(root.key, VerbScope::Folder, false)),
            ["folder|Powershell"]
        );
    }

    #[test]
    fn accelerator_marks_are_removed() {
        let root = TestRoot::new();
        root.verb(
            PROG_ID_SHELL,
            "edit-with-x",
            Some("x.exe"),
            &[("", "&Edit with X")],
        );
        root.verb(
            PROG_ID_SHELL,
            "save-and-run",
            Some("x.exe"),
            &[("MUIVerb", "Save && &Run")],
        );
        assert_eq!(
            labels(list(root.key, TXT, false)),
            ["Edit with X", "Save & Run"]
        );
    }

    #[test]
    fn at_most_64_are_returned() {
        let root = TestRoot::new();
        for index in 0..70 {
            root.verb(
                ANY_FILE_SHELL,
                &format!("verb-{index:02}"),
                Some("x.exe"),
                &[],
            );
        }
        assert_eq!(list(root.key, TXT, false).len(), 64);
    }

    #[test]
    fn folder_verbs_include_the_folder_class() {
        let root = TestRoot::new();
        root.verb(
            FOLDER_CLASS_SHELL,
            "Search Everything...",
            Some("x.exe"),
            &[],
        );
        root.verb(FOLDER_CLASS_SHELL, "scan", Some("x.exe"), &[("", "Folder")]);
        root.verb(FOLDER_SHELL, "scan", Some("x.exe"), &[("", "Directory")]);
        let verb = |name: &str, label: &str| StaticVerb {
            id: format!("folder|{name}"),
            label: label.into(),
            program: format!("verb:{}", name.to_lowercase()),
        };
        assert_eq!(
            list(root.key, VerbScope::Folder, false),
            [
                verb("scan", "Directory"),
                verb("Search Everything...", "Search Everything..."),
            ]
        );
        assert_eq!(list(root.key, VerbScope::Background, false), []);
    }

    #[test]
    fn editor_verbs_give_way_to_the_apps_own_items() {
        let root = TestRoot::new();
        for shell in [ANY_FILE_SHELL, FOLDER_SHELL, BACKGROUND_SHELL] {
            root.verb(shell, "AnyCode", Some("x.exe"), &[]);
            root.verb(shell, "VSCode", Some("x.exe"), &[]);
        }
        for scope in [TXT, VerbScope::Folder, VerbScope::Background] {
            assert_eq!(list(root.key, scope, true), []);
            assert_eq!(
                ids(list(root.key, scope, false)),
                [format!("{}|VSCode", scope.name())]
            );
        }
    }

    #[test]
    fn a_command_for_one_type_is_marked_verb_type() {
        let root = TestRoot::new();
        root.verb(PROG_ID_SHELL, "3D Edit", Some("x.exe"), &[]);
        root.verb(SYSTEM_SHELL, "convert", Some("x.exe"), &[]);
        // Not a command the menu could show for every file.
        root.verb(ANY_FILE_SHELL, "convert", None, &[]);
        root.verb(ANY_FILE_SHELL, "tailscale", Some("x.exe"), &[]);
        let programs: Vec<_> = list(root.key, TXT, false)
            .into_iter()
            .map(|verb| (verb.id, verb.program))
            .collect();
        assert_eq!(
            programs,
            [
                ("file|3D Edit".into(), VERB_TYPE.into()),
                ("file|convert".into(), VERB_TYPE.into()),
                ("file|tailscale".into(), "verb:tailscale".to_owned()),
            ]
        );
    }

    #[test]
    fn a_verb_in_two_sources_is_listed_once() {
        let root = TestRoot::new();
        root.verb(
            PROG_ID_SHELL,
            "code",
            Some("x.exe"),
            &[("MUIVerb", "From the ProgID")],
        );
        root.verb(
            SYSTEM_SHELL,
            "code",
            Some("x.exe"),
            &[("MUIVerb", "From the extension")],
        );
        root.verb(
            ANY_FILE_SHELL,
            "CODE",
            Some("x.exe"),
            &[("MUIVerb", "From every file")],
        );
        root.verb(SYSTEM_SHELL, "scan", Some("x.exe"), &[]);
        assert_eq!(
            list(root.key, TXT, false),
            [
                StaticVerb {
                    id: "file|code".into(),
                    label: "From the ProgID".into(),
                    // Registered for every file as well.
                    program: "verb:code".into()
                },
                StaticVerb {
                    id: "file|scan".into(),
                    label: "scan".into(),
                    program: VERB_TYPE.into()
                },
            ]
        );
    }

    #[test]
    fn each_scope_reads_its_own_keys() {
        let root = TestRoot::new();
        root.verb(FOLDER_SHELL, "folder-verb", Some("x.exe"), &[]);
        root.verb(BACKGROUND_SHELL, "background-verb", Some("x.exe"), &[]);
        root.verb(ANY_FILE_SHELL, "file-verb", Some("x.exe"), &[]);
        root.verb(PROG_ID_SHELL, "text-verb", Some("x.exe"), &[]);
        assert_eq!(
            ids(list(root.key, VerbScope::Folder, false)),
            ["folder|folder-verb"]
        );
        assert_eq!(
            ids(list(root.key, VerbScope::Background, false)),
            ["background|background-verb"]
        );
        assert_eq!(
            ids(list(root.key, TXT, false)),
            ["file|file-verb", "file|text-verb"]
        );
        // Other extensions, and names without one, get only the verbs for every file.
        for extension in ["md", ""] {
            assert_eq!(
                ids(list(root.key, VerbScope::File { extension }, false)),
                ["file|file-verb"]
            );
        }
    }

    #[test]
    fn a_label_falls_back_to_the_verb_name() {
        let root = TestRoot::new();
        root.verb(ANY_FILE_SHELL, "plain", Some("x.exe"), &[]);
        root.verb(ANY_FILE_SHELL, "blank", Some("x.exe"), &[("", "  ")]);
        root.verb(
            ANY_FILE_SHELL,
            "unresolved",
            Some("x.exe"),
            &[("MUIVerb", "@projectpane-missing.dll,-1")],
        );
        assert_eq!(
            labels(list(root.key, TXT, false)),
            ["blank", "plain", "unresolved"]
        );
    }

    #[test]
    fn the_extension_is_the_text_after_the_last_dot() {
        assert_eq!(extension(r"C:\a\b.TXT"), "TXT");
        assert_eq!(extension(r"C:\a\b.tar.gz"), "gz");
        assert_eq!(extension(r"C:\a\.gitignore"), "gitignore");
        assert_eq!(extension(r"C:\a.b\README"), "");
    }

    #[test]
    fn run_refuses_a_verb_that_windows_does_not_list() {
        let folder = tempfile::Builder::new()
            .prefix("pp-verbs-")
            .tempdir_in(std::env::temp_dir())
            .unwrap();
        let path = folder.path().to_str().unwrap();
        let missing = format!("background|{}", unique("pp-missing"));
        for id in [missing.as_str(), "folder|x", "background|", ""] {
            assert_eq!(
                run(path, VerbScope::Background, id, None).unwrap_err().code,
                FaultCode::InvalidRequest,
                "{id}"
            );
        }
    }

    /// Removes the verb registered for the current user even if the test panics.
    struct RegisteredVerb(String);

    impl Drop for RegisteredVerb {
        fn drop(&mut self) {
            delete_tree(&self.0);
        }
    }

    #[test]
    #[ignore = "registers file verbs for the current user and runs one through the Windows shell"]
    fn a_command_for_every_file_runs_although_the_type_hides_its_name() {
        let name = unique("pp-test");
        let any = RegisteredVerb(format!(r"Software\Classes\*\shell\{name}"));
        let typed = RegisteredVerb(format!(
            r"Software\Classes\SystemFileAssociations\.{name}\shell\{name}"
        ));
        let command = |verb: &RegisteredVerb, says: &str| {
            let key = create(HKEY_CURRENT_USER, &format!(r"{}\command", verb.0));
            set(key, "", &format!(r#"cmd /c echo {says}> "%1.ran""#));
            close(key);
        };
        command(&any, "every file");
        command(&typed, "one type");
        let hidden = create(HKEY_CURRENT_USER, &typed.0);
        set(hidden, "Extended", "");
        close(hidden);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(format!("a b.{name}"));
        std::fs::write(&path, "x").unwrap();
        // See `background_verb_runs_in_the_folder` for the other thread.
        let (sender, receiver) = std::sync::mpsc::channel();
        let (target, id, extension) = (
            path.to_str().unwrap().to_owned(),
            format!("file|{name}"),
            name.clone(),
        );
        std::thread::spawn(move || {
            let scope = VerbScope::File {
                extension: &extension,
            };
            let _ = sender.send(run(&target, scope, &id, None));
        });
        let result = receiver
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| "ShellExecuteExW did not return; Windows is showing an error box");
        let marker = folder.path().join(format!("a b.{name}.ran"));
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut written = None;
        while written.is_none() && Instant::now() < deadline {
            written = std::fs::read_to_string(&marker)
                .ok()
                .filter(|text| text.ends_with('\n'));
            std::thread::sleep(Duration::from_millis(50));
        }
        drop((any, typed));
        delete_tree(&format!(r"Software\Classes\SystemFileAssociations\.{name}"));
        assert!(matches!(result, Ok(Ok(()))), "{result:?}");
        assert_eq!(written.as_deref().map(str::trim), Some("every file"));
    }

    #[test]
    #[ignore = "registers a folder background verb for the current user and runs it through the Windows shell"]
    fn background_verb_runs_in_the_folder() {
        let name = unique("pp-test");
        let registered = RegisteredVerb(format!(
            r"Software\Classes\Directory\Background\shell\{name}"
        ));
        let key = create(HKEY_CURRENT_USER, &format!(r"{}\command", registered.0));
        set(key, "", r#"cmd /c cd > "%V\ran.txt""#);
        close(key);
        let folder = tempfile::Builder::new()
            .prefix("pp-verb-")
            .tempdir_in(std::env::temp_dir())
            .unwrap();
        let path = folder.path().to_str().unwrap().to_owned();
        // Windows shows a modal error box when the shell cannot run the verb;
        // waiting on another thread keeps that from hanging the test run.
        let (sender, receiver) = std::sync::mpsc::channel();
        let (target, id) = (path.clone(), format!("background|{name}"));
        std::thread::spawn(move || {
            let _ = sender.send(run(&target, VerbScope::Background, &id, None));
        });
        let result = receiver
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| "ShellExecuteExW did not return; Windows is showing an error box");
        let marker = folder.path().join("ran.txt");
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut written = None;
        while written.is_none() && Instant::now() < deadline {
            written = std::fs::read_to_string(&marker)
                .ok()
                .filter(|text| text.ends_with('\n'));
            std::thread::sleep(Duration::from_millis(50));
        }
        drop(registered);
        // The console may still hold the folder as its working directory for a moment.
        let cleanup = Instant::now() + Duration::from_secs(5);
        while std::fs::remove_dir_all(folder.path()).is_err() && Instant::now() < cleanup {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(matches!(result, Ok(Ok(()))), "{result:?}");
        assert_eq!(
            written.map(|text| text.trim().to_lowercase()),
            Some(path.to_lowercase())
        );
        assert!(!exists(&format!(
            r"Software\Classes\Directory\Background\shell\{name}"
        )));
    }
}
