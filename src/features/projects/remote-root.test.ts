import { beforeEach, expect, it, vi } from 'vitest';
import { projectDraft } from './project-actions';
import { projectFixture } from './project-test-fixture';
import { copyHomeRoot, homeWorkspace, readHomeRoot, writeHomeRoot } from './home-root';
import { copyRemoteRoot, forgetRemoteRoot, readRemoteRoot, tabsAtRoot, writeRemoteRoot } from './remote-root';

const features = vi.hoisted(() => ({ REMOTE_SERVERS: true }));
vi.mock('../../shared/features', () => features);

const ROOT = 'sftp://test-server/srv/site', DRIVE = 'C:\\';
const stored = new Map<string, string>();
beforeEach(() => {
  stored.clear();
  vi.stubGlobal('localStorage', { getItem: (key: string) => stored.get(key) ?? null, setItem: (key: string, value: string) => { stored.set(key, value); }, removeItem: (key: string) => { stored.delete(key); } });
});

it('keeps the server folder of a project outside the project file', () => {
  expect(readRemoteRoot('kept', DRIVE)).toBeNull();
  writeRemoteRoot('kept', { root: ROOT, fileRoot: DRIVE });
  expect(readRemoteRoot('kept', DRIVE)).toBe(ROOT);
  expect(readRemoteRoot('other', DRIVE)).toBeNull();
  expect([...stored.keys()]).toEqual(['projectpane.remoteRoot.v1.kept']);
  writeRemoteRoot('kept', null);
  expect(readRemoteRoot('kept', DRIVE)).toBeNull();
  expect(stored.size).toBe(0);
});

it('follows a root that an older version has changed since', () => {
  writeRemoteRoot('moved', { root: ROOT, fileRoot: DRIVE });
  expect(readRemoteRoot('moved', 'D:\\Work')).toBeNull();
  // The same drive, written in another way.
  expect(readRemoteRoot('moved', 'c:\\')).toBe(ROOT);
  // That version knows This PC as a root, and not the server.
  writeHomeRoot('moved', true);
  expect(readRemoteRoot('moved', DRIVE)).toBeNull();
});

it('leaves This PC when a server becomes the root, and the server when This PC does', () => {
  writeHomeRoot('both', true);
  writeRemoteRoot('both', { root: ROOT, fileRoot: DRIVE });
  expect([readHomeRoot('both'), readRemoteRoot('both', DRIVE)]).toEqual([false, ROOT]);
  writeRemoteRoot('both', null);
  writeHomeRoot('both', true);
  expect([readHomeRoot('both'), readRemoteRoot('both', DRIVE)]).toEqual([true, null]);
});

it('goes along with a copy of the project, and away with the project', () => {
  writeRemoteRoot('from', { root: ROOT, fileRoot: DRIVE });
  copyHomeRoot('from', 'to'); copyRemoteRoot('from', 'to');
  copyHomeRoot('plain', 'plain-copy'); copyRemoteRoot('plain', 'plain-copy');
  expect([readRemoteRoot('to', DRIVE), readRemoteRoot('plain-copy', DRIVE)]).toEqual([ROOT, null]);
  forgetRemoteRoot('from');
  expect([readRemoteRoot('from', DRIVE), readRemoteRoot('to', DRIVE)]).toEqual([null, ROOT]);
  expect([...stored.keys()]).toEqual(['projectpane.remoteRoot.v1.to']);
});

it('is not taken from what cannot be read, and not touched while servers are hidden', () => {
  for (const [id, text] of [['torn', '{"root":"sftp:'], ['list', '[]'], ['pc', JSON.stringify({ root: 'C:\\Work', fileRoot: DRIVE })], ['half', JSON.stringify({ root: ROOT })]] as const) {
    stored.set(`projectpane.remoteRoot.v1.${id}`, text);
    expect(readRemoteRoot(id, DRIVE), id).toBeNull();
  }
  writeRemoteRoot('hidden', { root: ROOT, fileRoot: DRIVE });
  features.REMOTE_SERVERS = false;
  expect(readRemoteRoot('hidden', DRIVE)).toBeNull();
  writeRemoteRoot('hidden', null); forgetRemoteRoot('hidden');
  features.REMOTE_SERVERS = true;
  expect(readRemoteRoot('hidden', DRIVE)).toBe(ROOT);
});

it('opens the first tabs of a new project at the server folder', () => {
  const { preset } = projectFixture();
  const [first, ...rest] = preset.panes, tab = first.tabs[0]!;
  const workspace = { ...preset, panes: [{ ...first, tabs: [{ ...tab, path: { kind: 'relative' as const, value: '' as string } }, { ...tab, id: 'far', path: { kind: 'absolute' as const, value: 'D:\\Far' } }] }, ...rest] as unknown as typeof preset.panes };
  const atRoot = tabsAtRoot(workspace, ROOT);
  // A version before 2.4 shows This PC in such a tab.
  expect(homeWorkspace(workspace).panes[0].tabs.map(item => item.path.kind)).toEqual(['empty', 'absolute']);
  expect(atRoot[tab.id]).toBe(ROOT);
  expect('far' in atRoot).toBe(false);
});

it('a draft names a server folder only when it was chosen, for creating and editing', () => {
  expect(projectDraft('create', 'Shop', DRIVE, null, false, ROOT)).toEqual({ name: 'Shop', rootPath: DRIVE, color: null, remoteRoot: ROOT });
  expect(projectDraft('edit', 'Shop', DRIVE, null, false, ROOT)).toEqual({ name: 'Shop', rootPath: DRIVE, remoteRoot: ROOT });
  expect('remoteRoot' in projectDraft('duplicate', 'Shop', DRIVE, null, false, ROOT)).toBe(false);
  expect('remoteRoot' in projectDraft('edit', 'Shop', 'D:\\Shop', null)).toBe(false);
});
