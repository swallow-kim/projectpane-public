import { t } from '../../shared/i18n';
import { isRemotePath, joinRemote, remoteParent } from '../../shared/remote-path';
export const MAX_TABS = 32;
const MAX_HISTORY = 32;
const MAX_HISTORY_BYTES = 64 * 1024;
const selectionSizes = new WeakMap<ReadonlySet<string>, number>();

function selectionBytes(selected: ReadonlySet<string>): number {
  const cached = selectionSizes.get(selected);
  if (cached !== undefined) return cached;
  let bytes = 0;
  for (const id of selected) bytes += id.length * 2;
  selectionSizes.set(selected, bytes);
  return bytes;
}

export type ListPosition = {
  readonly selected: ReadonlySet<string>;
  readonly focusedId: string | null;
  readonly focusedIndex: number;
  readonly anchorId: string | null;
  readonly scrollId: string | null;
  readonly scrollIndex: number;
  readonly scrollTop: number;
};
export type PositionUpdate = (current: ListPosition) => ListPosition;
export type Location = { readonly path: string; readonly position: ListPosition };
export type TabView = {
  readonly sort: 'name' | 'type' | 'size' | 'modified';
  readonly direction: 'asc' | 'desc';
  readonly foldersFirst: boolean;
  readonly filter: string;
};
export type ExplorerTab = {
  readonly protected?: boolean;
  readonly id: string;
  readonly source: 'synthetic' | 'real';
  readonly draft: string;
  readonly history: readonly Location[];
  readonly cursor: number;
  readonly view: TabView;
};
export type ClosedTab = { readonly path: string; readonly view: TabView; readonly source: ExplorerTab['source'] };
export type PaneState = { readonly tabs: readonly ExplorerTab[]; readonly activeId: string; readonly selectionLimited?: boolean; readonly closedTabs?: readonly ClosedTab[] };

export function emptyPosition(): ListPosition {
  return { selected: new Set(), focusedId: null, focusedIndex: 0, anchorId: null, scrollId: null, scrollIndex: 0, scrollTop: 0 };
}
export function createTab(path = '', source: ExplorerTab['source'] = 'real'): ExplorerTab {
  return {
    id: crypto.randomUUID(), source, draft: path, history: [{ path, position: emptyPosition() }], cursor: 0,
    view: { sort: 'name', direction: 'asc', foldersFirst: true, filter: '' },
  };
}
/**
 * A new pane holds one folder tab. Browser tests that need a very long list ask
 * for the 100,000-row synthetic tab with `window.__projectpaneTest = { syntheticTab: true }`
 * before the app loads; the product never sets it.
 */
