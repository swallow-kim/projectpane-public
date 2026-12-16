import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { projectAction } from './v2-ui-fixture';
import { featureCalls, installFeatures, setFeatureFolder, type FeatureFolder, type FeatureOptions } from './v2-feature-fixture';

const folder = (name: string) => ({ name, kind: 'folder' as const });
const FOLDERS: Record<string, FeatureFolder> = {
  'C:\\': [folder('Alpha'), folder('Beta'), folder('Other')],
  'C:\\Other': [folder('deep')], 'C:\\Other\\deep': [],
  'C:\\Alpha': [folder('docs'), folder('src'), { name: 'readme.txt' }],
  'C:\\Alpha\\docs': [{ name: 'guide.md' }],
  'C:\\Alpha\\src': [folder('app'), folder('lib'), { name: 'index.ts' }],
  'C:\\Alpha\\src\\app': [folder('ui')], 'C:\\Alpha\\src\\app\\ui': [{ name: 'a.css' }], 'C:\\Alpha\\src\\lib': [],
  'C:\\Beta': [folder('beta-1')], 'C:\\Beta\\beta-1': [],
};
const tree = (page: Page) => page.getByRole('tree', { name: '폴더 트리' });
const item = (page: Page, name: string) => tree(page).getByRole('treeitem').filter({ has: page.getByText(name, { exact: true }) });
const names = (page: Page) => tree(page).locator('.tree-name').allTextContents();
const address = (page: Page, pane = 1) => page.locator(`[data-pane="${pane - 1}"] .address input`);
const current = (page: Page) => tree(page).getByRole('treeitem', { selected: true });
const reads = async (page: Page) => (await featureCalls(page, 'read_tree_folder')).map(args => (args.request as { path: string }).path);

async function open(page: Page, options: FeatureOptions = {}, savedTrees = false) {
  await installProjects(page, false, false, false, 1, 2);
  // Every tab opens its project's folder.
  await page.addInitScript(withTrees => {
    const api = Reflect.get(window, '__TAURI_INTERNALS__'), invoke = api.invoke;
    api.invoke = async (command: string, args: Record<string, unknown>) => {
      const result = await invoke(command, args);
      if (command !== 'load_project') return result;
      const workspace = structuredClone(result.workspace);
      for (const pane of workspace.panes) for (const tab of pane.tabs) if (tab.path.value === 'missing') tab.path = { kind: 'relative', value: '' };
      return { ...result, workspace: withTrees ? { ...workspace, trees: Reflect.get(window, 'savedTrees') } : workspace };
    };
  }, savedTrees);
  await installFeatures(page, { folders: FOLDERS, ...options });
  await page.goto('/');
  await expect(page.getByRole('listbox', { name: '패널 1 파일 목록' }).getByTitle('src', { exact: true })).toBeVisible();
}
async function openTree(page: Page, options?: FeatureOptions) {
  await open(page, options);
  await page.keyboard.press('Control+Shift+E');
  await expect(item(page, 'src')).toBeVisible();
}
const sessions = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string; args: { request?: { workspace?: { trees?: unknown } } } }[])
  .filter(call => call.command === 'save_project_session').map(call => call.args.request?.workspace?.trees ?? null));

test('the tree is off at first and costs nothing', async ({ page }) => {
  await open(page);
  await expect(page.locator('.folder-tree')).toHaveCount(0);
  expect(await reads(page)).toEqual([]);
  await page.getByRole('button', { name: '2패널', exact: true }).click();
  await expect.poll(async () => (await sessions(page)).length).toBeGreaterThan(0);
  expect((await sessions(page)).every(trees => trees === null)).toBe(true);
});

test('it starts at the project folder, reads opened folders only and shows no arrow where none are inside', async ({ page }) => {
  await openTree(page);
  expect(await names(page)).toEqual(['Alpha', 'docs', 'src']);
  expect(new Set(await reads(page))).toEqual(new Set(['C:\\Alpha']));
  await expect(tree(page)).toBeFocused();
  await item(page, 'docs').locator('.tree-arrow').click();
  await expect(item(page, 'docs')).not.toHaveAttribute('aria-expanded');
  await expect(item(page, 'docs').locator('.tree-arrow svg')).toHaveCount(0);
  await item(page, 'src').locator('.tree-arrow').click();
  await expect(item(page, 'app')).toHaveAttribute('aria-level', '3');
  // The arrow opens the folder in the tree only.
  await expect(address(page)).toHaveValue('C:\\Alpha');
});

