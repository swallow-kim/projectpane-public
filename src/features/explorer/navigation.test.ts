import { describe, expect, it } from 'vitest';
import { addTab, childPath, closeTab, createPane, createTab, currentLocation, folderName, isPlainName, isVolumeRoot, moveTab, navigateTab, entryIdForName, nameOfEntryId, upTarget, parentPath, rememberPosition, tabLabel, travelTab, travelToTab, updateTab, protectTab, reopenTab, type ExplorerTab } from './navigation';

// These tests cover the 100,000-row synthetic tab, which a pane has only when a test asks for it.
Reflect.set(globalThis, '__projectpaneTest', { syntheticTab: true });

// A real tab whose history holds `paths`, standing at `cursor`.
function tabWithHistory(paths: readonly string[], cursor: number): ExplorerTab {
  const pane = createPane(paths[0]);
  let tab = pane.tabs.find(value => value.id === pane.activeId);
  if (!tab) throw new Error('fixture tab missing');
  for (const path of paths.slice(1)) tab = navigateTab(tab, path);
  while (tab.cursor > cursor) tab = travelTab(tab, -1);
  return tab;
}

describe('direct folder navigation', () => {
  it('joins a child name to drive, folder and UNC parents', () => {
    expect(childPath('C:\\', 'a')).toBe('C:\\a');
    expect(childPath('C:\\a', 'b c')).toBe('C:\\a\\b c');
    expect(childPath('\\\\srv\\share', 'x')).toBe('\\\\srv\\share\\x');
    expect(childPath('/fixture', 'child')).toBe('/fixture/child');
  });
  it('builds a child path only for names that Windows keeps as written', () => {
    expect(isPlainName('b c')).toBe(true);
    expect(isPlainName('.git')).toBe(true);
    expect(isPlainName('console')).toBe(true);
    expect(isPlainName('com10')).toBe(true);
    expect(isPlainName('ends with space ')).toBe(false);
    expect(isPlainName('ends with dot.')).toBe(false);
    expect(isPlainName('nul.txt')).toBe(false);
    expect(isPlainName('NUL')).toBe(false);
    expect(isPlainName('Com1')).toBe(false);
    expect(isPlainName('lpt9.log')).toBe(false);
    expect(isPlainName('a:b')).toBe(false);
    expect(isPlainName('')).toBe(false);
    // A name read lossily from UTF-16 (an unpaired surrogate) names no real entry.
    expect(isPlainName('bad\uFFFDname')).toBe(false);
    expect(isPlainName('\uFFFD')).toBe(false);
  });
  it('jumps to a history entry and ignores one out of range', () => {
    expect(travelToTab(tabWithHistory(['C:\\a', 'C:\\b', 'C:\\c'], 2), 0).cursor).toBe(0);
    expect(travelToTab(tabWithHistory(['C:\\a', 'C:\\b', 'C:\\c'], 2), 0).draft).toBe('C:\\a');
    expect(travelToTab(tabWithHistory(['C:\\a'], 0), 5).cursor).toBe(0);
    const tab = tabWithHistory(['C:\\a', 'C:\\b'], 1);
    expect(travelToTab(tab, -1)).toBe(tab);
  });
});

