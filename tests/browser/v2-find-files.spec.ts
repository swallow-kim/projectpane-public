import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { featureCalls, installFeatures, searchGoesOn, type FeatureOptions } from './v2-feature-fixture';
import { findButton } from './v2-ui-fixture';

// The palette's "Find files" mode: file name search under the open project's folder.

const TREE: FeatureOptions['folders'] = {
  'C:\\Alpha': [{ name: 'src', kind: 'folder' }, { name: 'docs', kind: 'folder' }, { name: 'node_modules', kind: 'folder' }, { name: 'report.txt' }, { name: 'README.md' }],
  'C:\\Alpha\\src': [{ name: 'reports', kind: 'folder' }, { name: 'main.ts' }, { name: 'report-view.tsx' }],
  'C:\\Alpha\\src\\reports': [{ name: '보고서 Report.docx' }],
  'C:\\Alpha\\docs': [{ name: 'Annual Report.pdf' }],
  'C:\\Alpha\\node_modules': [{ name: 'report-lib.js' }],
};
async function open(page: Page, options: FeatureOptions = {}, ephemeral = false) {
  await installProjects(page, ephemeral);
  await installFeatures(page, { folders: TREE, ...options });
  await page.goto('/');
  if (ephemeral) { await expect(address(page, 1)).toHaveValue('C:\\Temporary'); return; }
  await expect(page.getByRole('tablist', { name: /^(프로젝트|Projects)$/ }).getByRole('tab', { name: 'Alpha', exact: true })).toBeEnabled();
  await go(page, 1, 'C:\\Alpha');
}
// The fixture project opens on a folder that does not exist; the specs work in its root.
async function go(page: Page, number: number, path: string) {
  await address(page, number).fill(path);
  await address(page, number).press('Enter');
  await expect(pane(page, number).locator('.file-row').first()).toBeVisible();
}
const pane = (page: Page, number: number) => page.getByRole('region', { name: new RegExp(`^(패널|Pane) ${number}$`) });
const address = (page: Page, number: number) => page.getByRole('textbox', { name: new RegExp(`^(패널 ${number} 주소|Pane ${number} address)$`) });
const palette = (page: Page) => page.getByRole('dialog', { name: /^(빠른 이동과 명령|Quick navigation and commands)$/ });
const field = (page: Page) => palette(page).getByRole('combobox', { name: /^(파일 이름 검색|Search file names)$/ });
const found = (page: Page) => palette(page).getByRole('listbox', { name: /^(찾은 파일|Files found)$/ }).getByRole('option');
const status = (page: Page) => palette(page).locator('.find-status');
const names = (page: Page) => found(page).locator('.find-name').allTextContents();