test('choosing a folder opens it in the active pane, and the tree follows that pane', async ({ page }) => {
  await openTree(page);
  await page.getByRole('button', { name: '2패널', exact: true }).click();
  await item(page, 'src').click();
  await expect(address(page)).toHaveValue('C:\\Alpha\\src');
  await expect(tree(page)).toBeFocused();
  await expect(current(page)).toHaveText('src');
  // Another pane becomes active: its folder is the current one.
  await page.getByRole('listbox', { name: '패널 2 파일 목록' }).click();
  await expect(current(page)).toHaveText('Alpha');
  await item(page, 'docs').click();
  await expect(address(page, 2)).toHaveValue('C:\\Alpha\\docs');
  await expect(address(page, 1)).toHaveValue('C:\\Alpha\\src');
  // Moving inside the pane opens the folders above the new one.
  await address(page, 2).fill('C:\\Alpha\\src\\app\\ui');
  await address(page, 2).press('Enter');
  await expect(current(page)).toHaveText('ui');
  expect(await names(page)).toEqual(['Alpha', 'docs', 'src', 'app', 'ui', 'lib']);
});

test('the keyboard moves, opens, closes and chooses', async ({ page }) => {
  await openTree(page);
  const cursor = async () => { const id = await tree(page).getAttribute('aria-activedescendant'); return page.locator(`[id="${id}"] .tree-name`).textContent(); };
  expect(await cursor()).toBe('Alpha');
  await page.keyboard.press('ArrowDown'); await page.keyboard.press('ArrowDown');
  expect(await cursor()).toBe('src');
  await page.keyboard.press('ArrowRight');
  await expect(item(page, 'app')).toBeVisible();
  await page.keyboard.press('ArrowRight');
  expect(await cursor()).toBe('app');
  // Moving alone changes nothing in the pane.
  await expect(address(page)).toHaveValue('C:\\Alpha');
  await page.keyboard.press('Enter');
  await expect(address(page)).toHaveValue('C:\\Alpha\\src\\app');
  await page.keyboard.press('ArrowLeft');
  expect(await cursor()).toBe('src');
  await page.keyboard.press('ArrowLeft');
  await expect(item(page, 'app')).toHaveCount(0);
  await page.keyboard.press('End'); expect(await cursor()).toBe('src');
  await page.keyboard.press('Home'); expect(await cursor()).toBe('Alpha');
});

test('a folder outside the project is shown below its drive', async ({ page }) => {
  // The project folder is shown twice here; React reports rows that share a key.
  const warnings: string[] = [];
  page.on('console', message => { if (message.type() === 'error') warnings.push(message.text()); });
  await openTree(page);
  await address(page).fill('C:\\Other\\deep');
  await address(page).press('Enter');
  await expect(current(page)).toHaveText('deep');
  expect(await names(page)).toEqual(['Alpha', 'docs', 'src', 'C:\\', 'Alpha', 'Beta', 'Other', 'deep']);
  expect(warnings).toEqual([]);
  await address(page).fill('C:\\Alpha\\docs');
  await address(page).press('Enter');
  await expect(current(page)).toHaveText('docs');
  expect(await names(page)).toEqual(['Alpha', 'docs', 'src']);
});

test('F5 reads the open folders again, and sorting the pane does not', async ({ page }) => {
  await openTree(page);
  await setFeatureFolder(page, 'C:\\Alpha', [folder('docs'), folder('new'), folder('src')]);
  await tree(page).press('F5');
  await expect(item(page, 'new')).toBeVisible();
  // The pane lists its folder again too.
  await expect(page.getByRole('listbox', { name: '패널 1 파일 목록' }).getByTitle('new', { exact: true })).toBeVisible();
  await expect.poll(async () => { const before = (await reads(page)).length; await page.waitForTimeout(200); return (await reads(page)).length - before; }).toBe(0);
  const before = (await reads(page)).length;
  await page.getByRole('button', { name: /^크기/ }).first().click();
  await page.waitForTimeout(300);
  expect((await reads(page)).length).toBe(before);
});

test('an unreadable folder says so on its row and one that never answers can be cancelled', async ({ page }) => {
  await openTree(page, { treeFaults: { 'C:\\Alpha\\docs': 'access_denied', 'C:\\Alpha\\src': 'never' } });
  await item(page, 'docs').locator('.tree-arrow').click();
  await expect(item(page, 'docs').locator('.tree-note')).toHaveText('이 폴더를 읽을 권한이 없습니다.');
  await item(page, 'src').locator('.tree-arrow').click();
  await expect(item(page, 'src').locator('.tree-note')).toHaveText('읽는 중…');
  await tree(page).press('Escape');
  await expect(item(page, 'src').locator('.tree-note')).toHaveCount(0);
  expect(await featureCalls(page, 'cancel_tree_read')).toHaveLength(1);
});