describe('independent navigation state', () => {
  it('protects closing only and reopens fresh state with view, never selection or old history', () => {
    let pane = createPane('C:\\A');
    const old = pane.tabs[1]!;
    const selected = rememberPosition(navigateTab(old, 'C:\\B'), { ...currentLocation(old).position, selected: new Set(['old-id']) });
    pane = updateTab(pane, { ...selected, view: { ...selected.view, filter: '한글', sort: 'size' } });
    pane = protectTab(pane, old.id);
    expect(closeTab(pane, old.id)).toBe(pane);
    expect(currentLocation(navigateTab(pane.tabs[1]!, 'C:\\C')).path).toBe('C:\\C');
    pane = closeTab(protectTab(pane, old.id), old.id);
    expect(Object.keys(pane.closedTabs![0]!)).toEqual(['path', 'view', 'source']);
    const restored = reopenTab(pane).tabs.at(-1)!;
    expect(restored.id).not.toBe(old.id);
    expect(restored.history).toHaveLength(1);
    expect(currentLocation(restored).path).toBe('C:\\B');
    expect(currentLocation(restored).position.selected.size).toBe(0);
    expect(restored.view).toMatchObject({ filter: '한글', sort: 'size' });
    expect(restored.protected).toBeUndefined();
  });
  it('bounds closed metadata by count and bytes, and retains it when the open tab limit is reached', () => {
    let pane = createPane('C:\\A');
    for (let i = 0; i < 20; i++) { pane = addTab(pane, `C:\\${i}`); pane = closeTab(pane, pane.activeId); }
    expect(pane.closedTabs).toHaveLength(10);
    for (let i = pane.tabs.length; i < 32; i++) pane = addTab(pane);
    expect(reopenTab(pane)).toBe(pane);
    pane = closeTab(pane, pane.activeId);
    pane = addTab(pane, `C:\\${'한'.repeat(30000)}`);
    pane = closeTab(pane, pane.activeId);
    expect(new TextEncoder().encode(JSON.stringify(pane.closedTabs)).length).toBeLessThanOrEqual(64 * 1024);
  });
  it('rejects excess retained selection without silently dropping existing tab state', () => {
    const pane = createPane('C:\\A');
    const tab = pane.tabs.find(value => value.id === pane.activeId);
    if (!tab) throw new Error('fixture tab missing');
    const selected = new Set(Array.from({ length: 8193 }, (_, index) => `${index.toString().padStart(8, '0')}${'a'.repeat(1016)}`));
    const next = updateTab(pane, rememberPosition(tab, { ...currentLocation(tab).position, selected }));
    expect(next.selectionLimited).toBe(true);
    expect(next.tabs).toBe(pane.tabs);
  });
  it('keeps history and selection with their tab while branching truncates forward history', () => {
    const pane = createPane('C:\\A');
    const active = pane.tabs.find(tab => tab.id === pane.activeId);
    if (!active) throw new Error('fixture active tab missing');
    const b = navigateTab(active, 'C:\\B');
    const c = navigateTab(b, 'C:\\C');
    const back = travelTab(c, -1);
    const branch = navigateTab(back, 'C:\\D');
    expect(branch.history.map(location => location.path)).toEqual(['C:\\A', 'C:\\B', 'C:\\D']);
    const nextPane = addTab(updateTab(pane, branch), 'C:\\Other');
    expect(nextPane.tabs.find(tab => tab.id === branch.id)?.history).toEqual(branch.history);
    expect(closeTab(nextPane, nextPane.activeId).tabs.some(tab => tab.id === branch.id)).toBe(true);
  });

  it('reorders without changing active identity and bounds tab and history retention', () => {
    let pane = createPane();
    for (let index = 0; index < 50; index++) pane = addTab(pane, `C:\\${index}`);
    expect(pane.tabs).toHaveLength(32);
    const moved = moveTab(pane, pane.activeId, -1);
    expect(moved.activeId).toBe(pane.activeId);
    let tab = moved.tabs.find(value => value.id === moved.activeId);
    if (!tab) throw new Error('fixture tab missing');
    for (let index = 0; index < 50; index++) tab = navigateTab(tab, `C:\\history-${index}`);
    expect(tab.history).toHaveLength(32);
    const last = closeTab({ activeId: tab.id, tabs: [tab] }, tab.id);
    expect(last.tabs).toHaveLength(1);
    expect(last.tabs[0]?.id).not.toBe(tab.id);
  });

  it('a new tab at the root takes the place of the last one', () => {
    const shown = (pane: ReturnType<typeof createPane>) => pane.tabs.map(tab => currentLocation(tab).path), work = createTab('C:\\Work');
    const two = addTab({ tabs: [work], activeId: work.id }, 'C:\\Work\\docs');
    const one = closeTab(two, two.activeId, 'C:\\Root');
    expect(shown(one)).toEqual(['C:\\Work']);
    const none = closeTab(one, one.activeId, 'C:\\Root');
    expect([shown(none), none.tabs[0]!.draft, none.activeId]).toEqual([['C:\\Root'], 'C:\\Root', none.tabs[0]!.id]);
    // Without a project that is This PC.
    expect(shown(closeTab(one, one.activeId))).toEqual(['']);
  });

  it('keeps drive and UNC roots intact and handles extended paths without guessing URLs', () => {
    expect(parentPath('C:\\')).toBe(null);
    expect(parentPath('C:\\한글 폴더\\child')).toBe('C:\\한글 폴더');
    expect(parentPath('C:\\child')).toBe('C:\\');
    expect(parentPath('\\\\server\\share')).toBe(null);
    expect(parentPath('\\\\server\\share\\child')).toBe('\\\\server\\share\\');
    expect(parentPath('\\\\?\\C:\\child')).toBe('\\\\?\\C:\\');
    expect(parentPath('\\\\?\\UNC\\server\\share\\child')).toBe('\\\\?\\UNC\\server\\share\\');
    expect(parentPath('https://example.com/path')).toBe(null);
    expect(parentPath('/tmp/child')).toBe('/tmp');
  });
});