test('Ctrl+Shift+F and the switch at the top open the find mode; results arrive as the search runs', async ({ page }) => {
  await open(page, { search: { step: 2, held: true } });
  // The top bar button still opens the palette in its "go to" mode; the switch is two tabs with their shortcuts.
  await findButton(page).click();
  const modes = palette(page).getByRole('tablist', { name: '찾을 대상', exact: true });
  await expect(modes.getByRole('tab', { name: /^이동/ })).toHaveAttribute('aria-selected', 'true');
  await expect(modes.getByRole('tab', { name: /^이동/ })).toContainText('Ctrl+Shift+P');
  await expect(modes.getByRole('tab', { name: /^파일 찾기/ })).toContainText('Ctrl+Shift+F');
  // The switch is reachable with Tab from the field, and the arrow keys change the mode.
  await page.keyboard.press('Shift+Tab');
  await expect(modes.getByRole('tab', { name: /^이동/ })).toBeFocused();
  await page.keyboard.press('ArrowRight');
  await expect(modes.getByRole('tab', { name: /^파일 찾기/ })).toHaveAttribute('aria-selected', 'true');
  await expect(field(page)).toBeVisible();
  await page.keyboard.press('Control+Shift+P');
  await expect(palette(page).getByRole('combobox', { name: '빠른 이동 검색', exact: true })).toBeFocused();
  await page.keyboard.press('Control+Shift+F');
  await expect(field(page)).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(palette(page)).toHaveCount(0);

  await page.keyboard.press('Control+Shift+F');
  await expect(field(page)).toBeFocused();
  await expect(palette(page).locator('p').filter({ hasText: '제외:' })).toHaveText(/제외: \.git, node_modules, target, dist, \.venv, __pycache__$/);
  await expect(status(page)).toHaveText(/이름의 일부를 입력하세요/);
  // One character is not searched; one with a wildcard is.
  await field(page).fill('r');
  await expect(status(page)).toHaveText(/두 글자 이상 입력하세요/);
  await page.waitForTimeout(400);
  expect(await featureCalls(page, 'start_name_search')).toHaveLength(0);
  await field(page).fill('report');
  // Matches come in while the search still runs.
  await expect(status(page)).toHaveText(/^찾는 중… \d+개 확인 · 2개 찾음$/);
  await expect(found(page)).toHaveCount(2);
  await searchGoesOn(page);
  await expect(status(page)).toHaveText('5개 찾음');
  // node_modules is excluded, so its report-lib.js is not found.
  expect(await names(page)).toEqual(['report.txt', 'Annual Report.pdf', 'reports', 'report-view.tsx', '보고서 Report.docx']);
  const starts = await featureCalls(page, 'start_name_search');
  expect(starts).toHaveLength(1);
  expect(starts[0]!.request).toMatchObject({ root: 'C:\\Alpha', query: 'report', exclude: ['.git', 'node_modules', 'target', 'dist', '.venv', '__pycache__'] });
  // The matched part is heavier, not only colored; the folder is shown relative to the project.
  const mark = found(page).nth(1).locator('mark');
  await expect(mark).toHaveText('Report');
  expect(Number(await mark.evaluate(element => getComputedStyle(element).fontWeight))).toBeGreaterThanOrEqual(600);
  await expect(found(page).nth(1).locator('.find-folder')).toHaveText('docs');
  await expect(found(page).nth(4).locator('.find-folder')).toHaveText('src\\reports');
  await expect(found(page).nth(0).locator('.find-folder')).toHaveText('프로젝트 폴더');
});

test('typing again replaces the search and a late answer of the old one is ignored', async ({ page }) => {
  await open(page, { search: { startDelayMs: { report: 900 } } });
  await page.keyboard.press('Control+Shift+F');
  await field(page).fill('report');
  await expect.poll(async () => (await featureCalls(page, 'start_name_search')).length).toBe(1);
  await field(page).fill('main');
  await expect(status(page)).toHaveText('1개 찾음');
  expect(await names(page)).toEqual(['main.ts']);
  // The old search answers now, with five valid matches of its own.
  await page.waitForTimeout(1100);
  expect(await names(page)).toEqual(['main.ts']);
  await expect(status(page)).toHaveText('1개 찾음');
  const starts = await featureCalls(page, 'start_name_search') as { request: { identity: { generation: number } } }[];
  expect(starts).toHaveLength(2);
  expect(starts[1]!.request.identity.generation).toBeGreaterThan(starts[0]!.request.identity.generation);
});

test('a search stopped by a limit says so plainly, and 2,000 results stay a short list of rows', async ({ page }) => {
  await open(page, { folders: { ...TREE, 'C:\\Alpha\\docs': { generate: 2500, prefix: 'note-' } }, search: { step: 256, skippedDirectories: 3 } });
  await page.keyboard.press('Control+Shift+F');
  await field(page).fill('note-');
  await expect(status(page)).toHaveText('2,000개 찾음 · 결과가 2,000개에 이르러 검색을 일찍 멈췄습니다. 결과는 일부입니다. · 읽지 못한 폴더 3개');
  await expect(status(page)).toHaveAttribute('data-level', 'warn');
  // Only the rows in view are in the document.
  expect(await found(page).count()).toBeLessThan(60);
  await page.keyboard.press('End');
  await expect(found(page).last()).toHaveAttribute('aria-posinset', '2000');
  await expect(found(page).last()).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Home');
  await expect(found(page).first()).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('PageDown');
  expect(Number(await palette(page).locator('.find-row[aria-selected=true]').getAttribute('aria-posinset'))).toBeGreaterThan(5);
});

