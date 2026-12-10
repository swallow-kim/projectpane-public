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
