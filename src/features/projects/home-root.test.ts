import { beforeEach, expect, it, vi } from 'vitest';
import { projectDraft } from './project-actions';
import { projectFixture } from './project-test-fixture';
import { homeWorkspace, readHomeRoot, writeHomeRoot } from './home-root';
import { copyRootBeside, forgetRootBeside } from './root-beside';

const at = (id: string) => ({ id, rootPath: 'C:\\' });
beforeEach(() => {
  const stored = new Map<string, string>();
  vi.stubGlobal('localStorage', { getItem: (key: string) => stored.get(key) ?? null, setItem: (key: string, value: string) => { stored.set(key, value); },
    removeItem: (key: string) => { stored.delete(key); }, keys: () => [...stored.keys()] });
});

it('keeps the This PC root per project outside the project file', () => {
  expect(readHomeRoot('a')).toBe(false);
  writeHomeRoot('a', true);
  expect(readHomeRoot('a')).toBe(true);
  expect(globalThis.localStorage.getItem('projectpane.homeRoot.v1.a')).toBe('1');
  copyRootBeside(at('a'), at('copy')); copyRootBeside(at('plain'), at('other'));
  expect([readHomeRoot('copy'), readHomeRoot('other')]).toEqual([true, false]);
  forgetRootBeside(at('a'));
  expect(readHomeRoot('a')).toBe(false);
  expect(globalThis.localStorage.getItem('projectpane.homeRoot.v1.a')).toBeNull();
});

it('still answers for this run when storage refuses', () => {
  vi.stubGlobal('localStorage', { getItem: () => { throw new Error('denied'); }, setItem: () => { throw new Error('denied'); }, removeItem: () => { throw new Error('denied'); } });
  expect(readHomeRoot('blocked')).toBe(false);
  writeHomeRoot('blocked', true);
  expect(readHomeRoot('blocked')).toBe(true);
  forgetRootBeside(at('blocked'));
  expect(readHomeRoot('blocked')).toBe(false);
});

it('a new This PC project opens its root tabs at This PC and leaves other tabs alone', () => {
  const { preset } = projectFixture();
  const [first, ...rest] = preset.panes;
  const tab = first.tabs[0]!;
  const workspace = { ...preset, panes: [{ ...first, tabs: [{ ...tab, path: { kind: 'relative' as const, value: '' as string } }, { ...tab, id: 'inner', path: { kind: 'relative' as const, value: 'docs' } },
    { ...tab, id: 'far', path: { kind: 'absolute' as const, value: 'D:\\Far' } }] }, ...rest] as unknown as typeof preset.panes };
  const home = homeWorkspace(workspace);
  expect(home.panes[0].tabs.map(item => item.path)).toEqual([{ kind: 'empty', value: '' }, { kind: 'relative', value: 'docs' }, { kind: 'absolute', value: 'D:\\Far' }]);
  expect(home.panes).toHaveLength(4);
  expect({ ...home, panes: null }).toEqual({ ...workspace, panes: null });
});

it('a draft says This PC only when it was chosen, for creating and editing', () => {
  expect(projectDraft('create', 'All', 'C:\\', null, true)).toEqual({ name: 'All', rootPath: 'C:\\', color: null, homeRoot: true });
  expect(projectDraft('edit', 'All', 'C:\\', null, true)).toEqual({ name: 'All', rootPath: 'C:\\', homeRoot: true });
  expect('homeRoot' in projectDraft('edit', 'All', 'D:\\Work', null, false)).toBe(false);
  expect('homeRoot' in projectDraft('duplicate', 'All', 'C:\\', null, true)).toBe(false);
});
