import { useSyncExternalStore } from 'react';
import type { InstalledPrograms, MenuProgram, StaticVerb } from '../../shared/contracts';
import { installedMenuPrograms } from '../../shared/ipc';
import { MAX_MENU_PROGRAM_CHOICES, type MenuPlace, type MenuProgramChoices } from '../../shared/preferences';

/** The start of the id of a program that builds its own menu items. */
export const EXTENSION_PROGRAM = 'ext:';
/** The id of the row for the commands registered for one file type only. */
export const TYPE_COMMANDS = 'verb-type';

/** What a program does until the user chooses: the terminal, the editors and Everything are shown. */
function shownByDefault(program: MenuProgram, installed: readonly MenuProgram[]): boolean {
  switch (program.id) {
    case 'powershell7':
    case 'vscode':
    case 'visual_studio': return true;
    // Windows PowerShell stands in only where PowerShell 7 is missing.
    case 'powershell': return !installed.some(other => other.id === 'powershell7');
    // Registered only when the user turned on Everything's own folder menu, under
    // the name its language gives it: every translation has "Everything" in it.
    default: return program.id.startsWith('verb:') && program.id.includes('everything');
  }
}

/** Whether the menu of `place` shows `program`. */
export function programEnabled(program: MenuProgram, place: MenuPlace, choices: MenuProgramChoices, installed: readonly MenuProgram[]): boolean {
  return program[place] && (choices[program.id]?.[place] ?? shownByDefault(program, installed));
}

/** `choices` with `place` of the program `id` turned on or off. */
export function chooseProgram(choices: MenuProgramChoices, id: string, place: MenuPlace, on: boolean): MenuProgramChoices {
  const others = Object.entries(choices).filter(([other]) => other !== id);
  return Object.fromEntries([...others, [id, { ...choices[id], [place]: on }] as const].slice(-MAX_MENU_PROGRAM_CHOICES));
}

/** `commands` are those registered for every file, for folders and for the empty space. */
type MenuProgramList = { readonly programs: readonly MenuProgram[] | null; readonly commands: readonly StaticVerb[]; readonly failed: boolean };
// Read after the app started and whenever the settings open, and shared by every pane.
let current: MenuProgramList = { programs: null, commands: [], failed: false };
let pending: Promise<InstalledPrograms> | null = null;
const listeners = new Set<() => void>();
const update = (next: MenuProgramList) => {
  current = next;
  for (const listener of [...listeners]) listener();
};

export const menuProgramList = (): MenuProgramList => current;
/** The installed programs, read first if they are not known or the last read failed; when that fails, those known before. */
export async function knownMenuPrograms(): Promise<readonly MenuProgram[]> {
  if (current.programs !== null && !current.failed) return current.programs;
  try { return (await refreshMenuPrograms()).programs; }
  catch (error) {
    if (current.programs !== null) return current.programs;
    throw error;
  }
}

export function subscribeMenuPrograms(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

/** Reads the installed programs again; requests made meanwhile share the answer. */
export function refreshMenuPrograms(): Promise<InstalledPrograms> {
  pending ??= installedMenuPrograms().then(installed => {
    update({ ...installed, failed: false });
    return installed;
  }, (error: unknown) => {
    update({ ...current, failed: true });
    throw error;
  }).finally(() => { pending = null; });
  return pending;
}

export function useMenuPrograms(): MenuProgramList {
  return useSyncExternalStore(subscribeMenuPrograms, menuProgramList, menuProgramList);
}
