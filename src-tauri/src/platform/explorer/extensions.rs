//! Shell extensions that add their own items to Windows' right-click menu.
//!
//! Only the registry and the version information of the DLLs are read here. No
//! extension is loaded: that happens in the helper process.

use super::static_verbs::Key;
use crate::{
    domain::{Fault, FaultCode},
    platform::{activation::wide, programs},
};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
};

/// The start of the program id of an extension.
const PROGRAM_PREFIX: &str = "ext:";
/// The longest name kept, in characters.
const MAX_NAME_CHARS: usize = 200;
/// The classes extensions are registered for, and what each of them covers.
const OWNERS: [(&str, &[ItemKind]); 5] = [
    ("*", &[ItemKind::File]),
    ("AllFilesystemObjects", &[ItemKind::File, ItemKind::Folder]),
    ("Directory", &[ItemKind::Folder]),
    ("Folder", &[ItemKind::Folder]),
    (r"Directory\Background", &[ItemKind::Space]),
];
/// The key whose values name the classes Windows must not load.
const BLOCKED: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Shell Extensions\Blocked";
/// The DLL registered for every extension written in .NET.
const DOTNET_LOADER: &str = "mscoree.dll";

/// An extension registered for every file, every folder or the empty space of
/// a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extension {
    /// The `MenuProgram` whose setting shows or hides its items; the
    /// extensions of one product share it.
    pub program: String,
    pub name: String,
    /// `{CLSID}`, in upper case.
    pub class: String,
    pub file: bool,
    pub folder: bool,
    pub space: bool,
}

/// An extension to load for a program that is turned on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramClass {
    pub program: String,
    /// `{CLSID}`.
    pub class: String,
}

/// What was right-clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    File,
    Folder,
    Space,
}

/// The names a DLL gives in its version information.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct DllNames {
    product: Option<String>,
    description: Option<String>,
}

/// The extensions on this computer whose items the menu can show.
pub fn installed_extensions() -> Vec<Extension> {
    let blocked: Vec<Key> = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(|root| Key::open(root, BLOCKED))
        .collect();
    list(
        HKEY_CLASSES_ROOT,
        &|class| blocked.iter().any(|key| key.has_value(class)),
        &dll_names,
    )
}

/// The extensions registered under `root`, which stands for
/// `HKEY_CLASSES_ROOT`. `names` reads a DLL's names, or nothing when there is
/// no such file. Windows' own extensions and the `blocked` ones are left out.
fn list(
    root: HKEY,
    blocked: &dyn Fn(&str) -> bool,
    names: &dyn Fn(&Path) -> Option<DllNames>,
) -> Vec<Extension> {
    let mut extensions: Vec<Extension> = Vec::new();
    for (owner, places) in OWNERS {
        let Some(handlers) = Key::open(root, &format!(r"{owner}\shellex\ContextMenuHandlers"))
        else {
            continue;
        };
        for key in handlers.subkeys() {
            // Either the key's value or its name is the class.
            let value = Key::open(handlers.handle(), &key).and_then(|key| key.string(None));
            let Some(class) = value
                .as_deref()
                .and_then(class_id)
                .or_else(|| class_id(&key))
            else {
                continue;
            };
            let known = extensions.iter().position(|known| known.class == class);
            let index = match known {
                Some(index) => index,
                None => {
                    if blocked(&class) {
                        continue;
                    }
                    let Some(name) = name(root, &class, &key, names) else {
                        continue;
                    };
                    let program = format!("{PROGRAM_PREFIX}{}", name.to_lowercase());
                    // One product goes by the name found first.
                    let name = extensions
                        .iter()
                        .find(|one| one.program == program)
                        .map_or(name, |one| one.name.clone());
                    extensions.push(Extension {
                        program,
                        name,
                        class,
                        file: false,
                        folder: false,
                        space: false,
                    });
                    extensions.len() - 1
                }
            };
            for place in places {
                match place {
                    ItemKind::File => extensions[index].file = true,
                    ItemKind::Folder => extensions[index].folder = true,
                    ItemKind::Space => extensions[index].space = true,
                }
            }
        }
    }
    extensions
}

