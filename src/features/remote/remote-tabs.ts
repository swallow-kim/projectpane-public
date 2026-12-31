import { REMOTE_SERVERS } from '../../shared/features';
import { parseRemotePath } from '../../shared/remote-path';

// The tabs of a project that show a folder on a server. Kept here and not in
// the project file, so versions before 2.4 still read the file: such a tab is
// empty there and shows "This PC".

/** The path of each tab, by the tab's id. */
export type RemoteTabs = Readonly<Record<string, string>>;
/** The tabs as they were last, or as saved with the preset. The same tab can show another folder there. */
export type TabSource = 'session' | 'preset';

const storageKey = (projectId: string, source: TabSource) => `projectpane.${source === 'preset' ? 'remotePresetTabs' : 'remoteTabs'}.v1.${projectId}`;
/** What is stored for each key, as text, so that nothing is written as long as nothing changes. */
const known = new Map<string, string>();

export function loadRemoteTabs(projectId: string, source: TabSource = 'session'): RemoteTabs {
  if (!REMOTE_SERVERS) return {};
  try {
    const stored: unknown = JSON.parse(read(storageKey(projectId, source)) || '{}');
    if (typeof stored !== 'object' || stored === null || Array.isArray(stored)) return {};
    return Object.fromEntries(Object.entries(stored).filter((tab): tab is [string, string] => typeof tab[1] === 'string' && parseRemotePath(tab[1]) !== null));
  } catch { return {}; }
}

export function saveRemoteTabs(projectId: string, tabs: RemoteTabs, source: TabSource = 'session'): void {
  if (!REMOTE_SERVERS) return;
  const key = storageKey(projectId, source);
  const text = Object.keys(tabs).length ? JSON.stringify(tabs) : '';
  if (read(key) === text) return;
  known.set(key, text);
  try {
    if (text) globalThis.localStorage.setItem(key, text);
    else globalThis.localStorage.removeItem(key);
  } catch { /* The tabs are known for this run only. */ }
}

function read(key: string): string {
  let text = known.get(key);
  if (text === undefined) {
    try { text = globalThis.localStorage.getItem(key) ?? ''; } catch { text = ''; }
    known.set(key, text);
  }
  return text;
}

const SOURCES = ['session', 'preset'] as const;
/** A copy of a project opens with the tabs of the original, and keeps its preset. */
export function copyRemoteTabs(from: string, to: string): void {
  for (const source of SOURCES) saveRemoteTabs(to, loadRemoteTabs(from, source), source);
}
export function forgetRemoteTabs(projectId: string): void {
  for (const source of SOURCES) saveRemoteTabs(projectId, {}, source);
}