test('the field names no row that was scrolled away', async ({ page }) => {
  await open(page, { folders: { ...TREE, 'C:\\Alpha\\docs': { generate: 500, prefix: 'note-' } } });
  await page.keyboard.press('Control+Shift+F');
  await field(page).fill('note-');
  await expect(status(page)).toHaveText('500개 찾음');
  const named = () => field(page).getAttribute('aria-activedescendant');
  const isThere = async () => { const id = await named(); return id === null || await page.evaluate(id => document.getElementById(id) !== null, id); };
  expect(await named()).toMatch(/-found-0$/);
  await palette(page).getByRole('listbox', { name: '찾은 파일' }).evaluate(list => { list.scrollTop = list.scrollHeight; });
  await expect(found(page).last()).toHaveAttribute('aria-posinset', '500');
  expect(await isThere()).toBe(true);
  expect(await named()).toBeNull();
  // The keys go on from the row that was chosen.
  await field(page).press('ArrowDown');
  await expect(palette(page).locator('.find-row[aria-selected=true]')).toHaveAttribute('aria-posinset', '2');
  expect(await named()).toMatch(/-found-1$/);
});

test('the switch at the top does not take the focus back when the next key was faster', async ({ page }) => {
  await open(page);
  await page.keyboard.press('Control+Shift+P');
  await page.evaluate(() => { const frame = window.requestAnimationFrame.bind(window); window.requestAnimationFrame = run => window.setTimeout(() => frame(run), 200); });
  await page.keyboard.press('Shift+Tab');
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('Control+Shift+P');
  const go = palette(page).getByRole('combobox', { name: '빠른 이동 검색', exact: true });
  await expect(go).toBeFocused();
  await page.waitForTimeout(500);
  await expect(go).toBeFocused();
  // Without another key the chosen tab has it.
  await page.keyboard.press('Shift+Tab');
  await page.keyboard.press('ArrowRight');
  await expect(palette(page).getByRole('tab', { name: /^파일 찾기/ })).toBeFocused();
});

test('a search that stops after checking too many items names that limit, and an error uses the common fault text', async ({ page }) => {
  await open(page, { search: { visitedLimit: 4, faults: { main: 'access_denied' } } });
  await page.keyboard.press('Control+Shift+F');
  await field(page).fill('report');
  await expect(status(page)).toHaveText(/찾음 · 항목 50,000개를 확인한 뒤 검색을 일찍 멈췄습니다\. 결과는 일부입니다\.$/);
  await field(page).fill('main');
  await expect(palette(page).getByRole('alert')).toHaveText(/\S/);
  await expect(status(page)).toHaveAttribute('data-level', 'warn');
});

test('closing the palette cancels the search', async ({ page }) => {
  await open(page, { search: { step: 1, held: true } });
  await page.keyboard.press('Control+Shift+F');
  await field(page).fill('report');
  await expect(status(page)).toHaveText(/^찾는 중… \d+개 확인/);
  expect(await featureCalls(page, 'cancel_name_search')).toHaveLength(0);
  await page.keyboard.press('Escape');
  await expect(palette(page)).toHaveCount(0);
  const [start] = await featureCalls(page, 'start_name_search') as { request: { identity: unknown } }[];
  await expect.poll(() => featureCalls(page, 'cancel_name_search')).toEqual([{ request: { identity: start!.request.identity } }]);
  // Nothing is read for a search that was cancelled.
  const reads = (await featureCalls(page, 'read_name_search')).length;
  await page.waitForTimeout(700);
  expect((await featureCalls(page, 'read_name_search')).length).toBeLessThanOrEqual(reads + 1);
});