/// The name shown for the extension `class` registered as `key`: the first of
/// its product, its description, its class, the key and the DLL that is given.
/// None for a part of Windows and for a DLL that is not there.
fn name(
    root: HKEY,
    class: &str,
    key: &str,
    names: &dyn Fn(&Path) -> Option<DllNames>,
) -> Option<String> {
    let class_key = Key::open(root, &format!(r"CLSID\{class}"))?;
    let server = Key::open(class_key.handle(), "InprocServer32")?.expanded_string(None)?;
    let dll = dll_path(&server)?;
    let mut dll_names = names(&dll)?;
    let file = dll.file_name()?.to_string_lossy();
    if file.eq_ignore_ascii_case(DOTNET_LOADER) {
        // The runtime that loads the extension, not the extension.
        dll_names = DllNames::default();
    }
    if dll_names.product.as_deref().is_some_and(is_windows) {
        return None;
    }
    let key = class_id(key).is_none().then(|| key.to_owned());
    [
        dll_names.product,
        dll_names.description,
        class_key.string(None),
        key,
    ]
    .into_iter()
    .flatten()
    .find_map(|text| tidy(&text))
    .or_else(|| tidy(&file))
}

/// Windows' own product name, whose words change places between languages.
fn is_windows(product: &str) -> bool {
    product.contains("Microsoft®") && product.contains("Windows®")
}

/// `text` on one line, without blanks around it and not too long.
fn tidy(text: &str) -> Option<String> {
    let text: String = text
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.chars().take(MAX_NAME_CHARS).collect())
}

/// `text` as `{CLSID}` in upper case, if it is one.
pub(crate) fn class_id(text: &str) -> Option<String> {
    let text = text.trim();
    let digits = text.strip_prefix('{')?.strip_suffix('}')?;
    let groups: Vec<&str> = digits.split('-').collect();
    let valid = groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && digits
            .bytes()
            .all(|byte| byte == b'-' || byte.is_ascii_hexdigit());
    valid.then(|| text.to_ascii_uppercase())
}

/// The DLL a class names; one without a folder is in the system folder.
fn dll_path(server: &str) -> Option<PathBuf> {
    let path = PathBuf::from(server.trim().trim_matches('"'));
    if path.is_absolute() {
        return Some(path);
    }
    let bare = path.components().count() == 1 && path.file_name().is_some();
    bare.then(|| Some(programs::system_folder().ok()?.join(path)))?
}

/// The names in the version information of the file at `path`: all unknown
/// where it has none, and nothing where there is no such file.
fn dll_names(path: &Path) -> Option<DllNames> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    if !path.is_file() {
        return None;
    }
    let path = wide(path.as_os_str());
    // SAFETY: the path is NUL-terminated and the unused handle output may be null.
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), std::ptr::null_mut()) };
    if size == 0 {
        return Some(DllNames::default());
    }
    let mut information = vec![0u8; size as usize];
    // SAFETY: the path is NUL-terminated and the buffer holds the `size` bytes
    // passed with it.
    let read =
        unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, information.as_mut_ptr().cast()) };
    if read == 0 {
        return Some(DllNames::default());
    }
    // The value at `block` as UTF-16 units, or as pairs of them for the
    // translations.
    let query = |block: &str| -> Option<Vec<u16>> {
        let block = wide(OsStr::new(block));
        let mut value = std::ptr::null_mut();
        let mut length = 0u32;
        // SAFETY: the buffer was filled by GetFileVersionInfoW, the block name
        // is NUL-terminated and both outputs outlive the call.
        let found = unsafe {
            VerQueryValueW(
                information.as_ptr().cast(),
                block.as_ptr(),
                &mut value,
                &mut length,
            )
        };
        let start = (value as usize).checked_sub(information.as_ptr() as usize)?;
        // A text's length is in units, that of the translations in bytes; the
        // slice ends with the information in either case.
        let bytes = information.get(start..)?;
        (found != 0 && length > 0).then(|| {
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .take(length as usize)
                .map(|unit| u16::from_le_bytes(*unit))
                .collect()
        })
    };
    let mut languages: Vec<(u16, u16)> = query(r"\VarFileInfo\Translation")
        .and_then(|units| Some((*units.first()?, *units.get(1)?)))
        .into_iter()
        .collect();
    // English in Unicode or Windows' code page, where the list is missing or wrong.
    languages.extend([(0x0409, 0x04b0), (0x0409, 0x04e4), (0, 0x04b0)]);
    let text = |name: &str| {
        languages.iter().find_map(|(language, code_page)| {
            let units = query(&format!(
                r"\StringFileInfo\{language:04x}{code_page:04x}\{name}"
            ))?;
            let end = units
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(units.len());
            tidy(&String::from_utf16_lossy(&units[..end]))
        })
    };
    Some(DllNames {
        product: text("ProductName"),
        description: text("FileDescription"),
    })
}

