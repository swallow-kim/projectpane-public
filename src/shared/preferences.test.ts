import { createElement } from 'react';
import { renderToString } from 'react-dom/server';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_PREFERENCES, readPreference, subscribePreferences, usePreference, writePreference } from './preferences';

const store = new Map<string, string>();
beforeEach(() => {
  store.clear();
  vi.stubGlobal('localStorage', { getItem: (key: string) => store.get(key) ?? null, setItem: (key: string, value: string) => { store.set(key, value); } });
});
afterEach(() => vi.unstubAllGlobals());

describe('preferences', () => {
  it('returns the defaults when nothing is stored', () => {
    for (const key of Object.keys(DEFAULT_PREFERENCES) as (keyof typeof DEFAULT_PREFERENCES)[]) expect(readPreference(key)).toBe(DEFAULT_PREFERENCES[key]);
  });
  it('writes JSON under the pref key and reads it back', () => {
    expect(writePreference('contextMenu', 'windows')).toBe(true);
    expect(store.get('projectpane.pref.contextMenu')).toBe('"windows"');
    expect(readPreference('contextMenu')).toBe('windows');
    writePreference('diagnostics', true);
    expect(readPreference('diagnostics')).toBe(true);
  });
  it('falls back to the default for a stored value of the wrong shape', () => {
    store.set('projectpane.pref.diagnostics', 'x');
    store.set('projectpane.pref.typing', '"other"');
    store.set('projectpane.pref.shellMenuUsed', '"true"');
    store.set('projectpane.pref.saveLogins', '1');
    // Only chosen for one file at a time.
    store.set('projectpane.pref.remoteEditor', '"open_with"');
    expect(readPreference('remoteEditor')).toBe('auto');
    expect(readPreference('diagnostics')).toBe(false);
    expect(readPreference('typing')).toBe('filter');
    expect(readPreference('shellMenuUsed')).toBe(false);
    expect(readPreference('saveLogins')).toBe(false);
  });
  it('reads the same menu program choices as the same object, and a broken value as none', () => {
    writePreference('menuPrograms', { vscode: { items: false }, 'verb:git_shell': { space: true } });
    expect(readPreference('menuPrograms')).toEqual({ vscode: { items: false }, 'verb:git_shell': { space: true } });
    expect(readPreference('menuPrograms')).toBe(readPreference('menuPrograms'));
    const many = Object.fromEntries(Array.from({ length: 257 }, (_, index) => [`verb:${index}`, { items: true }]));
    for (const broken of ['[]', '"vscode"', 'null', '{"vscode":true}', '{"vscode":[]}', '{"vscode":{"items":"no"}}', '{"vscode":{"other":true}}', '{', JSON.stringify(many)]) {
      store.set('projectpane.pref.menuPrograms', broken);
      expect(readPreference('menuPrograms')).toBe(DEFAULT_PREFERENCES.menuPrograms);
    }
    expect(DEFAULT_PREFERENCES.menuPrograms).toEqual({});
  });
  it('reports false when storage throws', () => {
    vi.stubGlobal('localStorage', { getItem: () => { throw new Error('unavailable'); }, setItem: () => { throw new Error('unavailable'); } });
    expect(writePreference('diagnostics', true)).toBe(false);
    expect(readPreference('diagnostics')).toBe(false);
  });
  // No DOM environment is available, so the re-render is checked at its two
  // seams: the subscription useSyncExternalStore relies on, and a render that
  // reads the stored value after the write.
  it('notifies subscribers in the same window so usePreference re-renders', () => {
    const Probe = () => createElement('span', null, String(usePreference('diagnostics')));
    const listener = vi.fn();
    const unsubscribe = subscribePreferences(listener);
    expect(renderToString(createElement(Probe))).toContain('false');
    writePreference('diagnostics', true);
    expect(listener).toHaveBeenCalledTimes(1);
    expect(renderToString(createElement(Probe))).toContain('true');
    unsubscribe();
    writePreference('diagnostics', false);
    expect(listener).toHaveBeenCalledTimes(1);
  });
  it('does not notify when the write failed', () => {
    const listener = vi.fn();
    const unsubscribe = subscribePreferences(listener);
    vi.stubGlobal('localStorage', { getItem: () => null, setItem: () => { throw new Error('full'); } });
    writePreference('diagnostics', true);
    expect(listener).not.toHaveBeenCalled();
    unsubscribe();
  });
});

describe('incremental watch preference', () => {
  it('incremental watch defaults off and accepts only booleans', () => {
    expect(DEFAULT_PREFERENCES.incrementalWatch).toBe(false);
    store.set('projectpane.pref.incrementalWatch', '"yes"');
    expect(readPreference('incrementalWatch')).toBe(false);
    store.set('projectpane.pref.incrementalWatch', 'true');
    expect(readPreference('incrementalWatch')).toBe(true);
  });
});
