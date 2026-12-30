//! The installed programs the right-click menu can offer. The settings list
//! them, and the menu shows the items of those turned on.

use super::{
    extensions::{Extension, installed_extensions},
    static_verbs::{self, VERB_TYPE, VerbScope},
};
use crate::{
    domain::{InstalledPrograms, MenuProgram, StaticVerb},
    platform::programs,
};

/// The most programs listed.
pub const MAX_MENU_PROGRAMS: usize = 128;

/// The programs on this computer, those the app knows itself first, and the
/// commands registered for every file, folder and empty space.
pub fn installed() -> InstalledPrograms {
    let own = own(
        programs::powershell7().is_some(),
        programs::vscode().is_some(),
        programs::visual_studio().is_some(),
    );
    let mut items = static_verbs::registered(VerbScope::File { extension: "" });
    items.extend(static_verbs::registered(VerbScope::Folder));
    let space = static_verbs::registered(VerbScope::Background);
    collect(own, items, space, installed_extensions())
}

/// The programs the app starts itself, without those that were not found.
/// Windows PowerShell is a part of Windows.
fn own(powershell7: bool, vscode: bool, visual_studio: bool) -> Vec<MenuProgram> {
    [
        ("powershell7", "PowerShell 7", false, powershell7),
        ("powershell", "Windows PowerShell", false, true),
        ("vscode", "VS Code", true, vscode),
        ("visual_studio", "Visual Studio", true, visual_studio),
    ]
    .into_iter()
    .filter(|&(.., installed)| installed)
    .map(|(id, name, items, _)| MenuProgram {
        id: id.into(),
        name: name.into(),
        items,
        space: true,
    })
    .collect()
}

/// `own`, then by name one program for each command registered for files and
/// folders (`items`) or a folder's empty space (`space`) and for each product
/// with `extensions`, then the row for commands registered for one file type,
/// which are not looked up one by one. The commands themselves are `items` and
/// then `space`.
fn collect(
    own: Vec<MenuProgram>,
    items: Vec<StaticVerb>,
    space: Vec<StaticVerb>,
    extensions: Vec<Extension>,
) -> InstalledPrograms {
    let commands = items.iter().chain(&space).cloned().collect();
    let command = |verb: StaticVerb, items: bool| MenuProgram {
        id: verb.program,
        name: verb.label,
        items,
        space: !items,
    };
    let found = items
        .into_iter()
        .map(|verb| command(verb, true))
        .chain(space.into_iter().map(|verb| command(verb, false)))
        .chain(extensions.into_iter().map(|extension| MenuProgram {
            id: extension.program,
            name: extension.name,
            items: extension.file || extension.folder,
            space: extension.space,
        }));
    let mut registered: Vec<MenuProgram> = Vec::new();
    for program in found {
        match registered.iter_mut().find(|known| known.id == program.id) {
            Some(known) => {
                known.items |= program.items;
                known.space |= program.space;
            }
            None => registered.push(program),
        }
    }
    registered.sort_by_key(|program| program.name.to_lowercase());
    let mut programs = own;
    programs.extend(registered);
    programs.truncate(MAX_MENU_PROGRAMS - 1);
    programs.push(MenuProgram {
        id: VERB_TYPE.into(),
        name: "Commands for one file type".into(),
        items: true,
        space: false,
    });
    InstalledPrograms { programs, commands }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verb(scope: &str, name: &str, label: &str) -> StaticVerb {
        StaticVerb {
            id: format!("{scope}|{name}"),
            label: label.into(),
            program: format!("verb:{}", name.to_lowercase()),
        }
    }

    fn row(id: &str, name: &str, items: bool, space: bool) -> MenuProgram {
        MenuProgram {
            id: id.into(),
            name: name.into(),
            items,
            space,
        }
    }

    fn one_type() -> MenuProgram {
        row(VERB_TYPE, "Commands for one file type", true, false)
    }

    #[test]
    fn one_program_covers_both_places() {
        let items = [
            verb("folder", "git_shell", "Open Git Bash here"),
            verb("folder", "Everything", "Search Everything..."),
        ];
        let space = [
            verb("background", "git_shell", "Open Git Bash here"),
            verb("background", "git_gui", "Open Git GUI here"),
        ];
        let InstalledPrograms { programs, commands } = collect(
            vec![row("vscode", "VS Code", true, true)],
            items.to_vec(),
            space.to_vec(),
            Vec::new(),
        );
        // The menu draws the commands themselves without asking again.
        assert_eq!(commands, [items, space].concat());
        assert_eq!(
            programs,
            [
                row("vscode", "VS Code", true, true),
                row("verb:git_shell", "Open Git Bash here", true, true),
                row("verb:git_gui", "Open Git GUI here", false, true),
                row("verb:everything", "Search Everything...", true, false),
                one_type(),
            ]
        );
    }

    #[test]
    fn a_long_list_keeps_the_row_for_one_file_type() {
        let many = (0..200)
            .map(|index| verb("folder", &format!("v{index}"), &format!("V {index:03}")))
            .collect();
        let programs = collect(Vec::new(), many, Vec::new(), Vec::new()).programs;
        assert_eq!(programs.len(), MAX_MENU_PROGRAMS);
        assert_eq!(programs.last(), Some(&one_type()));
    }

    #[test]
    fn the_extensions_of_a_product_are_one_program_among_the_commands() {
        let extension = |class: &str, file, folder, space| Extension {
            program: "ext:alzip".into(),
            name: "ALZip".into(),
            class: class.into(),
            file,
            folder,
            space,
        };
        let programs = collect(
            Vec::new(),
            vec![verb("file", "tailscale", "Send with Tailscale")],
            vec![verb("background", "adb", "ADB here")],
            vec![
                extension("{1}", true, false, false),
                extension("{2}", false, false, true),
            ],
        )
        .programs;
        assert_eq!(
            programs,
            [
                row("verb:adb", "ADB here", false, true),
                row("ext:alzip", "ALZip", true, true),
                row("verb:tailscale", "Send with Tailscale", true, false),
                one_type(),
            ]
        );
    }

    #[test]
    fn windows_powershell_is_always_installed() {
        let powershell = || row("powershell", "Windows PowerShell", false, true);
        assert_eq!(own(false, false, false), [powershell()]);
        assert_eq!(
            own(true, true, true),
            [
                row("powershell7", "PowerShell 7", false, true),
                powershell(),
                row("vscode", "VS Code", true, true),
                row("visual_studio", "Visual Studio", true, true),
            ]
        );
    }
}
