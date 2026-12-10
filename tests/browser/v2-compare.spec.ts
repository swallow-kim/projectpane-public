import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { featureCalls, installFeatures, setFeatureFolder, type FeatureOptions } from './v2-feature-fixture';
import { findButton, moreButton } from './v2-ui-fixture';

// "Compare two panes": marks on the entries that differ between the folders two panes show.

const T = 1_765_000_000_000;
const LEFT = 'C:\\Alpha\\left', RIGHT = 'C:\\Alpha\\right';
const FOLDERS: NonNullable<FeatureOptions['folders']> = {
  'C:\\Alpha': [{ name: 'left', kind: 'folder' }, { name: 'right', kind: 'folder' }, { name: 'notes.txt' }],
  [LEFT]: [{ name: 'shared', kind: 'folder' }, { name: 'Mixed', kind: 'folder' }, { name: 'CASE.TXT', modifiedAtMs: T, sizeBytes: 10 }, { name: 'newer.txt', modifiedAtMs: T + 60_000, sizeBytes: 10 },
    { name: 'only-left.txt', modifiedAtMs: T }, { name: 'same.txt', modifiedAtMs: T, sizeBytes: 10 }, { name: 'size.txt', modifiedAtMs: T, sizeBytes: 10 }],
  [RIGHT]: [{ name: 'shared', kind: 'folder' }, { name: 'case.txt', modifiedAtMs: T + 2_000, sizeBytes: 10 }, { name: 'mixed', modifiedAtMs: T, sizeBytes: 1 }, { name: 'newer.txt', modifiedAtMs: T, sizeBytes: 99 },
    { name: 'only-right.txt', modifiedAtMs: T }, { name: 'same.txt', modifiedAtMs: T, sizeBytes: 10 }, { name: 'size.txt', modifiedAtMs: T + 1_000, sizeBytes: 99 }],
};
const LAYOUT = { 1: /^(1패널|1 pane)$/, 2: /^(2패널|2 panes)$/, 3: /^(3패널 \(긴 패널 왼쪽\)|3 panes \(tall left\))$/, 4: /^(4패널|4 panes)$/ } as const;
const pane = (page: Page, number: number) => page.getByRole('region', { name: new RegExp(`^(패널|Pane) ${number}$`) });
const address = (page: Page, number: number) => page.getByRole('textbox', { name: new RegExp(`^(패널 ${number} 주소|Pane ${number} address)$`) });
const strip = (page: Page, number: number) => pane(page, number).locator('.compare-strip');
const status = (page: Page, number: number) => strip(page, number).locator('.compare-status');
const row = (page: Page, number: number, name: string) => pane(page, number).locator('.file-row').filter({ has: page.locator(`.file-name[title="${name}"]`) });
const badge = (page: Page, number: number, name: string) => row(page, number, name).locator('.compare-badge');
async function go(page: Page, number: number, path: string) {
  await address(page, number).fill(path);
  await address(page, number).press('Enter');
  await expect(address(page, number)).toHaveValue(path);
  await expect(pane(page, number).locator('.pane-status [role=status]').first()).toHaveText(/^(조회 완료|Loaded)/);
}
async function open(page: Page, layout: 1 | 2 | 3 | 4 = 2, folders: FeatureOptions['folders'] = FOLDERS) {
  await installProjects(page);
  await installFeatures(page, { folders });
  await page.goto('/');
  await expect(page.getByRole('tablist', { name: /^(프로젝트|Projects)$/ }).getByRole('tab', { name: 'Alpha', exact: true })).toBeEnabled();
  await page.getByRole('button', { name: LAYOUT[layout] }).click();
  await go(page, 1, LEFT);
  if (layout >= 2) await go(page, 2, RIGHT);
}
const menuItem = (page: Page, name: RegExp) => page.getByRole('menu', { name: /^(더 보기|More)$/ }).getByRole('menuitem', { name });
const marks = (page: Page, number: number) => pane(page, number).locator('.file-name[data-compare]').evaluateAll(cells => cells.map(cell => `${cell.getAttribute('title')}:${cell.getAttribute('data-compare')}`).sort());