describe('going up', () => {
  it('entry ids match the worker encoding', () => {
    expect(entryIdForName('가a')).toBe('w-ac000061');
  });
  it('going up focuses the folder that was left', () => {
    expect(upTarget('C:\\a\\b')).toEqual({ path: 'C:\\a', focusId: 'w-0062' });
    expect(upTarget('C:\\')).toBeNull();
    const next = navigateTab(createPane('C:\\a\\b').tabs[0]!, 'C:\\a', 'w-0062');
    const position = next.history[next.cursor]!.position;
    expect([...position.selected]).toEqual(['w-0062']);
    expect([position.focusedId, position.anchorId, position.scrollId]).toEqual(['w-0062', 'w-0062', 'w-0062']);
  });
});

describe('folders on a server', () => {
  it('a name is joined with a slash, whatever letters it has', () => {
    expect(childPath('sftp://web/', 'var')).toBe('sftp://web/var');
    expect(childPath('sftp://web/var', 'a\\b')).toBe('sftp://web/var/a\\b');
    // Windows changes these names or takes them for devices. A server does not.
    for (const name of ['nul.txt', 'a:b', 'ends with dot.', 'ends with space ', 'back\\slash']) expect(isPlainName(name, 'sftp://web/var')).toBe(true);
    for (const name of ['', '.', '..', 'a/b']) expect(isPlainName(name, 'sftp://web/var')).toBe(false);
    expect(isPlainName('nul.txt', 'C:\\work')).toBe(false);
  });
  it('the folder above stops at the top of the server', () => {
    expect(parentPath('sftp://web/var/www')).toBe('sftp://web/var');
    expect(parentPath('sftp://web/var')).toBe('sftp://web/');
    expect(parentPath('sftp://web/')).toBeNull();
    expect(isVolumeRoot('sftp://web/')).toBe(true);
    expect(isVolumeRoot('sftp://web/var')).toBe(false);
  });
  it('a tab has the name of its folder, or of the server at the top', () => {
    expect(folderName('sftp://web/var/www')).toBe('www');
    expect(folderName('sftp://web/var/a\\b')).toBe('a\\b');
    expect(tabLabel(createTab('sftp://web/'))).toBe('web');
  });
  it('going up focuses the folder that was left', () => {
    expect(upTarget('sftp://web/var/www')).toEqual({ path: 'sftp://web/var', focusId: 'r-777777' });
    expect(upTarget('sftp://web/var/a\\b')?.focusId).toBe('r-615c62');
    expect(upTarget('sftp://web/')).toBeNull();
  });
  it('entry ids are the bytes of the name, as in platform/worker/remote_name.rs', () => {
    expect(entryIdForName('가a', 'sftp://web/')).toBe('r-eab08061');
    expect(entryIdForName('가a', 'C:\\work')).toBe('w-ac000061');
  });
  it('an entry id leads back to the name, unless no path can hold it', () => {
    for (const name of ['가a', 'back\\slash', ' ', '\uFEFFbom', '😀.png']) expect(nameOfEntryId(entryIdForName(name, 'sftp://web/')), name).toBe(name);
    // Not UTF-8, a line break, a delete, a control character of two bytes, a slash.
    for (const id of ['r-61ff62', 'r-610a62', 'r-7f', 'r-c285', 'r-612f62']) expect(nameOfEntryId(id), id).toBeNull();
    // Not of a server.
    for (const id of ['w-ac000061', 'r-', 'r-6', 'r-zz', 'entry-1', '']) expect(nameOfEntryId(id), id).toBeNull();
  });
});

describe('a new pane', () => {
  it('has one real tab unless a test asks for the synthetic tab', () => {
    const hook = Reflect.get(globalThis, '__projectpaneTest');
    try {
      Reflect.deleteProperty(globalThis, '__projectpaneTest');
      const pane = createPane('C:/A');
      expect(pane.tabs.map(tab => tab.source)).toEqual(['real']);
      expect(pane.activeId).toBe(pane.tabs[0]!.id);
      Reflect.set(globalThis, '__projectpaneTest', { syntheticTab: true });
      expect(createPane('C:\A').tabs.map(tab => tab.source)).toEqual(['synthetic', 'real']);
    } finally { Reflect.set(globalThis, '__projectpaneTest', hook); }
  });
});