test('Enter opens the folder of the match in the active pane and selects it; Ctrl+Enter opens a matched folder', async ({ page }) => {
  await open(page);
  await page.getByRole('button', { name: '2패널', exact: true }).click();
  await go(page, 2, 'C:\\Alpha');
  await pane(page, 2).locator('.file-row').first().click();
  await page.keyboard.press('Control+Shift+F');
  await field(page).fill('report');
  await expect(status(page)).toHaveText('5개 찾음');
  await page.keyboard.press('ArrowDown'); await page.keyboard.press('ArrowDown'); await page.keyboard.press('ArrowDown');
  await expect(found(page).nth(3)).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Enter');
  await expect(palette(page)).toHaveCount(0);
  // The active pane was pane 2; pane 1 stays where it was.
  await expect(address(page, 2)).toHaveValue('C:\\Alpha\\src');
  await expect(address(page, 1)).toHaveValue('C:\\Alpha');
  const selected = pane(page, 2).locator('.file-row[aria-selected=true]');
  await expect(selected).toHaveCount(1);
  await expect(selected.locator('.file-name')).toHaveText('report-view.tsx');
  await expect(pane(page, 2).getByRole('listbox').first()).toBeFocused();
  await expect(pane(page, 2).locator('.selection-status')).toHaveText(/1개 선택/);

  // A matched folder: Enter opens its parent with the folder selected.
  await page.keyboard.press('Control+Shift+F');
  await field(page).fill('reports');
  await expect(status(page)).toHaveText('1개 찾음');
  await page.keyboard.press('Enter');
  await expect(address(page, 2)).toHaveValue('C:\\Alpha\\src');
  await expect(pane(page, 2).locator('.file-row[aria-selected=true] .file-name')).toHaveText('reports');
  // Ctrl+Enter opens the folder itself.
  await page.keyboard.press('Control+Shift+F');
  await field(page).fill('reports');
  await expect(status(page)).toHaveText('1개 찾음');
  await page.keyboard.press('Control+Enter');
  await expect(address(page, 2)).toHaveValue('C:\\Alpha\\src\\reports');
  await expect(pane(page, 2).locator('.file-row .file-name')).toHaveText(['보고서 Report.docx']);

  // A match in the folder the pane already shows is selected there, even when a name filter hides it.
  await page.getByRole('searchbox', { name: '패널 1 이름 필터', exact: true }).fill('src');
  await expect(pane(page, 1).locator('.file-row')).toHaveCount(1);
  await pane(page, 1).locator('.file-row').first().click();
  await page.keyboard.press('Control+Shift+F');
  await field(page).fill('readme');
  await expect(status(page)).toHaveText('1개 찾음');
  await found(page).first().click();
  await expect(address(page, 1)).toHaveValue('C:\\Alpha');
  await expect(pane(page, 1).locator('.file-row[aria-selected=true] .file-name')).toHaveText('README.md');
  await expect(page.getByRole('searchbox', { name: '패널 1 이름 필터', exact: true })).toHaveValue('');
  await expect(pane(page, 1).locator('.file-row')).toHaveCount(5);
});

test('without an open project the find mode is disabled and says why', async ({ page }) => {
  await open(page, {}, true);
  await page.keyboard.press('Control+Shift+F');
  await expect(field(page)).toBeDisabled();
  await expect(palette(page).locator('.find-unavailable')).toHaveText(/열린 프로젝트가 없어 파일을 찾을 수 없습니다/);
  await expect(palette(page).getByRole('tab', { name: /^파일 찾기/ })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(palette(page)).toHaveCount(0);
  expect(await featureCalls(page, 'start_name_search')).toHaveLength(0);
});

test('the find mode in English', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('projectpane.language.v1', 'en'));
  await open(page, { folders: { ...TREE, 'C:\\Alpha\\docs': { generate: 2500, prefix: 'note-' } }, search: { step: 256, skippedDirectories: 1 } });
  await page.keyboard.press('Control+Shift+F');
  const modes = palette(page).getByRole('tablist', { name: 'What to find', exact: true });
  await expect(modes.getByRole('tab', { name: /^Find files/ })).toHaveAttribute('aria-selected', 'true');
  await expect(modes.getByRole('tab', { name: /^Go to/ })).toBeVisible();
  await expect(palette(page).locator('p').filter({ hasText: 'Excluded:' })).toHaveText(/Excluded: \.git, node_modules, target, dist, \.venv, __pycache__$/);
  await expect(status(page)).toHaveText('Type part of a file or folder name. * and ? are wildcards.');
  await field(page).fill('x');
  await expect(status(page)).toHaveText('Type at least 2 characters, or 1 with * or ?.');
  await field(page).fill('rep*');
  await expect(status(page)).toHaveText('3 found · 1 folder could not be read');
  await expect(found(page).first().locator('.find-folder')).toHaveText('Project folder');
  await field(page).fill('note-');
  await expect(status(page)).toHaveText('2,000 found · The search stopped early at 2,000 results. The results are partial. · 1 folder could not be read');
});
