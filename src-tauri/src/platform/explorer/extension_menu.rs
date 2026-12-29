//! The menu of one Shell extension, without the rest of Windows' menu: read as
//! plain items for the app's own menu, and one of its commands run. Both load
//! the extension's code, so they run in the helper process, on the `menu_host`
//! thread, which owns the OLE apartment.

use super::{
    Pidl, ShellSelection,
    context_menu::{
        FIRST_COMMAND, Forwarder, LAST_COMMAND, MenuPhase, Popup, invocation, invoke_chosen, wide,
    },
    extensions::class_id,
    menu_host::ChosenItem,
    native_error,
    shell_protocol::ExtensionTarget,
    static_verbs::tidy_label,
};
use crate::domain::{ExtensionItem, Fault, FaultCode};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, WPARAM},
        System::Com::{CLSCTX_INPROC_SERVER, CLSIDFromString, CoCreateInstance, IDataObject},
        UI::{
            Shell::{
                CMF_NORMAL, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, IContextMenu, IShellExtInit,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, Interface, PCWSTR, PWSTR},
};

/// How deep submenus are read, the menu itself included.
const MAX_LEVELS: usize = 3;
/// The most items read from one extension, in all of its submenus.
const MAX_ITEMS: usize = 64;
/// The most UTF-16 units read of a label.
const MAX_LABEL_UNITS: usize = 512;

/// What an extension is told it is asked about. Windows looks each path up,
/// which can take long on a network drive, so this is made before an extension
/// is named as the one the host waits for.
pub(super) enum Asked {
    Items(ShellSelection, IDataObject),
    Space(Pidl),
}

impl Asked {
    pub(super) fn new(target: &ExtensionTarget) -> Result<Self, Fault> {
        match target {
            ExtensionTarget::Items { paths } => {
                let selection = ShellSelection::new(paths)?;
                let data = selection.data_object()?;
                Ok(Self::Items(selection, data))
            }
            ExtensionTarget::Space { path } => Pidl::parse(path).map(Self::Space),
        }
    }
}

/// The items the extension `class` offers for `asked`. No command is run.
pub(super) fn read(asked: &Asked, class: &str) -> Result<Vec<ExtensionItem>, Fault> {
    read_menu(&load(asked, class)?)
}

/// Runs `item`, whose target is `asked`, over the app's window `parent`. The
/// extension is loaded anew, so the item is refused when its command is no
/// longer called the same.
pub(super) fn run(
    item: &ChosenItem,
    asked: &Asked,
    parent: usize,
    phase: &impl Fn(MenuPhase),
) -> Result<bool, Fault> {
    let parent = HWND(parent as *mut _);
    // SAFETY: only asks whether the handle names a window.
    if !unsafe { IsWindow(Some(parent)) }.as_bool() {
        return Err(Fault::new(FaultCode::InvalidState));
    }
    let menu = load(asked, &item.class)?;
    // Explorer starts a background command in the open folder.
    let directory = match &item.target {
        ExtensionTarget::Items { .. } => None,
        ExtensionTarget::Space { path } => Some(path.as_str()),
    };
    // The app let this process take the foreground; pass that on to the
    // program the command starts, so its window is not left behind the app.
    // SAFETY: takes no memory of ours.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    run_item(&menu, item.command, &item.label, parent, directory, phase)
}

/// The extension `class`, told what it is asked about.
fn load(asked: &Asked, class: &str) -> Result<IContextMenu, Fault> {
    let class = class_id(class).ok_or_else(|| Fault::new(FaultCode::InvalidRequest))?;
    // SAFETY: the class id is a NUL-terminated string that outlives the call.
    let class = unsafe { CLSIDFromString(&HSTRING::from(class)) }.map_err(native_error)?;
    // SAFETY: this thread owns an OLE apartment, and the class id outlives the call.
    let extension: IShellExtInit =
        unsafe { CoCreateInstance(&class, None, CLSCTX_INPROC_SERVER) }.map_err(native_error)?;
    match asked {
        // SAFETY: the folder's PIDL and the data object outlive the call.
        Asked::Items(selection, data) => unsafe {
            extension.Initialize(Some(selection.parent.0), data, None)
        },
        // SAFETY: the folder's PIDL outlives the call; there are no items.
        Asked::Space(folder) => unsafe {
            extension.Initialize(Some(folder.0), None::<&IDataObject>, None)
        },
    }
    .map_err(native_error)?;
    extension.cast().map_err(native_error)
}