test('marks what differs in both panes, counts it in each pane and selects the differing entries', async ({ page }) => {
  await open(page);
  await expect(page.locator('.compare-strip')).toHaveCount(0);
  await expect(page.locator('.compare-badge')).toHaveCount(0);
  await pane(page, 1).locator('.file-row').first().click();
  await moreButton(page).click();
  await expect(menuItem(page, /두 패널 비교 켜기/)).toContainText('Ctrl+Shift+D');
  await menuItem(page, /두 패널 비교 켜기/).click();
  await expect(status(page, 1)).toHaveText('B와 비교 중 · 다름 4개');
  await expect(status(page, 2)).toHaveText('A와 비교 중 · 다름 3개');
  expect(await marks(page, 1)).toEqual(['Mixed:kind', 'newer.txt:newer', 'only-left.txt:only', 'size.txt:size']);
  expect(await marks(page, 2)).toEqual(['mixed:kind', 'only-right.txt:only', 'size.txt:size']);
  // Names are compared without case; two seconds apart is the same time; a folder in both has no mark.
  await expect(badge(page, 1, 'CASE.TXT')).toHaveCount(0);
  await expect(badge(page, 2, 'case.txt')).toHaveCount(0);
  await expect(badge(page, 1, 'shared')).toHaveCount(0);
  // Only the later of two files is "newer".
  await expect(badge(page, 2, 'newer.txt')).toHaveCount(0);
  await expect(badge(page, 1, 'newer.txt')).toHaveText('더 최신');
  await expect(badge(page, 1, 'only-left.txt')).toHaveText('한쪽에만');
  await expect(badge(page, 2, 'size.txt')).toHaveText('크기 다름');
  await expect(badge(page, 2, 'mixed')).toHaveText('종류 다름');
  // A mark is words and an icon of its own shape, and the row's description, not part of its name.
  const shapes = await pane(page, 1).locator('.compare-badge').evaluateAll(badges => new Set(badges.map(item => item.querySelector('svg path')?.getAttribute('d'))).size);
  expect(shapes).toBe(4);
  await expect(badge(page, 1, 'only-left.txt')).toHaveAttribute('aria-hidden', 'true');
  await expect(row(page, 1, 'only-left.txt')).toHaveAttribute('aria-description', '한쪽에만');
  await expect(row(page, 1, 'same.txt')).not.toHaveAttribute('aria-description');
  await expect(pane(page, 1).getByRole('option', { name: /^only-left\.txt/ })).toHaveCount(1);
  expect(await row(page, 1, 'only-left.txt').evaluate(element => element.getAttribute('aria-label') ?? '')).not.toContain('한쪽에만');
  // The status bar is not used for it.
  await expect(page.getByRole('group', { name: '상태 표시줄', exact: true })).not.toContainText('비교');

  await strip(page, 2).getByRole('button', { name: '다른 항목만 선택', exact: true }).click();
  await expect(pane(page, 2).locator('.selection-status')).toHaveText(/3개 선택/);
  expect(await pane(page, 2).locator('.file-row[aria-selected=true] .file-name').evaluateAll(cells => cells.map(cell => cell.getAttribute('title')).sort())).toEqual(['mixed', 'only-right.txt', 'size.txt']);
  await expect(pane(page, 2).getByRole('listbox').first()).toBeFocused();
  await strip(page, 1).getByRole('button', { name: '다른 항목만 선택', exact: true }).click();
  await expect(pane(page, 1).locator('.selection-status')).toHaveText(/4개 선택/);

  await strip(page, 1).getByRole('button', { name: '비교 끄기', exact: true }).click();
  await expect(page.locator('.compare-strip')).toHaveCount(0);
  await expect(page.locator('.compare-badge')).toHaveCount(0);
  await expect(page.locator('.file-row[aria-description]')).toHaveCount(0);
  // The selection made from the marks stays.
  await expect(pane(page, 1).locator('.selection-status')).toHaveText(/4개 선택/);
});

