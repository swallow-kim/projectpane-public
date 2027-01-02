import { describe, expect, it, vi } from 'vitest';
import { createPane, currentLocation, navigateTab, rememberPosition, type PaneState } from '../explorer/navigation';
import { placeId } from '../places/places';
import { captureWorkspace, restoreProject, restoreWorkspace } from './workspace-adapter';
import { workspaceSchema } from '../../shared/projects-schema';
import { saveRemoteTabs } from '../remote/remote-tabs';
import { projectFixture } from './project-test-fixture';
import { writeRootBeside } from './root-beside';
import type { LoadedProject } from './project-client';

vi.mock('../../shared/features', () => ({ REMOTE_SERVERS: true }));

// These tests cover the 100,000-row synthetic tab, which a pane has only when a test asks for it.
Reflect.set(globalThis, '__projectpaneTest', { syntheticTab: true });
const handle = (state: PaneState) => ({ snapshot: () => state, restore: () => {}, focusAddress: () => {}, cancelLoading: () => false, shortcut: () => false });
const geometry = { layout: 4, columns: 50, rows: 50, activePane: 0 } as const;

it('captures committed real tabs through pane handles without drafts, history or selection', () => {
  const initial = createPane('C:\\Root');
  const real = initial.tabs[1];
  const tab = { ...rememberPosition(navigateTab(real, 'C:\\Root\\child'), {
    ...currentLocation(real).position, selected: new Set(['secret-selection']), scrollId: 'entry-4', scrollIndex: 4, scrollTop: 4 * 26 + 7,
  }), draft: 'unfinished input' };
  const workspace = captureWorkspace('C:\\Root', geometry, [handle({ tabs: [initial.tabs[0], tab], activeId: initial.tabs[0].id }), ...[0, 1, 2].map(() => handle(createPane()))])?.workspace;
  expect(workspace?.panes[0].tabs).toEqual([{ id: tab.id, path: { kind: 'relative', value: 'child' }, view: tab.view,
    scroll: { entryId: 'entry-4', index: 4, intraRowOffset: 7 } }]);
  expect(workspace?.panes[0].activeTabId).toBe(tab.id);
});
it('restores missing paths unchanged through the shared conversion', () => {
  const workspace = captureWorkspace('C:\\Root', geometry, [0, 1, 2, 3].map(() => handle(createPane('C:\\Root\\missing'))))?.workspace;
  if (!workspace) throw new Error('Missing fixture workspace');
  const restored = restoreWorkspace('D:\\Moved', workspace);
  expect(restored.panes[0].tabs[0].draft).toBe('D:\\Moved\\missing');
  expect(restored.panes[0].tabs[0].history).toHaveLength(1);
  expect(currentLocation(restored.panes[0].tabs[0]).position.selected.size).toBe(0);
});
it('does not capture a partially mounted workspace', () => {
  expect(captureWorkspace('C:\\Root', geometry, [handle(createPane()), null, null, null])).toBe(null);
});
it('keeps the same row when an older 30px session has a now-too-large intra-row offset', () => {
  const workspace = captureWorkspace('C:\\Root', geometry, [0, 1, 2, 3].map(() => handle(createPane('C:\\Root'))))?.workspace;
  if (!workspace) throw new Error('Missing fixture workspace');
  const legacy = workspaceSchema.parse({ ...workspace, panes: workspace.panes.map((pane, index) => index === 0
    ? { ...pane, tabs: pane.tabs.map((tab, index) => index === 0 ? { ...tab, scroll: { entryId: 'entry-4', index: 4, intraRowOffset: 29 } } : tab) } : pane) });
  const restored = restoreWorkspace('C:\\Root', legacy);
  const position = currentLocation(restored.panes[0].tabs[0]).position;
  expect(position.scrollIndex).toBe(4);
  expect(position.scrollTop).toBe(4 * 26 + 25);
});
it('names no server in the document when one was chosen in This PC', () => {
  const tab = createPane('').tabs[1];
  const scroll = (focusedId: string) => {
    const chosen = rememberPosition(tab, { ...currentLocation(tab).position, focusedId });
    return captureWorkspace('C:\\Root', geometry, [handle({ tabs: [chosen], activeId: tab.id }), ...[0, 1, 2].map(() => handle(createPane()))])?.workspace.panes[0].tabs[0].scroll;
  };
  expect(scroll(placeId('sftp://test-server/'))).toEqual({ entryId: null, index: 0, intraRowOffset: 0 });
  // A drive is chosen again.
  expect(scroll(placeId('D:\\'))).toMatchObject({ focusId: placeId('D:\\') });
});
describe('a tab on a server', () => {
  const shown = 'sftp://test-server/var/www';
  const [synthetic, tab] = createPane(shown).tabs;
  const scrolled = rememberPosition(tab, { ...currentLocation(tab).position, focusedId: 'r-6c6f67', scrollId: 'r-6c6962', scrollIndex: 4, scrollTop: 4 * 26 + 7 });
  const captured = captureWorkspace('C:\\Root', geometry, [handle({ tabs: [synthetic, scrolled], activeId: tab.id }), ...[0, 1, 2].map(() => handle(createPane('C:\\Root\\child')))]);
  if (!captured) throw new Error('Missing fixture workspace');

  it('is an empty tab in the document, as every version reads it', () => {
    expect(captured.workspace.panes[0].tabs).toEqual([{ id: tab.id, path: { kind: 'empty', value: '' }, view: tab.view,
      scroll: { entryId: 'r-6c6962', index: 4, intraRowOffset: 7, focusId: 'r-6c6f67' } }]);
    expect(captured.remoteTabs).toEqual({ [tab.id]: shown });
    expect(captureWorkspace('C:\\Root', geometry, [0, 1, 2, 3].map(() => handle(createPane('C:\\Root'))))?.remoteTabs).toEqual({});
  });
  it('comes back at its folder and place', () => {
    const restored = restoreWorkspace('C:\\Root', captured.workspace, captured.remoteTabs).panes[0].tabs[0];
    expect([restored.draft, currentLocation(restored).path]).toEqual([shown, shown]);
    expect(currentLocation(restored).position).toMatchObject({ focusedId: 'r-6c6f67', scrollId: 'r-6c6962', scrollIndex: 4, scrollTop: 4 * 26 + 7 });
  });
  it('shows This PC when its folder is not known', () => {
    expect(currentLocation(restoreWorkspace('C:\\Root', captured.workspace).panes[0].tabs[0]).path).toBe('');
  });
  it('shows the folder of the document when an older version has gone on in it', () => {
    const [first, ...rest] = captured.workspace.panes;
    const later = workspaceSchema.parse({ ...captured.workspace, panes: [{ ...first, tabs: [{ ...first.tabs[0], path: { kind: 'relative', value: 'child' } }] }, ...rest] });
    expect(currentLocation(restoreWorkspace('C:\\Root', later, captured.remoteTabs).panes[0].tabs[0]).path).toBe('C:\\Root\\child');
  });
});
describe('a project that opens', () => {
  const stored = new Map<string, string>();
  vi.stubGlobal('localStorage', { getItem: (key: string) => stored.get(key) ?? null, setItem: (key: string, value: string) => { stored.set(key, value); }, removeItem: (key: string) => { stored.delete(key); } });
  const { preset: workspace, ...project } = projectFixture(), ROOT = 'sftp://test-server/srv/site';
  const loaded = (id: string, more: Partial<LoadedProject> = {}, hasPreset = false): LoadedProject => ({ project: { ...project, id: id as typeof project.id, hasPreset }, workspace, source: 'preset', sessionRevision: 0, readOnly: false, warnings: [], ...more });
  const shown = (loaded: LoadedProject) => restoreProject(loaded).panes.map(pane => pane.tabs.map(tab => currentLocation(tab).path));
  const everywhere = (path: string) => [0, 1, 2, 3].map(() => [path]);

  it('is at its root in all panes as long as nothing was saved, also when the last session is damaged', () => {
    expect(shown(loaded('plain'))).toEqual(everywhere(project.rootPath));
    writeRootBeside({ ...project, id: 'server' }, { remoteRoot: ROOT });
    expect(shown(loaded('server'))).toEqual(everywhere(ROOT));
    expect(shown(loaded('server', { readOnly: true, warnings: ['invalid_document'] }))).toEqual(everywhere(ROOT));
    writeRootBeside({ ...project, id: 'home' }, { homeRoot: true });
    expect(shown(loaded('home'))).toEqual(everywhere(''));
    // Nothing is stored for that: the first save does it.
    expect([...stored.keys()]).toEqual(['projectpane.remoteRoot.v1.server', 'projectpane.homeRoot.v1.home']);
  });
  it('is where it was saved, whatever its root is', () => {
    writeRootBeside({ ...project, id: 'saved' }, { remoteRoot: ROOT });
    const [first, second] = workspace.panes.map(pane => pane.tabs[0]!.id);
    const empty = workspaceSchema.parse({ ...workspace, panes: workspace.panes.map((pane, index) => index < 2 ? { ...pane, tabs: pane.tabs.map(tab => ({ ...tab, path: { kind: 'empty', value: '' } })) } : pane) });
    saveRemoteTabs('saved', { [first!]: `${ROOT}/css` });
    saveRemoteTabs('saved', { [second!]: `${ROOT}/js` }, 'preset');
    const rest = [[project.rootPath], [project.rootPath]];
    expect(shown(loaded('saved', { workspace: empty, source: 'session', sessionRevision: 3 }))).toEqual([[`${ROOT}/css`], [''], ...rest]);
    expect(shown(loaded('saved', { workspace: empty }, true))).toEqual([[''], [`${ROOT}/js`], ...rest]);
  });
});
