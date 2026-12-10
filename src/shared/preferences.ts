import { useSyncExternalStore } from 'react';

export type Preferences = {
  /** Light or dark, or whichever Windows uses. */
  theme: 'system' | 'light' | 'dark';
  contextMenu: 'app' | 'windows';
  typing: 'filter' | 'jump';
  shellMenuPrebuild: boolean;
  incrementalWatch: boolean;
  diagnostics: boolean;
  shellMenuUsed: boolean;
  legacyPasteNoticeShown: boolean;
};

export const DEFAULT_PREFERENCES: Preferences = { theme: 'system', contextMenu: 'app', typing: 'filter', shellMenuPrebuild: false, incrementalWatch: false, diagnostics: false, shellMenuUsed: false, legacyPasteNoticeShown: false };

const accepts: { [K in keyof Preferences]: (value: unknown) => value is Preferences[K] } = {
  theme: (value): value is Preferences['theme'] => value === 'system' || value === 'light' || value === 'dark',
  contextMenu: (value): value is Preferences['contextMenu'] => value === 'app' || value === 'windows',
  typing: (value): value is Preferences['typing'] => value === 'filter' || value === 'jump',
  shellMenuPrebuild: (value): value is boolean => typeof value === 'boolean',
  incrementalWatch: (value): value is boolean => typeof value === 'boolean',
  diagnostics: (value): value is boolean => typeof value === 'boolean',
  shellMenuUsed: (value): value is boolean => typeof value === 'boolean',
  legacyPasteNoticeShown: (value): value is boolean => typeof value === 'boolean',
};

const storageKey = (key: keyof Preferences) => `projectpane.pref.${key}`;
const listeners = new Set<() => void>();

// Storage events only reach other windows, so writes notify this window here.
export function subscribePreferences(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

export function readPreference<K extends keyof Preferences>(key: K): Preferences[K] {
  try {
    const raw = globalThis.localStorage?.getItem(storageKey(key));
    if (raw === null || raw === undefined) return DEFAULT_PREFERENCES[key];
    const value: unknown = JSON.parse(raw);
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