test('the shortcut and the palette command toggle it; it follows navigation, refresh and the name filter', async ({ page }) => {
  await open(page);
  await pane(page, 1).locator('.file-row').first().click();
  await page.keyboard.press('Control+Shift+D');
  await expect(status(page, 1)).toHaveText('B와 비교 중 · 다름 4개');
  await page.keyboard.press('Control+Shift+D');
  await expect(page.locator('.compare-strip')).toHaveCount(0);
  await findButton(page).click();
  const palette = page.getByRole('dialog', { name: '빠른 이동과 명령', exact: true });
  await palette.getByRole('combobox', { name: '빠른 이동 검색', exact: true }).fill('두 패널 비교');
  await expect(palette.getByRole('option', { name: /두 패널 비교 켜기/ })).toContainText('Ctrl+Shift+D');
  await page.keyboard.press('Enter');
  await expect(status(page, 1)).toHaveText('B와 비교 중 · 다름 4개');

  // One pane goes to the folder the other shows: nothing differs.
  await go(page, 2, LEFT);
  await expect(status(page, 1)).toHaveText('B와 비교 중 · 다름 0개');
  await expect(status(page, 2)).toHaveText('A와 비교 중 · 다름 0개');
  await expect(page.locator('.compare-badge')).toHaveCount(0);
  await expect(strip(page, 1).getByRole('button', { name: '다른 항목만 선택', exact: true })).toBeDisabled();
  await go(page, 2, RIGHT);
  await expect(status(page, 2)).toHaveText('A와 비교 중 · 다름 3개');

  // The folder changes on disk and the pane is refreshed.
  await setFeatureFolder(page, RIGHT, [...(FOLDERS[RIGHT] as []), { name: 'only-left.txt', modifiedAtMs: T }]);
  await pane(page, 2).locator('.file-row').first().click();
  await page.keyboard.press('F5');
  await expect(status(page, 1)).toHaveText('B와 비교 중 · 다름 3개');
  await expect(badge(page, 1, 'only-left.txt')).toHaveCount(0);

  // A name filter narrows what the pane shows, and the comparison is of what is shown.
  await page.getByRole('searchbox', { name: '패널 1 이름 필터', exact: true }).fill('size');
  await expect(status(page, 1)).toHaveText('B와 비교 중 · 다름 1개');
  expect(await marks(page, 1)).toEqual(['size.txt:size']);
});

test('turns off by itself when the layout hides one of its panes, and is not kept across a reload', async ({ page }) => {
  await open(page);
  await page.keyboard.press('Control+Shift+D');
  await expect(page.locator('.compare-strip')).toHaveCount(2);
  await page.getByRole('button', { name: LAYOUT[1] }).click();
  await expect(page.locator('.compare-strip')).toHaveCount(0);
  await expect(page.locator('.compare-badge')).toHaveCount(0);
  await page.getByRole('button', { name: LAYOUT[2] }).click();
  await expect(pane(page, 2)).toBeVisible();
  await expect(page.locator('.compare-strip')).toHaveCount(0);
  await page.keyboard.press('Control+Shift+D');
  await expect(page.locator('.compare-strip')).toHaveCount(2);
  // More panes keep it: both compared panes are still shown.
  await page.getByRole('button', { name: LAYOUT[4] }).click();
  await expect(page.locator('.compare-strip')).toHaveCount(2);
  await page.reload();
  await expect(page.getByRole('tablist', { name: '프로젝트', exact: true }).getByRole('tab', { name: 'Alpha', exact: true })).toBeEnabled();
  await expect(page.locator('.compare-strip')).toHaveCount(0);
});

test('turns off when another project is opened', async ({ page }) => {
  await open(page);
  await page.keyboard.press('Control+Shift+D');
  await expect(page.locator('.compare-strip')).toHaveCount(2);
  await page.getByRole('tablist', { name: '프로젝트', exact: true }).getByRole('tab', { name: 'Beta', exact: true }).click();
  await expect(page.getByRole('tablist', { name: '프로젝트', exact: true }).getByRole('tab', { name: 'Beta', exact: true })).toHaveAttribute('aria-selected', 'true');
  await expect(page.locator('.compare-strip')).toHaveCount(0);
});

