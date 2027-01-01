import { useSyncExternalStore } from 'react';

/** Where a program joins the right-click menu: for files and folders, or a folder's empty space. */
export type MenuPlace = 'items' | 'space';
/** What the user turned on or off, by program id; a place left out keeps its default. */
export type MenuProgramChoices = Readonly<Record<string, Readonly<Partial<Record<MenuPlace, boolean>>>>>;
/** More programs than this are taken for a broken value. */
export const MAX_MENU_PROGRAM_CHOICES = 256;

export type Preferences = {
  /** Light or dark, or whichever Windows uses. */
  theme: 'system' | 'light' | 'dark';
  contextMenu: 'app' | 'windows';
  menuPrograms: MenuProgramChoices;
  typing: 'filter' | 'jump';
  /** Where a new name is typed: over the entry in the list, or in a dialog. */
  rename: 'list' | 'dialog';
  shellMenuPrebuild: boolean;
  incrementalWatch: boolean;
  diagnostics: boolean;
  shellMenuUsed: boolean;
  legacyPasteNoticeShown: boolean;
  /** Whether the last password for a server was to be stored. */
  saveLogins: boolean;
  /** What files on servers are edited with. `auto` is VS Code, or Notepad without it, and the program of Windows for what is no text. */
  remoteEditor: 'auto' | 'vscode' | 'notepad' | 'windows';
};

export const DEFAULT_PREFERENCES: Preferences = { theme: 'system', contextMenu: 'app', menuPrograms: {}, typing: 'filter', rename: 'list', shellMenuPrebuild: true, incrementalWatch: false, diagnostics: false, shellMenuUsed: false, legacyPasteNoticeShown: false, saveLogins: false, remoteEditor: 'auto' };

const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value);
const isMenuProgramChoice = (value: unknown) => isRecord(value) && Object.entries(value).every(([place, on]) => (place === 'items' || place === 'space') && typeof on === 'boolean');

const accepts: { [K in keyof Preferences]: (value: unknown) => value is Preferences[K] } = {
  theme: (value): value is Preferences['theme'] => value === 'system' || value === 'light' || value === 'dark',
  contextMenu: (value): value is Preferences['contextMenu'] => value === 'app' || value === 'windows',
  menuPrograms: (value): value is MenuProgramChoices => isRecord(value) && Object.keys(value).length <= MAX_MENU_PROGRAM_CHOICES && Object.values(value).every(isMenuProgramChoice),
  typing: (value): value is Preferences['typing'] => value === 'filter' || value === 'jump',
  rename: (value): value is Preferences['rename'] => value === 'list' || value === 'dialog',
  shellMenuPrebuild: (value): value is boolean => typeof value === 'boolean',
  incrementalWatch: (value): value is boolean => typeof value === 'boolean',
  diagnostics: (value): value is boolean => typeof value === 'boolean',
  shellMenuUsed: (value): value is boolean => typeof value === 'boolean',
  legacyPasteNoticeShown: (value): value is boolean => typeof value === 'boolean',
  saveLogins: (value): value is boolean => typeof value === 'boolean',
  remoteEditor: (value): value is Preferences['remoteEditor'] => value === 'auto' || value === 'vscode' || value === 'notepad' || value === 'windows',
};

const storageKey = (key: keyof Preferences) => `projectpane.pref.${key}`;
const listeners = new Set<() => void>();

// Storage events only reach other windows, so writes notify this window here.
export function subscribePreferences(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

// The last stored text of each key and what it stands for: the same text gives
// the same object, so a component that reads an object does not render forever.
const lastRead = new Map<keyof Preferences, { readonly raw: string; readonly value: unknown }>();

export function readPreference<K extends keyof Preferences>(key: K): Preferences[K] {
  try {
    const raw = globalThis.localStorage?.getItem(storageKey(key));
    if (raw === null || raw === undefined) return DEFAULT_PREFERENCES[key];
    const last = lastRead.get(key);
    const value: unknown = last?.raw === raw ? last.value : JSON.parse(raw);
    if (last?.raw !== raw) lastRead.set(key, { raw, value });
    return accepts[key](value) ? value : DEFAULT_PREFERENCES[key];
  } catch { return DEFAULT_PREFERENCES[key]; }
}

export function writePreference<K extends keyof Preferences>(key: K, value: Preferences[K]): boolean {
  try { globalThis.localStorage.setItem(storageKey(key), JSON.stringify(value)); } catch { return false; }
  for (const listener of [...listeners]) listener();
  return true;
}

export function usePreference<K extends keyof Preferences>(key: K): Preferences[K] {
  const read = () => readPreference(key);
  return useSyncExternalStore(subscribePreferences, read, read);
}