test('visibility and width are kept for each project, and not in its files, and come back', async ({ page }) => {
  await openTree(page);
  const splitter = page.getByRole('separator', { name: '폴더 트리 폭' });
  await expect(splitter).toHaveAttribute('aria-valuenow', '240');
  const box = (await splitter.boundingBox())!;
  await page.mouse.move(box.x + 1, box.y + 200); await page.mouse.down(); await page.mouse.move(box.x + 81, box.y + 200, { steps: 4 }); await page.mouse.up();
  const width = Number(await splitter.getAttribute('aria-valuenow'));
  expect(Math.abs(width - 321)).toBeLessThanOrEqual(2);
  expect(Math.abs((await page.locator('.folder-tree').boundingBox())!.width - width)).toBeLessThanOrEqual(1);
  await splitter.press('ArrowRight');
  await expect(splitter).toHaveAttribute('aria-valuenow', String(width + 8));
  // 2.0.x refuses a project file with trees in it, so they stay in the app's own settings.
  expect(await page.evaluate(() => localStorage.getItem('projectpane.trees.v1.alpha'))).toBe(JSON.stringify([{ id: 'tree-window', placement: { kind: 'window' }, visible: true, width: width + 8 }]));
  // Each project has its own: Beta has not shown one.
  const projects = page.getByRole('tablist', { name: '프로젝트', exact: true });
  await projects.getByRole('tab', { name: 'Beta', exact: true }).click();
  await expect(page.locator('.folder-tree')).toHaveCount(0);
  await projects.getByRole('tab', { name: 'Alpha', exact: true }).click();
  await expect(splitter).toHaveAttribute('aria-valuenow', String(width + 8));
  await expect(item(page, 'src')).toBeVisible();
  expect((await sessions(page)).every(trees => trees === null)).toBe(true);
  // The next start, too.
  await page.reload();
  await expect(splitter).toHaveAttribute('aria-valuenow', String(width + 8));
});

test('a tree 2.1.0 saved with the project is taken over once and leaves the project file', async ({ page }) => {
  const saved = [{ id: 'tree-window', placement: { kind: 'window' }, visible: true, width: 300 }];
  await page.addInitScript(trees => { Reflect.set(window, 'savedTrees', trees); }, saved);
  await open(page, {}, true);
  const splitter = page.getByRole('separator', { name: '폴더 트리 폭' });
  await expect(splitter).toHaveAttribute('aria-valuenow', '300');
  await page.keyboard.press('Control+Shift+E');
  await expect(tree(page)).toHaveCount(0);
  // The next save leaves them out, and the app's own setting counts from now on.
  await page.getByRole('button', { name: '2패널', exact: true }).click();
  await expect.poll(async () => (await sessions(page)).length).toBeGreaterThan(0);
  expect((await sessions(page)).every(trees => trees === null)).toBe(true);
  await page.reload();
  await expect(page.getByRole('listbox', { name: '패널 1 파일 목록' })).toBeVisible();
  await expect(tree(page)).toHaveCount(0);
});

test('a copy of a project shows the tree like the original, and restoring a preset leaves it as it is', async ({ page }) => {
  await openTree(page);
  const project = page.getByRole('tablist', { name: '프로젝트', exact: true }).getByRole('tab', { selected: true });
  await projectAction(page, '복제');
  await page.getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill('Alpha copy');
  await page.getByRole('button', { name: '복제하기', exact: true }).click();
  await expect(project).toContainText('Alpha copy');
  await expect(tree(page)).toBeVisible();
  await projectAction(page, '현재 상태를 프리셋으로 저장');
  await page.getByRole('button', { name: '프리셋 저장하기', exact: true }).click();
  await expect(page.locator('dialog[open]')).toHaveCount(0);
  await page.keyboard.press('Control+Shift+E');
  await expect(tree(page)).toHaveCount(0);
  await projectAction(page, '프리셋 복원');
  await page.getByRole('button', { name: '복원하기', exact: true }).click();
  await expect(page.locator('dialog[open]')).toHaveCount(0);
  await expect(tree(page)).toHaveCount(0);
});

test('the menu, the palette and its own button show and hide it, and hiding ends its worker', async ({ page }) => {
  await open(page);
  await page.getByRole('button', { name: '더 보기' }).click();
  await page.getByRole('menuitem', { name: '폴더 트리 표시' }).click();
  await expect(tree(page)).toBeFocused();
  await expect(item(page, 'src')).toBeVisible();
  await page.getByRole('button', { name: '폴더 트리 숨기기' }).click();
  await expect(tree(page)).toHaveCount(0);
  await expect(page.getByRole('listbox', { name: '패널 1 파일 목록' })).toBeFocused();
  expect(await featureCalls(page, 'close_tree')).toHaveLength(1);
  await page.keyboard.press('Control+Shift+P');
  await page.keyboard.type('폴더 트리');
  await page.keyboard.press('Enter');
  await expect(item(page, 'src')).toBeVisible();
});

test('a folder with very many folders draws only the rows in view', async ({ page }) => {
  const many = Array.from({ length: 10_050 }, (_, index) => folder(`d${String(index).padStart(5, '0')}`));
  await openTree(page, { folders: { ...FOLDERS, 'C:\\Alpha\\src': many } });
  await item(page, 'src').locator('.tree-arrow').click();
  await expect(item(page, 'src').locator('.tree-note')).toHaveText('처음 10,000개만 표시');
  await tree(page).press('End');
  await expect(item(page, 'd09999')).toBeVisible();
  expect(await tree(page).getByRole('treeitem').count()).toBeLessThan(80);
});