/// The extensions of `programs` that offer items for `kind`. A program that has
/// no extension on this computer is refused.
pub fn classes(
    all: &[Extension],
    programs: &[String],
    kind: ItemKind,
) -> Result<Vec<ProgramClass>, Fault> {
    let mut found: Vec<ProgramClass> = Vec::new();
    for program in programs {
        let mut installed = false;
        for extension in all.iter().filter(|extension| extension.program == *program) {
            installed = true;
            let offered = match kind {
                ItemKind::File => extension.file,
                ItemKind::Folder => extension.folder,
                ItemKind::Space => extension.space,
            };
            if offered && !found.iter().any(|one| one.class == extension.class) {
                found.push(ProgramClass {
                    program: program.clone(),
                    class: extension.class.clone(),
                });
            }
        }
        if !installed {
            return Err(Fault::new(FaultCode::InvalidRequest));
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::{super::static_verbs::tests::TestRoot, *};

    const ZIP: &str = "{AAAAAAAA-0000-0000-0000-000000000001}";
    const ZIP_FOLDERS: &str = "{AAAAAAAA-0000-0000-0000-000000000002}";
    const OTHER: &str = "{AAAAAAAA-0000-0000-0000-000000000003}";
    const FILES: &str = r"*\shellex\ContextMenuHandlers";
    const ALL_ITEMS: &str = r"AllFilesystemObjects\shellex\ContextMenuHandlers";
    const FOLDERS: &str = r"Directory\shellex\ContextMenuHandlers";
    const FOLDER_CLASS: &str = r"Folder\shellex\ContextMenuHandlers";
    const SPACE: &str = r"Directory\Background\shellex\ContextMenuHandlers";

    /// Registers the class `clsid` with the DLL at `path`.
    fn class(root: &TestRoot, clsid: &str, name: &str, path: &str) {
        root.set(&format!(r"CLSID\{clsid}"), "", name);
        root.set(&format!(r"CLSID\{clsid}\InprocServer32"), "", path);
    }

    fn register(root: &TestRoot, handlers: &str, key: &str, value: &str) {
        root.set(&format!(r"{handlers}\{key}"), "", value);
    }

    fn product(name: &str) -> Option<DllNames> {
        Some(DllNames {
            product: Some(name.into()),
            description: None,
        })
    }

    fn extension(program: &str, name: &str, class: &str) -> Extension {
        Extension {
            program: program.into(),
            name: name.into(),
            class: class.into(),
            file: false,
            folder: false,
            space: false,
        }
    }

    #[test]
    fn an_extension_is_listed_once_with_every_place_it_is_registered_for() {
        let root = TestRoot::new();
        class(&root, ZIP, "Zip menu", r"C:\Zip\zip.dll");
        class(&root, OTHER, "Other menu", r"C:\Other\other.dll");
        register(&root, FILES, "Zip", ZIP);
        // The class is as often the key's name, and in any case.
        register(&root, SPACE, &ZIP.to_lowercase(), "Zip");
        register(&root, ALL_ITEMS, "Other", OTHER);
        register(&root, FOLDER_CLASS, "Other", OTHER);
        let names = |path: &Path| product(&path.file_stem().unwrap().to_string_lossy());
        assert_eq!(
            list(root.key, &|_| false, &names),
            [
                Extension {
                    file: true,
                    space: true,
                    ..extension("ext:zip", "zip", ZIP)
                },
                Extension {
                    file: true,
                    folder: true,
                    ..extension("ext:other", "other", OTHER)
                },
            ]
        );
    }

    #[test]
    fn windows_and_blocked_extensions_are_left_out() {
        let root = TestRoot::new();
        class(&root, ZIP, "Windows", r"C:\Windows\System32\shell32.dll");
        class(&root, ZIP_FOLDERS, "Blocked", r"C:\Zip\zip.dll");
        class(&root, OTHER, "Removed", r"C:\Gone\gone.dll");
        for (key, clsid) in [("a", ZIP), ("b", ZIP_FOLDERS), ("c", OTHER)] {
            register(&root, FILES, key, clsid);
        }
        register(&root, FILES, "not a class", "text");
        register(&root, FILES, "d", "{AAAAAAAA-0000-0000-0000-000000000004}");
        for windows in [
            "Microsoft® Windows® Operating System",
            // Windows in another language.
            "Betriebssystem Microsoft® Windows®",
        ] {
            let names = |path: &Path| match path.file_stem()?.to_str()? {
                "shell32" => product(windows),
                "zip" => product("Zip"),
                _ => None,
            };
            assert_eq!(list(root.key, &|class| class == ZIP_FOLDERS, &names), []);
        }
    }

    #[test]
    fn extensions_of_one_product_share_a_program() {
        let root = TestRoot::new();
        class(&root, ZIP, "Zip menu", r"C:\Zip\zip.dll");
        class(&root, ZIP_FOLDERS, "Zip folder menu", r"C:\Zip\folders.dll");
        register(&root, FILES, "Zip", ZIP);
        register(&root, FOLDERS, "Zip", ZIP_FOLDERS);
        let names = |path: &Path| {
            // The product is the same in any case.
            product(if path.ends_with("zip.dll") {
                "ALZip"
            } else {
                "ALZIP"
            })
        };
        let listed = list(root.key, &|_| false, &names);
        let programs: Vec<_> = listed
            .iter()
            .map(|one| (&*one.program, &*one.name))
            .collect();
        assert_eq!(programs, [("ext:alzip", "ALZip"), ("ext:alzip", "ALZip")]);
    }

    #[test]
    fn a_name_falls_back_from_product_to_dll_file() {
        let name = |names: DllNames, class_name: &str, key: &str| {
            let root = TestRoot::new();
            class(&root, ZIP, class_name, r"C:\Zip\zip64.dll");
            register(&root, FILES, key, if key == ZIP { "" } else { ZIP });
            list(root.key, &|_| false, &|_| Some(names.clone()))[0]
                .name
                .clone()
        };
        let described = |product: Option<&str>, description: Option<&str>| DllNames {
            product: product.map(Into::into),
            description: description.map(Into::into),
        };
        assert_eq!(
            name(described(Some("Zip"), Some("Menu")), "Class", "Key"),
            "Zip"
        );
        assert_eq!(
            name(described(Some("  "), Some("Menu")), "Class", "Key"),
            "Menu"
        );
        assert_eq!(name(described(None, None), "Class", "Key"), "Class");
        assert_eq!(name(described(None, None), "", "Key"), "Key");
        assert_eq!(name(described(None, None), "", ZIP), "zip64.dll");
    }

    #[test]
    fn a_dotnet_extension_is_not_named_after_the_runtime() {
        let root = TestRoot::new();
        class(&root, ZIP, "Zip menu", "mscoree.dll");
        register(&root, FILES, "Zip", ZIP);
        let listed = list(root.key, &|_| false, &|_| {
            product("Microsoft® .NET Framework")
        });
        assert_eq!(listed[0].name, "Zip menu");
    }

    #[test]
    fn a_program_that_is_not_installed_is_refused() {
        let zip = Extension {
            file: true,
            ..extension("ext:zip", "Zip", ZIP)
        };
        let folders = Extension {
            folder: true,
            space: true,
            ..extension("ext:zip", "Zip", ZIP_FOLDERS)
        };
        let other = Extension {
            file: true,
            ..extension("ext:other", "Other", OTHER)
        };
        let all = [zip, folders, other];
        let chosen = |programs: &[&str], kind| {
            let programs: Vec<String> = programs.iter().map(|&id| id.to_owned()).collect();
            classes(&all, &programs, kind).map(|found| {
                found
                    .into_iter()
                    .map(|one| (one.program, one.class))
                    .collect::<Vec<_>>()
            })
        };
        let zip = |class: &str| ("ext:zip".to_owned(), class.to_owned());
        assert_eq!(chosen(&["ext:zip"], ItemKind::File), Ok(vec![zip(ZIP)]));
        assert_eq!(
            chosen(&["ext:zip"], ItemKind::Folder),
            Ok(vec![zip(ZIP_FOLDERS)])
        );
        assert_eq!(chosen(&["ext:other"], ItemKind::Space), Ok(vec![]));
        for refused in ["ext:gone", "vscode", ZIP, ""] {
            assert_eq!(
                chosen(&["ext:zip", refused], ItemKind::File),
                Err(Fault::new(FaultCode::InvalidRequest)),
                "{refused}"
            );
        }
    }

    /// Prints what the settings list on this computer; reads only.
    #[test]
    #[ignore = "prints this computer's extensions"]
    fn show_installed_extensions() {
        let started = std::time::Instant::now();
        let all = installed_extensions();
        println!("{} ms", started.elapsed().as_millis());
        for one in all {
            println!("{one:?}");
        }
    }

    #[test]
    fn a_dll_of_windows_gives_its_names() {
        let shell = programs::system_folder().unwrap().join("shell32.dll");
        let names = dll_names(&shell).unwrap();
        assert!(names.product.unwrap().contains("Windows®"));
        assert!(names.description.is_some());
        assert_eq!(dll_names(Path::new(r"C:\no such folder\none.dll")), None);
    }
}
