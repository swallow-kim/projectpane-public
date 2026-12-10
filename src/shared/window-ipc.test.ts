import { afterEach, describe, expect, it, vi } from 'vitest';
import { writePreference } from './preferences';
import { bindWindowTheme, releaseText } from './window-ipc';

const values = new Map<string, string>();
vi.stubGlobal('localStorage', { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => { values.set(key, value); } });
afterEach(() => values.clear());

describe('the native window', () => {
  it('writes the version with its release date, or alone for a build without one', () => {
    expect(releaseText({ version: '2.0.0', releaseDate: '2026-12-10' })).toBe('2.0.0 · 2026-12-10');
    expect(releaseText({ version: '2.0.0', releaseDate: null })).toBe('2.0.0');
  });
  it('sets the title bar theme at once and again only when the theme setting changes', () => {
    const applied: string[] = [];
    const stop = bindWindowTheme(theme => { applied.push(theme); });
    expect(applied).toEqual(['system']);
    writePreference('theme', 'dark');
    writePreference('theme', 'dark');
    writePreference('theme', 'light');
    expect(applied).toEqual(['system', 'dark', 'light']);
    stop();
    writePreference('theme', 'system');
    expect(applied).toEqual(['system', 'dark', 'light']);
  });
});