test('with three or four panes it compares the active pane with the one active before it, else the next pane', async ({ page }) => {
  await open(page, 4);
  await go(page, 3, RIGHT);
  // Pane 3 was active, then pane 1.
  await pane(page, 3).locator('.file-row').first().click();
  await pane(page, 1).locator('.file-row').first().click();
  await page.keyboard.press('Control+Shift+D');
  await expect(status(page, 1)).toHaveText('C와 비교 중 · 다름 4개');
  await expect(status(page, 3)).toHaveText('A와 비교 중 · 다름 3개');
  await expect(page.locator('.compare-strip')).toHaveCount(2);
  await expect(pane(page, 2).locator('.compare-badge')).toHaveCount(0);
  // The pair is fixed when it turns on: making another pane active does not move it.
  await pane(page, 2).locator('.file-row').first().click();
  await expect(strip(page, 1)).toBeVisible();
  await expect(strip(page, 2)).toHaveCount(0);
  await page.keyboard.press('Control+Shift+D');
  await expect(page.locator('.compare-strip')).toHaveCount(0);
  // Now pane 2 is active and pane 1 was before it.
  await page.keyboard.press('Control+Shift+D');
  await expect(status(page, 2)).toHaveText('A와 비교 중 · 다름 3개');
  await expect(status(page, 1)).toHaveText('B와 비교 중 · 다름 4개');
  await page.keyboard.press('Control+Shift+D');
  // The pane active before is hidden by a three-pane layout: the next visible pane is taken.
  await go(page, 4, LEFT);
  await pane(page, 4).locator('.file-row').first().click();
  await pane(page, 3).locator('.file-row').first().click();
  await page.getByRole('button', { name: LAYOUT[3] }).click();
  await expect(pane(page, 4)).toBeHidden();
  await page.keyboard.press('Control+Shift+D');
  await expect(status(page, 3)).toHaveText('A와 비교 중 · 다름 3개');
  await expect(status(page, 1)).toHaveText('C와 비교 중 · 다름 4개');
  await expect(strip(page, 2)).toHaveCount(0);
});

test('a new window with three panes and no earlier active pane compares the active pane with the next one', async ({ page }) => {
  await open(page, 3);
  await page.keyboard.press('Control+Shift+D');
  await expect(status(page, 1)).toHaveText(/^B와 비교 중/);
  await expect(status(page, 2)).toHaveText(/^A와 비교 중/);
  await expect(strip(page, 3)).toHaveCount(0);
});

test('with one pane it is disabled and says why', async ({ page }) => {
  await open(page, 1);
  await moreButton(page).click();
  const item = menuItem(page, /두 패널 비교 켜기/);
  await expect(item).toBeDisabled();
  await expect(item).toContainText('패널 2개 이상 필요');
  await expect(item).toHaveAttribute('title', '패널이 둘 이상 보일 때 사용할 수 있습니다');
  await page.keyboard.press('Escape');
  await page.keyboard.press('Control+Shift+D');
  await expect(page.locator('.compare-strip')).toHaveCount(0);
  await findButton(page).click();
  const palette = page.getByRole('dialog', { name: '빠른 이동과 명령', exact: true });
  await palette.getByRole('combobox', { name: '빠른 이동 검색', exact: true }).fill('두 패널 비교');
  const option = palette.getByRole('option', { name: /두 패널 비교 켜기/ });
  await expect(option).toHaveAttribute('aria-disabled', 'true');
  await expect(option).toContainText('패널이 둘 이상 보일 때 사용할 수 있습니다');
  await page.keyboard.press('Enter');
  await expect(palette).toBeVisible();
  await expect(page.locator('.compare-strip')).toHaveCount(0);
});

