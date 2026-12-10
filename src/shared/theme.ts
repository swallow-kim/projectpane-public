import { readPreference, subscribePreferences, type Preferences } from './preferences';
import { PROJECT_COLORS, type ProjectColor } from './projects';

export type Theme = 'light' | 'dark';

export function resolveTheme(preference: Preferences['theme'], systemDark: boolean): Theme {
  return preference === 'system' ? (systemDark ? 'dark' : 'light') : preference;
}

/**
 * Keeps `data-theme` on the document in step with the setting and, for
 * "system", with the Windows light or dark mode. The style sheets read only
 * that attribute. Returns the function that stops following.
 */
export function bindTheme(root: HTMLElement = document.documentElement): () => void {
  const system = window.matchMedia('(prefers-color-scheme: dark)');
  const apply = () => { root.dataset.theme = resolveTheme(readPreference('theme'), system.matches); };
  apply();
  const unsubscribe = subscribePreferences(apply);
  system.addEventListener('change', apply);
  return () => { unsubscribe(); system.removeEventListener('change', apply); };
}

/** The accent set of the window: a project color, or the Windows accent color for none. */
export function accentName(color: string | null | undefined): ProjectColor | 'windows' {
  return PROJECT_COLORS.includes(color as ProjectColor) ? color as ProjectColor : 'windows';
}

export function applyAccent(color: string | null | undefined, root: HTMLElement = document.documentElement): void {
  root.dataset.accent = accentName(color);
}