/// Lets the extension fill an empty menu, which is never shown.
fn fill(menu: &IContextMenu) -> Result<(Popup, Vec<ExtensionItem>), Fault> {
    // SAFETY: the new menu is owned by the guard.
    let popup = Popup(unsafe { CreatePopupMenu() }.map_err(native_error)?);
    // SAFETY: the menu is alive and empty.
    unsafe { menu.QueryContextMenu(popup.0, 0, FIRST_COMMAND, LAST_COMMAND, CMF_NORMAL) }
        .ok()
        .map_err(native_error)?;
    let mut left = MAX_ITEMS;
    let items = items(popup.0, &Forwarder::new(menu), MAX_LEVELS, &mut left);
    Ok((popup, items))
}

fn read_menu(menu: &IContextMenu) -> Result<Vec<ExtensionItem>, Fault> {
    fill(menu).map(|(_popup, items)| items)
}

/// The items of `menu` that have a text and something to do: at most `left` of
/// them, in `levels` levels.
fn items(
    menu: HMENU,
    extension: &Forwarder,
    levels: usize,
    left: &mut usize,
) -> Vec<ExtensionItem> {
    let mut found = Vec::new();
    // SAFETY: the menu is alive; a failure gives a negative count.
    let count = unsafe { GetMenuItemCount(Some(menu)) };
    for position in 0..u32::try_from(count).unwrap_or(0) {
        if *left == 0 {
            break;
        }
        let Some((info, label)) = entry(menu, position) else {
            continue;
        };
        let submenu = info.hSubMenu;
        let command = (FIRST_COMMAND..=LAST_COMMAND)
            .contains(&info.wID)
            .then_some(info.wID)
            .filter(|_| submenu.is_invalid());
        if command.is_none() && (submenu.is_invalid() || levels == 1) {
            continue;
        }
        *left -= 1;
        let mut children = Vec::new();
        if command.is_none() {
            // Windows says so when a submenu opens; many are filled only then.
            extension.send(
                WM_INITMENUPOPUP,
                WPARAM(submenu.0 as usize),
                LPARAM(position as isize),
            );
            children = items(submenu, extension, levels - 1, left);
            if children.is_empty() {
                continue;
            }
        }
        found.push(ExtensionItem {
            label,
            command,
            // Either of the two bits: greyed or disabled.
            disabled: (info.fState.0 & MFS_DISABLED.0) != 0,
            children,
        });
    }
    found
}

/// The item at `position` and its label; none for a separator and an item
/// without a text, such as one the extension draws itself.
fn entry(menu: HMENU, position: u32) -> Option<(MENUITEMINFOW, String)> {
    let mut text = [0u16; MAX_LABEL_UNITS];
    let mut info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_STRING | MIIM_SUBMENU,
        dwTypeData: PWSTR(text.as_mut_ptr()),
        cch: text.len() as u32,
        ..Default::default()
    };
    // SAFETY: the menu is alive, and `cch` is the size of the text buffer,
    // which outlives the call.
    unsafe { GetMenuItemInfoW(menu, position, true, &mut info) }.ok()?;
    // The buffer is gone once this returns.
    info.dwTypeData = PWSTR::null();
    if info.fType.contains(MFT_SEPARATOR) {
        return None;
    }
    let end = text.iter().position(|&unit| unit == 0)?;
    let text = String::from_utf16_lossy(&text[..end]);
    // A shortcut follows a tab.
    let label = tidy_label(text.split('\t').next()?)?;
    Some((info, label))
}

fn find(items: &[ExtensionItem], command: u32) -> Option<&ExtensionItem> {
    items.iter().find_map(|item| {
        if item.command == Some(command) {
            Some(item)
        } else {
            find(&item.children, command)
        }
    })
}