test('reads the rest of a folder only while compare is on, and does not compare a folder with more than 20,000 entries', async ({ page }) => {
  await open(page, 2, { ...FOLDERS, 'C:\\Alpha\\big-a': { generate: 20_000, prefix: 'file-' }, 'C:\\Alpha\\big-b': { generate: 20_000, prefix: 'file-' },
    'C:\\Alpha\\huge': { generate: 20_001, prefix: 'file-' }, 'C:\\Alpha\\mid-a': { generate: 400, prefix: 'file-' }, 'C:\\Alpha\\mid-b': { generate: 401, prefix: 'file-' } });
  await go(page, 1, 'C:\\Alpha\\mid-a');
  await go(page, 2, 'C:\\Alpha\\mid-b');
  await page.waitForTimeout(500);
  const deep = async () => (await featureCalls(page, 'read_listing') as { offset: number }[]).filter(call => call.offset >= 192).length;
  // Off: only the pages around the rows in view are ever read.
  expect(await deep()).toBe(0);
  await page.keyboard.press('Control+Shift+D');
  await expect(status(page, 2)).toHaveText('A와 비교 중 · 다름 1개');
  await expect(status(page, 1)).toHaveText('B와 비교 중 · 다름 0개');
  expect(await deep()).toBeGreaterThanOrEqual(8);
  await page.keyboard.press('Control+Shift+D');
  const after = await deep();
  await go(page, 1, 'C:\\Alpha\\mid-b');
  await go(page, 2, 'C:\\Alpha\\mid-a');
  await page.waitForTimeout(500);
  expect(await deep()).toBe(after);

  // Two folders of 20,000 entries are compared.
  await go(page, 1, 'C:\\Alpha\\big-a');
  await go(page, 2, 'C:\\Alpha\\big-b');
  const started = Date.now();
  await page.keyboard.press('Control+Shift+D');
  await expect(status(page, 1)).toHaveText('B와 비교 중 · 다름 0개', { timeout: 20_000 });
  test.info().annotations.push({ type: 'compare-20000', description: `${Date.now() - started} ms` });
  console.log(`compare of two 20,000-entry folders: ${Date.now() - started} ms`);
  // One more entry than the limit: no comparison, and nothing more is read for it.
  const before = (await featureCalls(page, 'read_listing')).length;
  await go(page, 2, 'C:\\Alpha\\huge');
  await expect(status(page, 1)).toHaveText('B와 비교 중 · 항목이 너무 많아 비교하지 않습니다');
  await expect(status(page, 2)).toHaveText('A와 비교 중 · 항목이 너무 많아 비교하지 않습니다');
  await expect(strip(page, 2).getByRole('button', { name: '다른 항목만 선택', exact: true })).toBeDisabled();
  await page.waitForTimeout(400);
  expect((await featureCalls(page, 'read_listing') as { offset: number }[]).slice(before).filter(call => call.offset >= 192)).toHaveLength(0);
});

test('compare in English', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('projectpane.language.v1', 'en'));
  await open(page);
  await moreButton(page).click();
  await menuItem(page, /Compare two panes/).click();
  await expect(status(page, 1)).toHaveText('Comparing with B · 4 differ');
  await expect(status(page, 2)).toHaveText('Comparing with A · 3 differ');
  await expect(badge(page, 1, 'only-left.txt')).toHaveText('only here');
  await expect(badge(page, 1, 'newer.txt')).toHaveText('newer');
  await expect(badge(page, 1, 'size.txt')).toHaveText('size differs');
  await expect(badge(page, 1, 'Mixed')).toHaveText('kind differs');
  await expect(row(page, 1, 'Mixed')).toHaveAttribute('aria-description', 'kind differs');
  await strip(page, 2).getByRole('button', { name: 'Select differing', exact: true }).click();
  await expect(pane(page, 2).locator('.selection-status')).toHaveText(/3 selected/);
  await moreButton(page).click();
  await menuItem(page, /Turn off compare two panes/).click();
  await expect(page.locator('.compare-strip')).toHaveCount(0);
  await page.getByRole('button', { name: LAYOUT[1] }).click();
  await moreButton(page).click();
  await expect(menuItem(page, /Compare two panes/)).toBeDisabled();
  await expect(menuItem(page, /Compare two panes/)).toContainText('needs two panes');
});