export function createPane(path?: string): PaneState {
  const real = createTab(path);
  if (!syntheticTabRequested()) return { tabs: [real], activeId: real.id };
  const synthetic = createTab('', 'synthetic');
  return { tabs: [synthetic, real], activeId: path ? real.id : synthetic.id };
}
function syntheticTabRequested(): boolean {
  const hook: unknown = Reflect.get(globalThis, '__projectpaneTest');
  return typeof hook === 'object' && hook !== null && Reflect.get(hook, 'syntheticTab') === true;
}
export function initializePaneRoot(pane: PaneState, root: string): PaneState {
  if (!root || pane.tabs.some(tab => tab.source === 'real' && currentLocation(tab).path)) return pane;
  const tabs = pane.tabs.map(tab => tab.source === 'real' ? { ...tab, draft: root, cursor: 0, history: [{ path: root, position: emptyPosition() }] } : tab);
  const activeId = tabs.find(tab => tab.source === 'real')?.id ?? pane.activeId;
  return { ...pane, tabs, activeId };
}
export function currentLocation(tab: ExplorerTab): Location {
  return tab.history[tab.cursor] ?? { path: '', position: emptyPosition() };
}
/** The last segment of a folder path, the server's name at the top of a server, or the path itself for another root. */
export function folderName(path: string): string {
  if (isRemotePath(path)) return path.replace(/\/+$/, '').split('/').at(-1) || path;
  return path.replace(/[\\/]+$/, '').split(/[\\/]/).at(-1) || path;
}
export function tabLabel(tab: ExplorerTab): string {
  if (tab.source === 'synthetic') return t("10만 항목", "100,000 items");
  return folderName(currentLocation(tab).path) || t("내 PC", "This PC");
}
export function updateTab(pane: PaneState, tab: ExplorerTab): PaneState {
  const tabs = pane.tabs.map(value => value.id === tab.id ? tab : value);
  let bytes = 0;
  for (const value of tabs) for (const location of value.history) {
    bytes += selectionBytes(location.position.selected);
    if (bytes > 16 * 1024 * 1024) return { ...pane, selectionLimited: true };
  }
  return { ...pane, tabs, selectionLimited: false };
}
export function addTab(pane: PaneState, path = ''): PaneState {
  if (pane.tabs.length >= MAX_TABS) return pane;
  const tab = createTab(path);
  return { ...pane, tabs: [...pane.tabs, tab], activeId: tab.id };
}
/** A tab at the folder `root` takes the place of the last one. */
export function closeTab(pane: PaneState, id: string, root = ''): PaneState {
  const index = pane.tabs.findIndex(tab => tab.id === id);
  if (index < 0 || pane.tabs[index].protected) return pane;
  const closed = pane.tabs[index];
  let closedTabs: readonly ClosedTab[] = [{ path: currentLocation(closed).path, view: { ...closed.view }, source: closed.source }, ...(pane.closedTabs ?? [])].slice(0, 10);
  while (closedTabs.length && new TextEncoder().encode(JSON.stringify(closedTabs)).length > 64 * 1024) closedTabs = closedTabs.slice(0, -1);
  const tabs = pane.tabs.filter(tab => tab.id !== id);
  if (!tabs.length) { const tab = createTab(root); return { ...pane, tabs: [tab], activeId: tab.id, closedTabs }; }
  const activeId = pane.activeId === id ? (tabs[Math.min(index, tabs.length - 1)]?.id ?? pane.activeId) : pane.activeId;
  return { ...pane, tabs, activeId, closedTabs };
}
export function reopenTab(pane: PaneState): PaneState {
  const closed = pane.closedTabs?.[0];
  if (!closed || pane.tabs.length >= MAX_TABS) return pane;
  const tab = { ...createTab(closed.path, closed.source), view: { ...closed.view } };
  return { ...pane, tabs: [...pane.tabs, tab], activeId: tab.id, closedTabs: pane.closedTabs!.slice(1) };
}
export function protectTab(pane: PaneState, id: string): PaneState {
  return { ...pane, tabs: pane.tabs.map(tab => tab.id === id ? { ...tab, protected: !tab.protected } : tab) };
}
export function moveTab(pane: PaneState, id: string, direction: -1 | 1): PaneState {
  const index = pane.tabs.findIndex(tab => tab.id === id), target = index + direction;
  const tab = pane.tabs[index];
  if (!tab || target < 0 || target >= pane.tabs.length) return pane;
  const tabs = [...pane.tabs];
  tabs.splice(index, 1);
  tabs.splice(target, 0, tab);
  return { ...pane, tabs };
}
export function rememberPosition(tab: ExplorerTab, position: ListPosition): ExplorerTab {
  return { ...tab, history: tab.history.map((location, index) => index === tab.cursor ? { ...location, position } : location) };
}
/** The id that the listing of `folder` gives to the entry with this name. */
export function entryIdForName(name: string, folder = ''): string {
  if (isRemotePath(folder)) {
    let id = 'r-';
    for (const byte of new TextEncoder().encode(name)) id += byte.toString(16).padStart(2, '0');
    return id;
  }
  let id = 'w-';
  for (let index = 0; index < name.length; index++) id += name.charCodeAt(index).toString(16).padStart(4, '0');
  return id;
}
/** The name behind the id of an entry on a server, or null when no path can hold it: it is not UTF-8 or has control characters. */
export function nameOfEntryId(id: string): string | null {
  const digits = /^r-((?:[0-9a-f]{2})+)$/.exec(id)?.[1];
  if (!digits) return null;
  const bytes = Uint8Array.from(digits.match(/../g)!, pair => Number.parseInt(pair, 16));
  try {
    const name = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
    return /[/\p{Cc}]/u.test(name) ? null : name;
  } catch { return null; }
}
export function navigateTab(tab: ExplorerTab, path: string, focusId?: string): ExplorerTab {
  if (currentLocation(tab).path === path) return { ...tab, draft: path };
  const position = focusId === undefined ? emptyPosition() : { ...emptyPosition(), selected: new Set([focusId]), focusedId: focusId, anchorId: focusId, scrollId: focusId };
  let history = [...tab.history.slice(0, tab.cursor + 1), { path, position }];
  const bytes = (locations: readonly Location[]) => locations.reduce((sum, item) => sum + new TextEncoder().encode(item.path).byteLength, 0);
  while (history.length > 1 && (history.length > MAX_HISTORY || bytes(history) > MAX_HISTORY_BYTES)) history = history.slice(1);
  return { ...tab, draft: path, history, cursor: history.length - 1, view: { ...tab.view, filter: '' } };
}
export function travelToTab(tab: ExplorerTab, cursor: number): ExplorerTab {
  const location = tab.history[cursor];
  return location ? { ...tab, cursor, draft: location.path, view: { ...tab.view, filter: '' } } : tab;
}
export function travelTab(tab: ExplorerTab, delta: -1 | 1): ExplorerTab {
  return travelToTab(tab, tab.cursor + delta);
}