fn run_item(
    menu: &IContextMenu,
    command: u32,
    label: &str,
    parent: HWND,
    directory: Option<&str>,
    phase: &impl Fn(MenuPhase),
) -> Result<bool, Fault> {
    let (_popup, items) = fill(menu)?;
    if !find(&items, command).is_some_and(|item| item.label == label && !item.disabled) {
        return Err(Fault::new(FaultCode::InvalidRequest));
    }
    let mut point = POINT::default();
    // SAFETY: `point` outlives the call; it stays zero when this fails.
    let _ = unsafe { GetCursorPos(&mut point) };
    let directory = directory.map(wide);
    let directory = directory
        .as_ref()
        .map_or(PCWSTR::null(), |path| PCWSTR(path.as_ptr()));
    // `fill` keeps every number within the 16 bits an offset has.
    let info = invocation(parent, point, (command - FIRST_COMMAND) as u16, directory);
    invoke_chosen(phase, || {
        // SAFETY: `info` and the folder it names outlive the call, and `menu`
        // gave this offset just now.
        unsafe {
            menu.InvokeCommand(
                (&info as *const CMINVOKECOMMANDINFOEX).cast::<CMINVOKECOMMANDINFO>(),
            )
        }
        .map_err(native_error)
    })
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            OleApartment,
            extensions::{Extension, installed_extensions},
        },
        *,
    };
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };
    use windows::{
        Win32::{
            Foundation::{E_NOTIMPL, LPARAM, WPARAM},
            UI::Shell::{
                CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, IContextMenu_Impl, IContextMenu2,
                IContextMenu2_Impl,
            },
        },
        core::{HRESULT, HSTRING, PCWSTR, PSTR, implement},
    };

    /// What one line of a fake menu holds.
    #[derive(Clone)]
    enum Line {
        Command(u32, String),
        Disabled(u32, String),
        Separator,
        Submenu(String, Vec<Line>),
        /// A submenu that gets its lines when it is opened.
        Late(String, Vec<Line>),
    }

    fn command(offset: u32, label: &str) -> Line {
        Line::Command(offset, label.into())
    }

    /// Appends `lines` to `menu`; a command's number is `first` and its offset.
    fn append(menu: HMENU, lines: &[Line], first: u32, late: &RefCell<Vec<(isize, Vec<Line>)>>) {
        let add = |flags, id: usize, text: &str| {
            // SAFETY: the menu is live, and the text outlives the call.
            unsafe { AppendMenuW(menu, flags, id, &HSTRING::from(text)) }.unwrap();
        };
        for line in lines {
            match line {
                Line::Command(offset, text) => add(MF_STRING, (first + offset) as usize, text),
                Line::Disabled(offset, text) => {
                    add(MF_STRING | MF_GRAYED, (first + offset) as usize, text);
                }
                // SAFETY: the menu is live and a separator has no text.
                Line::Separator => {
                    unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) }.unwrap();
                }
                Line::Submenu(text, children) | Line::Late(text, children) => {
                    // SAFETY: the new menu is owned by `menu` once it is added.
                    let submenu = unsafe { CreatePopupMenu() }.unwrap();
                    if matches!(line, Line::Late(..)) {
                        late.borrow_mut()
                            .push((submenu.0 as isize, children.clone()));
                    } else {
                        append(submenu, children, first, late);
                    }
                    add(MF_POPUP, submenu.0 as usize, text);
                }
            }
        }
    }

    /// An extension that offers `lines` and records what it is asked to run.
    #[implement(IContextMenu2)]
    struct Fake {
        lines: Vec<Line>,
        first: Cell<u32>,
        late: RefCell<Vec<(isize, Vec<Line>)>>,
        invoked: Rc<RefCell<Vec<(usize, String)>>>,
    }

    impl IContextMenu_Impl for Fake_Impl {
        fn QueryContextMenu(&self, menu: HMENU, _: u32, first: u32, _: u32, _: u32) -> HRESULT {
            self.first.set(first);
            append(menu, &self.lines, first, &self.late);
            HRESULT(1)
        }
        fn InvokeCommand(&self, info: *const CMINVOKECOMMANDINFO) -> windows::core::Result<()> {
            // SAFETY: the caller passes the larger structure, as its size says.
            let info = unsafe { &*info.cast::<CMINVOKECOMMANDINFOEX>() };
            let directory = if info.lpDirectoryW.is_null() {
                String::new()
            } else {
                // SAFETY: a non-null folder is NUL-terminated.
                unsafe { info.lpDirectoryW.to_string() }.unwrap()
            };
            self.invoked
                .borrow_mut()
                .push((info.lpVerb.0 as usize, directory));
            Ok(())
        }
        fn GetCommandString(
            &self,
            _: usize,
            _: u32,
            _: *const u32,
            _: PSTR,
            _: u32,
        ) -> windows::core::Result<()> {
            Err(E_NOTIMPL.into())
        }
    }

    impl IContextMenu2_Impl for Fake_Impl {
        fn HandleMenuMsg(
            &self,
            message: u32,
            menu: WPARAM,
            _: LPARAM,
        ) -> windows::core::Result<()> {
            assert_eq!(message, WM_INITMENUPOPUP);
            let opened = menu.0 as isize;
            let lines = self
                .late
                .borrow()
                .iter()
                .find(|(submenu, _)| *submenu == opened)
                .map(|(_, lines)| lines.clone());
            if let Some(lines) = lines {
                append(
                    HMENU(opened as *mut _),
                    &lines,
                    self.first.get(),
                    &self.late,
                );
            }
            Ok(())
        }
    }

    type Invoked = Rc<RefCell<Vec<(usize, String)>>>;

    fn fake(lines: Vec<Line>) -> (IContextMenu, Invoked) {
        let invoked = Invoked::default();
        let menu: IContextMenu2 = Fake {
            lines,
            first: Cell::new(0),
            late: RefCell::default(),
            invoked: Rc::clone(&invoked),
        }
        .into();
        (menu.into(), invoked)
    }

    fn labels(items: &[ExtensionItem]) -> Vec<&str> {
        items.iter().map(|item| item.label.as_str()).collect()
    }

    #[test]
    fn labels_lose_access_keys_and_shortcuts() {
        let (menu, _) = fake(vec![
            command(0, "알집으로 압축하기(&L)"),
            command(1, "\"R&&D.zip\"으로 압축하기(&Q)..."),
            command(2, "&Compare\tCtrl+D"),
            Line::Disabled(3, "Paste (x)".into()),
        ]);
        let items = read_menu(&menu).unwrap();
        assert_eq!(
            labels(&items),
            [
                "알집으로 압축하기",
                "\"R&D.zip\"으로 압축하기...",
                "Compare",
                "Paste (x)"
            ]
        );
        let disabled: Vec<_> = items.iter().map(|item| item.disabled).collect();
        assert_eq!(disabled, [false, false, false, true]);
    }

    #[test]
    fn a_submenu_filled_on_open_is_read() {
        let (menu, _) = fake(vec![
            Line::Submenu("Now".into(), vec![command(0, "one")]),
            Line::Late("Later".into(), vec![command(1, "two"), command(2, "three")]),
            Line::Submenu("Empty".into(), vec![]),
        ]);
        let items = read_menu(&menu).unwrap();
        assert_eq!(labels(&items), ["Now", "Later"]);
        assert_eq!(labels(&items[0].children), ["one"]);
        assert_eq!(labels(&items[1].children), ["two", "three"]);
        assert_eq!(items[1].command, None);
        assert!(items[1].children[0].command.is_some());
    }

    #[test]
    fn separators_and_textless_items_are_left_out() {
        let (menu, _) = fake(vec![
            Line::Separator,
            command(0, "Zip"),
            command(1, ""),
            command(2, " &"),
            Line::Separator,
        ]);
        assert_eq!(labels(&read_menu(&menu).unwrap()), ["Zip"]);
    }

    #[test]
    fn a_menu_is_read_to_three_levels_and_64_items() {
        let nested = |inner| Line::Submenu("more".into(), vec![command(1, "here"), inner]);
        let deep = nested(nested(nested(command(2, "too deep"))));
        let items = read_menu(&fake(vec![deep]).0).unwrap();
        let second = &items[0].children[1];
        assert_eq!(labels(&second.children), ["here"]);

        let many = |from: u32| {
            (from..from + 50)
                .map(|at| command(at, "x"))
                .collect::<Vec<_>>()
        };
        let mut lines = many(0);
        lines.push(Line::Submenu("more".into(), many(50)));
        let items = read_menu(&fake(lines).0).unwrap();
        assert_eq!(items.len(), 51);
        assert_eq!(items[50].children.len(), 13);
    }

    #[test]
    fn a_chosen_item_runs_in_the_open_folder() {
        let lines = vec![
            command(0, "one"),
            Line::Late("Later".into(), vec![command(7, "&two")]),
        ];
        let (menu, _) = fake(lines.clone());
        let number = read_menu(&menu).unwrap()[1].children[0].command.unwrap();
        // The extension is loaded anew to run the item.
        let (menu, invoked) = fake(lines);
        let phases = RefCell::new(Vec::new());
        let phase = |seen| phases.borrow_mut().push(seen);
        let ran = run_item(&menu, number, "two", HWND::default(), Some(r"C:\t"), &phase);
        assert_eq!(ran, Ok(true));
        assert_eq!(*invoked.borrow(), [(7, r"C:\t".to_owned())]);
        assert_eq!(*phases.borrow(), [MenuPhase::Invoking]);
    }

    #[test]
    fn run_refuses_an_item_whose_label_changed() {
        let refused = |lines: Vec<Line>, number: u32| {
            let (menu, invoked) = fake(lines);
            let ran = run_item(&menu, number, "Zip", HWND::default(), None, &|_| {
                panic!("nothing may run")
            });
            assert_eq!(ran, Err(Fault::new(FaultCode::InvalidRequest)));
            assert!(invoked.borrow().is_empty());
        };
        let number = read_menu(&fake(vec![command(3, "Zip")]).0).unwrap()[0]
            .command
            .unwrap();
        refused(vec![command(3, "Delete")], number);
        refused(vec![command(2, "Zip")], number);
        refused(vec![Line::Disabled(3, "Zip".into())], number);
        refused(vec![], number);
    }

    /// "Open with" is a part of Windows whose submenu is filled when it opens.
    #[test]
    #[ignore = "loads a Shell extension of Windows"]
    fn the_open_with_menu_of_windows_is_read() {
        std::thread::spawn(|| {
            let _ole = OleApartment::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let file = root.path().join("한글.txt");
            std::fs::write(&file, b"owned fixture").unwrap();
            let target = ExtensionTarget::Items {
                paths: vec![file.to_str().unwrap().to_owned()],
            };
            let items = read(
                &Asked::new(&target).unwrap(),
                "{09799AFB-AD67-11D1-ABCD-00C04FC30936}",
            )
            .unwrap();
            println!("{items:#?}");
            assert_eq!(items.len(), 1);
            assert!(!items[0].children.is_empty());
        })
        .join()
        .unwrap();
    }

    type Offered = fn(&Extension) -> bool;

    /// Prints what the extensions of this computer offer; no command is run.
    #[test]
    #[ignore = "loads the Shell extensions installed on this computer"]
    fn show_the_items_of_installed_extensions() {
        std::thread::spawn(|| {
            let _ole = OleApartment::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let path = |name: &str| root.path().join(name).to_str().unwrap().to_owned();
            for name in ["one.txt", "two.txt"] {
                std::fs::write(path(name), b"owned fixture").unwrap();
            }
            std::fs::create_dir(path("folder")).unwrap();
            let items = |names: &[&str]| ExtensionTarget::Items {
                paths: names.iter().map(|name| path(name)).collect(),
            };
            let file = |one: &Extension| one.file;
            let folder = |one: &Extension| one.folder;
            let space = |one: &Extension| one.space;
            let cases: [(&str, ExtensionTarget, Offered); 4] = [
                ("one file", items(&["one.txt"]), file),
                ("two files", items(&["one.txt", "two.txt"]), file),
                ("folder", items(&["folder"]), folder),
                (
                    "space",
                    ExtensionTarget::Space {
                        path: path("folder"),
                    },
                    space,
                ),
            ];
            for (about, target, offered) in cases {
                for extension in installed_extensions().into_iter().filter(offered) {
                    let started = std::time::Instant::now();
                    let read = read(&Asked::new(&target).unwrap(), &extension.class);
                    let took = started.elapsed().as_millis();
                    println!("{about}, {}, {took} ms: {read:?}", extension.name);
                }
            }
        })
        .join()
        .unwrap();
    }

    #[test]
    fn a_class_that_is_not_registered_has_no_menu() {
        std::thread::spawn(|| {
            let _ole = OleApartment::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let target = ExtensionTarget::Space {
                path: root.path().to_str().unwrap().to_owned(),
            };
            for class in ["{AAAAAAAA-0000-0000-0000-000000000009}", "txtfile", ""] {
                assert!(
                    read(&Asked::new(&target).unwrap(), class).is_err(),
                    "{class}"
                );
            }
        })
        .join()
        .unwrap();
    }
}
