//! The installed programs the right-click menu can offer. The settings list
//! them, and the menu shows the items of those turned on.

use super::static_verbs::{self, VERB_TYPE, VerbScope};
use crate::{
    domain::{MenuProgram, StaticVerb},
    platform::programs,
};

/// The most programs listed.
pub const MAX_MENU_PROGRAMS: usize = 128;

/// The programs on this computer, those the app knows itself first.
pub fn installed() -> Vec<MenuProgram> {
    let own = own(
        programs::powershell7().is_some(),
        programs::vscode().is_some(),
        programs::visual_studio().is_some(),
    );
    let mut items = static_verbs::registered(VerbScope::File { extension: "" });
    items.extend(static_verbs::registered(VerbScope::Folder));
    collect(own, items, static_verbs::registered(VerbScope::Background))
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

/// `own`, then one program for each command registered for files and folders
/// (`items`) or a folder's empty space (`space`), by name, then the row for
/// commands registered for one file type, which are not looked up one by one.
fn collect(
    own: Vec<MenuProgram>,
    items: Vec<StaticVerb>,
    space: Vec<StaticVerb>,
) -> Vec<MenuProgram> {
    let mut commands: Vec<MenuProgram> = Vec::new();
    let places = items
        .into_iter()
        .map(|verb| (verb, true))
        .chain(space.into_iter().map(|verb| (verb, false)));
    for (verb, for_items) in places {
        let index = commands
            .iter()
            .position(|program| program.id == verb.program)
            .unwrap_or_else(|| {
                commands.push(MenuProgram {
                    id: verb.program,
                    name: verb.label,
                    items: false,
                    space: false,
                });
                commands.len() - 1
            });
        commands[index].items |= for_items;
        commands[index].space |= !for_items;
    }
    commands.sort_by_key(|program| program.name.to_lowercase());
    let mut programs = own;
    programs.extend(commands);
    programs.truncate(MAX_MENU_PROGRAMS - 1);
    programs.push(MenuProgram {
        id: VERB_TYPE.into(),
        name: "Commands for one file type".into(),
        items: true,
        space: false,
    });
    programs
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
        let programs = collect(
            vec![row("vscode", "VS Code", true, true)],
            vec![
                verb("folder", "git_shell", "Open Git Bash here"),
                verb("folder", "Everything", "Search Everything..."),
            ],
            vec![
                verb("background", "git_shell", "Open Git Bash here"),
                verb("background", "git_gui", "Open Git GUI here"),
            ],
        );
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
        let programs = collect(Vec::new(), many, Vec::new());
        assert_eq!(programs.len(), MAX_MENU_PROGRAMS);
        assert_eq!(programs.last(), Some(&one_type()));
    }

    #[test]
    fn windows_powershell_is_always_installed() {
        let powershell = row("powershell", "Windows PowerShell", false, true);
        assert_eq!(own(false, false, false), [powershell.clone()]);
        assert_eq!(
            own(true, true, true),
            [
                row("powershell7", "PowerShell 7", false, true),
                powershell,
                row("vscode", "VS Code", true, true),
                row("visual_studio", "Visual Studio", true, true),
            ]
        );
    }
}
