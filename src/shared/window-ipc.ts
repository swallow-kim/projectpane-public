import { invoke } from '@tauri-apps/api/core';
import { z } from 'zod';
import { readPreference, subscribePreferences, type Preferences } from './preferences';

// The native window around the page: its title, its title bar theme, and the release it runs.
// None of these is needed for the page to work, so every failure is ignored by its caller.

const releaseInfoSchema = z.object({
  version: z.string().regex(/^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/).max(64),
  releaseDate: z.string().regex(/^\d{4}-\d{2}-\d{2}$/).nullable(),
}).readonly();
export type ReleaseInfo = z.infer<typeof releaseInfoSchema>;

/** The running version and its release date; null where the command is unavailable or its answer is not understood. */
export async function releaseInfo(): Promise<ReleaseInfo | null> {
  try {
    const parsed = releaseInfoSchema.safeParse(await invoke<unknown>('release_info'));
    return parsed.success ? { version: parsed.data.version, releaseDate: parsed.data.releaseDate } : null;
  } catch { return null; }
}

/** "2.0.0 · 2026-12-10", or the version alone for a build without a release date. */
export function releaseText(info: ReleaseInfo): string {
  return info.releaseDate ? `${info.version} · ${info.releaseDate}` : info.version;
}

/** Names the open project in the native title bar; null shows the app name alone. */
export async function setWindowProject(name: string | null): Promise<void> {
  try { await invoke<unknown>('set_window_project', { name }); }
  catch { /* The title keeps its last text. */ }
}

export async function setWindowTheme(theme: Preferences['theme']): Promise<void> {
  try { await invoke<unknown>('set_window_theme', { theme }); }
  catch { /* The title bar keeps following Windows. */ }
}

/** Keeps the native title bar in step with the Settings theme choice. Returns the function that stops following. */
export function bindWindowTheme(apply: (theme: Preferences['theme']) => unknown = setWindowTheme): () => void {
  let current = readPreference('theme');
  void apply(current);
  return subscribePreferences(() => {
    const next = readPreference('theme');
    if (next === current) return;
    current = next;
    void apply(next);
  });
}

// The custom title bar. The window has no native title bar (decorations: false), so the page
// draws the window buttons and asks the window plugin to minimize, maximize, restore and close.
// Close goes through the same close request as Alt+F4, so running jobs are still asked about.

const MAIN = { label: 'main' } as const;

export async function minimizeWindow(): Promise<void> {
  try { await invoke<unknown>('plugin:window|minimize', MAIN); } catch { /* The window stays as it is. */ }
}

/** Maximizes the window, or restores it when it is maximized. */
export async function toggleMaximizeWindow(): Promise<void> {
  try { await invoke<unknown>('plugin:window|toggle_maximize', MAIN); } catch { /* The window stays as it is. */ }
}

/** Asks the window to close, as Alt+F4 does. */
export async function closeWindow(): Promise<void> {
  try { await invoke<unknown>('plugin:window|close', MAIN); } catch { /* The window stays open. */ }
}

/** Whether the window is maximized; null where that cannot be told. */
export async function windowMaximized(): Promise<boolean | null> {
  try { const answer = await invoke<unknown>('plugin:window|is_maximized', MAIN); return typeof answer === 'boolean' ? answer : null; }
  catch { return null; }
}

/** Opens the Windows window menu at the pointer, or at a point of the page (CSS pixels) for the keyboard. */
export async function showWindowMenu(at?: { readonly x: number; readonly y: number }): Promise<void> {
  try { await invoke<unknown>('show_window_menu', { at: at ? { x: Math.max(0, Math.round(at.x)), y: Math.max(0, Math.round(at.y)) } : null }); }
  catch { /* No menu opens. */ }
}

/** Starts moving the window with the pressed mouse button, as a press on a native title bar does. */
export async function startWindowDrag(): Promise<void> {
  try { await invoke<unknown>('plugin:window|start_dragging', MAIN); } catch { /* The window stays where it is. */ }
}
