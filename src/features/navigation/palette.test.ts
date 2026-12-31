import { expect, it } from 'vitest';
import { createPane, navigateTab, updateTab } from '../explorer/navigation';
import { paletteItems, searchPalette } from './palette';

// These tests cover the 100,000-row synthetic tab, which a pane has only when a test asks for it.
Reflect.set(globalThis, '__projectpaneTest', { syntheticTab: true });

it('takes only current state and deduplicates bounded recent paths without changing that state', () => {
  let pane = createPane('C:\\한글 폴더');
  let tab = pane.tabs[1]!;
  for (let n = 0; n < 40; n++) tab = navigateTab(tab, `C:\\폴더 ${n}`);
  pane = updateTab(pane, tab);
  const before = JSON.stringify(pane);
  const items = paletteItems([{ id: 'a', name: '개발 프로젝트' }], [pane, createPane('c:/폴더 39/')], [{ name: '공유', path: '\\\\server\\share' }], 0);
  expect(items.filter(x => x.group === '최근 폴더')).toHaveLength(32);
  expect(items.filter(x => x.group === '최근 폴더' && x.detail.toLowerCase().includes('폴더 39'))).toHaveLength(1);
  expect(items.find(x => x.group === '즐겨찾기')?.action).toEqual({ kind: 'folder', path: '\\\\server\\share' });
  expect(searchPalette(items, '프로젝트 개발')).toHaveLength(1);
  expect(searchPalette(items, '공유'.normalize('NFD'))[0]?.label).toBe('공유');
  expect(JSON.stringify(pane)).toBe(before);
});
it('names the recent folders on servers, where upper and lower case are two folders', () => {
  let pane = createPane('C:\\Work');
  let tab = pane.tabs.find(tab => tab.source === 'real')!;
  for (const path of ['sftp://web/srv/Site', 'sftp://web/srv/site', 'sftp://web/srv/a\\b', 'sftp://web/', 'sftp://web/srv/site']) tab = navigateTab(tab, path);
  pane = updateTab(pane, tab);
  const recent = paletteItems([], [pane], [], 0).filter(item => item.id.startsWith('recent-') && item.detail.startsWith('sftp:'));
  expect(recent.map(item => [item.label, item.detail])).toEqual([['site', 'sftp://web/srv/site'], ['web', 'sftp://web/'], ['a\\b', 'sftp://web/srv/a\\b'], ['Site', 'sftp://web/srv/Site']]);
});
it('offers only the tabs of visible panes and numbers them by pane index', () => {
  const panes = [0, 1, 2, 3].map(index => createPane(`C:\\pane-${index}`));
  const tabs = (visible?: number) => paletteItems([], panes, [], 0, visible).filter(item => item.action.kind === 'tab');
  expect(tabs()).toHaveLength(panes.reduce((count, pane) => count + pane.tabs.length, 0));
  const shown = tabs(3);
  expect(new Set(shown.map(item => item.action.kind === 'tab' && item.action.pane))).toEqual(new Set([0, 1, 2]));
  expect(shown.filter(item => item.action.kind === 'tab' && item.action.pane === 2).every(item => item.detail.startsWith('패널 3 · '))).toBe(true);
  expect(shown.some(item => item.detail.includes('pane-3'))).toBe(false);
  expect(tabs(1).every(item => item.action.kind === 'tab' && item.action.pane === 0)).toBe(true);
});
it('limits display while still searching items beyond the first display page', () => {
  const items = paletteItems(Array.from({ length: 300 }, (_, n) => ({ id: String(n), name: `project-${n}` })), [], [], 0);
  expect(searchPalette(items, '')).toHaveLength(100);
  expect(searchPalette(items, 'project-299')[0]?.action).toEqual({ kind: 'project', id: '299' });
  expect(searchPalette(items, 'missing')).toEqual([]);
});
it('offers "compare two panes" as a command that says why it cannot run with one pane', () => {
  const find = (visible: number, on: boolean) => paletteItems([], [createPane('C:\a'), createPane('C:\b')], [], 0, visible, { on, available: visible >= 2 }).find(item => item.id === 'command-compare')!;
  expect(find(2, false)).toMatchObject({ label: '두 패널 비교 켜기', detail: 'Ctrl+Shift+D', action: { kind: 'command', command: 'compare' } });
  expect(find(2, false).disabled).toBeFalsy();
  expect(find(2, true).label).toBe('두 패널 비교 끄기');
  expect(find(1, false)).toMatchObject({ disabled: true, detail: '패널이 둘 이상 보일 때 사용할 수 있습니다' });
  // Turning it off is always possible.
  expect(find(1, true).disabled).toBeFalsy();
  expect(paletteItems([], [createPane('C:\a')], [], 0).some(item => item.id === 'command-compare')).toBe(false);
});
it('offers to add a server only where servers can be used', () => {
  const found = (servers?: boolean) => searchPalette(paletteItems([], [], [], 0, 0, undefined, undefined, servers), '서버');
  expect(found(true)).toMatchObject([{ group: '명령', label: '서버 추가', detail: 'SSH로 접속해 파일을 볼 서버', action: { kind: 'command', command: 'add-server' } }]);
  expect(found()).toEqual([]);
});