/** Appends a name from a listing to the folder it was listed in. */
export function childPath(parent: string, name: string): string {
  if (isRemotePath(parent)) return joinRemote(parent, name);
  if (/[\\/]$/.test(parent)) return parent + name;
  return parent + (parent.startsWith('/') && !parent.startsWith('//') ? '/' : '\\') + name;
}
// Win32 path parsing drops trailing spaces and dots, reads `:` as a stream or
// drive separator and turns DOS device names (also with an extension, and with
// spaces before it) into devices. Superscript digits and CONIN$/CONOUT$ are
// devices too.
const DEVICE_NAME = /^(?:con|prn|aux|nul|com[1-9¹²³]|lpt[1-9¹²³]|conin\$|conout\$)$/i;
/** True when `childPath(parent, name)` names exactly the listed entry, so it can be opened without asking the app. */
export function isPlainName(name: string, parent = ''): boolean {
  if (isRemotePath(parent)) return !['', '.', '..'].includes(name) && !/[/\0]/.test(name);
  // U+FFFD stands for what a lossy UTF-16 read could not decode; the entry has another name.
  if (!name || /[ .]$/.test(name) || /[:\\/]/.test(name) || name.includes('\uFFFD')) return false;
  return !DEVICE_NAME.test(name.split('.')[0]!.replace(/ +$/, ''));
}

export function parentPath(path: string): string | null {
  if (isRemotePath(path)) return remoteParent(path);
  if (/^[a-z]+:\/\//i.test(path)) return null;
  if (path.startsWith('/') && !path.startsWith('//')) {
    const clean = path.replace(/\/+$/, '');
    if (!clean) return null;
    const parent = clean.slice(0, clean.lastIndexOf('/'));
    return parent || '/';
  }
  const normalized = path.replaceAll('/', '\\');
  const match = /^(?:\\\\\?\\)?[a-z]:\\/i.exec(normalized)
    ?? /^\\\\\?\\UNC\\[^\\]+\\[^\\]+(?:\\|$)/i.exec(normalized)
    ?? /^\\\\(?![?.]\\)[^\\]+\\[^\\]+(?:\\|$)/.exec(normalized);
  if (!match) return null;
  const root = match[0].replace(/\\?$/, '\\'), clean = normalized.replace(/\\+$/, '');
  if (clean.length < root.length) return null;
  const parent = clean.slice(0, clean.lastIndexOf('\\'));
  return parent.length < root.length ? root : parent;
}
export function upTarget(path: string): { path: string; focusId: string } | null {
  const parent = parentPath(path);
  return parent === null ? null : { path: parent, focusId: entryIdForName(folderName(path), path) };
}
/** The root of a drive, a share or a server: the folder that has "This PC" above it. */
export function isVolumeRoot(path: string): boolean {
  return path !== '' && parentPath(path) === null;
}
