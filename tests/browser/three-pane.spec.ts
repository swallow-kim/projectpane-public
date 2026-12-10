import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { projectAction } from './v2-ui-fixture';

const TALL_LEFT = '3패널 (긴 패널 왼쪽)', TALL_RIGHT = '3패널 (긴 패널 오른쪽)';
const projectTabs = (page: Page) => page.getByRole('tablist', { name: '프로젝트', exact: true });
const activeProject = (page: Page) => projectTabs(page).getByRole('tab', { selected: true });
const layoutButton = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const pane = (page: Page, number: number) => page.getByRole('region', { name: `패널 ${number}`, exact: true });
const address = (page: Page, number: number) => page.getByRole('textbox', { name: `패널 ${number} 주소` });
const columns = (page: Page) => page.getByRole('separator', { name: '좌우 패널 비율' });
const rows = (page: Page) => page.getByRole('separator', { name: '상하 패널 비율' });
type Box = { left: number; top: number; right: number; bottom: number; width: number; height: number };
// The grid and the visible panes by pane index, in viewport pixels.
const geometry = (page: Page) => page.locator('.panes').evaluate(grid => {
  const box = (element: Element) => { const { left, top, right, bottom, width, height } = element.getBoundingClientRect(); return { left, top, right, bottom, width, height }; };
  const workspace = grid.parentElement!;
  return { grid: box(grid), workspace: box(workspace), scrolls: workspace.scrollHeight > workspace.clientHeight || workspace.scrollWidth > workspace.clientWidth,
    panes: [...grid.querySelectorAll<HTMLElement>('[data-pane]')].filter(element => !element.hidden).map(element => ({ index: Number(element.dataset.pane), ...box(element) })) };
});
const near = (actual: number, expected: number, tolerance = 1.5) => expect(Math.abs(actual - expected), `${actual} is not near ${expected}`).toBeLessThanOrEqual(tolerance);
// Panes are apart by the splitter between them.
const GAP = 2;
// The tall pane (pane 1) fills the chosen column; panes 2 and 3 are stacked, 2 on top, in the other.
function expectThreePanes(found: Awaited<ReturnType<typeof geometry>>, side: 'left' | 'right') {
  expect(found.panes.map(item => item.index)).toEqual([0, 1, 2]);
  const { grid } = found, [tall, top, bottom] = found.panes as Box[];
  near(tall.top, grid.top); near(tall.bottom, grid.bottom);
  near(top.top, grid.top); near(bottom.bottom, grid.bottom); near(bottom.top, top.bottom + GAP);
  near(top.left, bottom.left); near(top.right, bottom.right);
  if (side === 'left') { near(tall.left, grid.left); near(top.left, tall.right + GAP); near(top.right, grid.right); }
  else { near(tall.right, grid.right); near(top.right, tall.left - GAP); near(top.left, grid.left); }
  near(tall.width + top.width, grid.width - GAP); near(top.height + bottom.height, grid.height - GAP);
}
const overlap = (a: Box, b: Box) => Math.max(0, Math.min(a.right, b.right) - Math.max(a.left, b.left)) * Math.max(0, Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top));

const runtimeErrors = new WeakMap<Page, string[]>();
test.beforeEach(async ({ page }) => {
  await page.route('**/favicon.ico', route => route.fulfill({ status: 204 }));
  const errors: string[] = [];
  runtimeErrors.set(page, errors);
  page.on('pageerror', error => errors.push(error.message));
  page.on('console', message => { if (message.type() === 'error') errors.push(message.text()); });
  // The watch service answers, as on the desktop: no notice arrives later and moves the workspace.
  await page.addInitScript(() => Reflect.set(window, 'p3Watch', { changed: [], unavailable: [] }));
});
test.afterEach(({ page }) => { expect(runtimeErrors.get(page)).toEqual([]); });

test('three panes put the tall pane at full height on the chosen side', async ({ page }) => {
  await installProjects(page);
  await page.goto('/');
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'alpha');
  for (const [name, other, side] of [[TALL_LEFT, TALL_RIGHT, 'left'], [TALL_RIGHT, TALL_LEFT, 'right']] as const) {
    await layoutButton(page, name).click();
    await expect(layoutButton(page, name)).toHaveAttribute('aria-pressed', 'true');
    await expect(layoutButton(page, other)).toHaveAttribute('aria-pressed', 'false');
    for (const count of ['1패널', '2패널', '4패널']) await expect(layoutButton(page, count)).toHaveAttribute('aria-pressed', 'false');
    await expect(page.getByRole('region', { name: /^패널 \d$/ })).toHaveCount(3);
    await expect(pane(page, 4)).toBeHidden();
    expectThreePanes(await geometry(page), side);
    // One splitter between the columns and one between the stacked panes, in the stacked column only.
    const found = await geometry(page), stacked = found.panes[1], column = (await columns(page).boundingBox())!, row = (await rows(page).boundingBox())!;
    await expect(columns(page)).toHaveAttribute('aria-orientation', 'vertical');
    await expect(rows(page)).toHaveAttribute('aria-orientation', 'horizontal');
    near(column.x + column.width / 2, side === 'left' ? stacked.left - GAP / 2 : stacked.right + GAP / 2); near(column.height, found.grid.height);
    near(row.x, stacked.left); near(row.width, stacked.width); near(row.y + row.height / 2, stacked.bottom + GAP / 2);
  }
  // The side is part of the saved session.
  await expect.poll(() => page.evaluate(() => { const saved = Reflect.get(window, 'p3Sessions').get('alpha')?.workspace; return saved && [saved.layout, saved.tallSide]; })).toEqual([3, 'right']);
});

test('both splitters resize three panes and the sizes survive a project switch, a reload and a preset', async ({ page }) => {
  await page.addInitScript(() => Reflect.set(window, 'p3PersistSessions', true));
  await installProjects(page);
  await page.goto('/');
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'alpha');
  await layoutButton(page, TALL_RIGHT).click();
  // Keyboard: the column splitter to 70% and the row splitter to 30%.
  await columns(page).focus(); await page.keyboard.press('End'); await page.keyboard.press('Shift+ArrowLeft');
  await expect(columns(page)).toHaveAttribute('aria-valuenow', '70');
  await rows(page).focus(); await page.keyboard.press('Home'); await page.keyboard.press('Shift+ArrowDown');
  await expect(rows(page)).toHaveAttribute('aria-valuenow', '30');
  // Pointer: drag the row splitter to 40% of the height.
  const before = await geometry(page), grip = (await rows(page).boundingBox())!;
  await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2); await page.mouse.down();
  await page.mouse.move(grip.x + grip.width / 2, before.grid.top + before.grid.height * .4, { steps: 4 }); await page.mouse.up();
  await expect(rows(page)).toHaveAttribute('aria-valuenow', '40');
  const sized = async () => {
    await expect(layoutButton(page, TALL_RIGHT)).toHaveAttribute('aria-pressed', 'true');
    await expect(columns(page)).toHaveAttribute('aria-valuenow', '70');
    await expect(rows(page)).toHaveAttribute('aria-valuenow', '40');
    const found = await geometry(page);
    expectThreePanes(found, 'right');
    // `columns` is the left column, here the stacked one; `rows` is the top stacked pane.
    near(found.panes[1].width, (found.grid.width - GAP) * .7, 2); near(found.panes[0].width, (found.grid.width - GAP) * .3, 2);
    near(found.panes[1].height, (found.grid.height - GAP) * .4, 2); near(found.panes[2].height, (found.grid.height - GAP) * .6, 2);
  };
  await sized();

  await projectTabs(page).getByRole('tab', { name: 'Beta', exact: true }).click();
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'beta');
  await expect(layoutButton(page, '2패널')).toHaveAttribute('aria-pressed', 'true');
  await expect(columns(page)).toHaveAttribute('aria-valuenow', '60');
  await projectTabs(page).getByRole('tab', { name: 'Alpha', exact: true }).click();
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'alpha');
  await sized();

  expect(await page.evaluate(() => Reflect.get(window, 'p3Sessions').get('alpha').workspace)).toMatchObject({ layout: 3, tallSide: 'right', columns: 70, rows: 40 });
  await page.reload();
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'alpha');
  expect((await page.evaluate(() => Reflect.get(window, 'p3Calls').filter((call: { command: string }) => call.command === 'load_project').map((call: { args: { request: unknown } }) => call.args.request))))
    .toEqual([{ projectId: 'alpha', source: 'session' }]);
  await sized();

  // The preset keeps the same layout and sizes.
  await projectAction(page, '현재 상태를 프리셋으로 저장');
  await page.getByRole('button', { name: '프리셋 저장하기', exact: true }).click();
  await expect(page.getByText('마지막 작업 상태 저장됨', { exact: true })).toBeVisible();
  await layoutButton(page, '2패널').click();
  await columns(page).focus(); await page.keyboard.press('Home');
  await expect(columns(page)).toHaveAttribute('aria-valuenow', '20');
  await projectAction(page, '프리셋 복원');
  await page.getByRole('button', { name: '복원하기', exact: true }).click();
  await sized();
});

test('panes that a layout hides keep their tabs', async ({ page }) => {
  await installProjects(page);
  await page.goto('/');
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'alpha');
  await layoutButton(page, '4패널').click();
  await pane(page, 3).getByRole('button', { name: '새 탭', exact: true }).click();
  for (let count = 0; count < 2; count++) await pane(page, 4).getByRole('button', { name: '새 탭', exact: true }).click();
  await address(page, 4).fill('C:\\Alpha\\four'); await address(page, 4).press('Enter');
  await expect(address(page, 4)).toHaveValue('C:\\Alpha\\four');
  const tabs = async (number: number) => pane(page, number).getByRole('tab').count();
  const three = await tabs(3), four = await tabs(4);
  expect([three, four]).toEqual([2, 3]);
  const stored = () => page.evaluate(() => { const saved = Reflect.get(window, 'p3Sessions').get('alpha')?.workspace; return saved && { layout: saved.layout, tallSide: saved.tallSide, activePane: saved.activePane, tabs: saved.panes.map((item: { tabs: unknown[] }) => item.tabs.length) }; });
  const saved = (await expect.poll(stored).toMatchObject({ layout: 4 }), await stored());

  await layoutButton(page, TALL_LEFT).click();
  await expect(pane(page, 4)).toBeHidden();
  expect(await tabs(3)).toBe(three);
  // The hidden pane is still saved with all its tabs, and the active pane is one the layout shows.
  await expect.poll(stored).toEqual({ ...saved, layout: 3, tallSide: 'left', activePane: 0 });
  for (const name of ['2패널', '1패널', TALL_RIGHT]) {
    await layoutButton(page, name).click();
    await expect(layoutButton(page, name)).toHaveAttribute('aria-pressed', 'true');
  }
  await expect.poll(stored).toEqual({ ...saved, layout: 3, tallSide: 'right', activePane: 0 });
  await expect(page.getByRole('region', { name: /^패널 \d$/ })).toHaveCount(3);
  expect(await tabs(3)).toBe(three);
  await layoutButton(page, '4패널').click();
  expect([await tabs(3), await tabs(4)]).toEqual([three, four]);
  await expect(address(page, 4)).toHaveValue('C:\\Alpha\\four');
});

test('F6 cycles the three visible panes and quick navigation lists only their tabs', async ({ page }) => {
  await page.goto('/');
  await page.waitForFunction(() => performance.getEntriesByName('projectpane-ui-ready').length > 0);
  const addresses = page.getByRole('textbox');
  await expect(addresses).toHaveCount(4);
  // The active pane is the one the next layout hides: it moves to the first pane.
  await addresses.nth(3).focus();
  await layoutButton(page, TALL_RIGHT).click();
  await expect(addresses).toHaveCount(3);
  await expect(address(page, 1)).toBeFocused();
  for (const number of [2, 3, 1, 2]) { await page.keyboard.press('F6'); await expect(address(page, number)).toBeFocused(); }
  for (const number of [1, 3, 2]) { await page.keyboard.press('Shift+F6'); await expect(address(page, number)).toBeFocused(); }

  await page.keyboard.press('Control+Shift+P');
  const results = page.getByRole('listbox', { name: '빠른 이동 결과' });
  await page.getByRole('combobox', { name: '빠른 이동 검색' }).fill('열린 탭');
  for (const number of [1, 2, 3]) await expect(results.getByRole('option').filter({ hasText: `패널 ${number} · ` }).first()).toBeVisible();
  await expect(results.getByRole('option').filter({ hasText: '패널 4 · ' })).toHaveCount(0);
  // Choosing a tab of the third pane makes that pane the active one.
  await results.getByRole('option').filter({ hasText: '패널 3 · ' }).first().click();
  await expect(results).toHaveCount(0);
  await expect(layoutButton(page, TALL_RIGHT)).toHaveAttribute('aria-pressed', 'true');
  await page.keyboard.press('F6');
  await expect(address(page, 1)).toBeFocused();
});

for (const [name, side] of [[TALL_LEFT, 'left'], [TALL_RIGHT, 'right']] as const) {
  test(`three panes with the tall pane on the ${side} fit the 800 by 560 minimum window`, async ({ page }) => {
    await page.setViewportSize({ width: 800, height: 560 });
    await installProjects(page, false, false, true, 40);
    await page.goto('/');
    await expect(activeProject(page)).toHaveAttribute('data-project-id', 'alpha');
    await layoutButton(page, name).click();
    await expect(page.getByRole('region', { name: /^패널 \d$/ })).toHaveCount(3);
    const found = await geometry(page);
    expectThreePanes(found, side);
    // Nothing is pushed out of the workspace or the window, and no two panes share pixels.
    expect(found.scrolls).toBe(false);
    for (const item of found.panes) {
      expect(item.left).toBeGreaterThanOrEqual(found.workspace.left - .5); expect(item.right).toBeLessThanOrEqual(Math.min(found.workspace.right, 800) + .5);
      expect(item.top).toBeGreaterThanOrEqual(found.workspace.top - .5); expect(item.bottom).toBeLessThanOrEqual(Math.min(found.workspace.bottom, 560) + .5);
      expect(item.width).toBeGreaterThan(120); expect(item.height).toBeGreaterThan(120);
    }
    for (const [a, b] of [[0, 1], [0, 2], [1, 2]]) expect(overlap(found.panes[a], found.panes[b])).toBeLessThanOrEqual(2);
    // Each pane's own parts stay inside it: tabs, address, the list area and the footer. Pane 1 shows a missing folder.
    for (const number of [1, 2, 3]) {
      const inside = await pane(page, number).evaluate(element => {
        const outer = element.getBoundingClientRect();
        return ['.pane-header', '.pane-list', 'footer'].map(selector => {
          const part = element.querySelector(selector)?.getBoundingClientRect();
          return part ? part.top >= outer.top - .5 && part.bottom <= outer.bottom + .5 && part.left >= outer.left - .5 && part.right <= outer.right + .5 && part.height > 0 : false;
        });
      });
      expect(inside, `pane ${number}`).toEqual([true, true, true]);
      await expect(address(page, number)).toBeVisible();
      if (number > 1) await expect.poll(() => page.getByRole('listbox', { name: `패널 ${number} 파일 목록`, exact: true }).evaluate(list => list.clientHeight)).toBeGreaterThanOrEqual(3 * 26);
    }
    // The layout choices sit with the other header controls on one row.
    const header = (await page.locator('.app-header').boundingBox())!, choices = (await page.locator('.layout-toolbar').boundingBox())!;
    // The top bar is one 40px row.
    expect(header.height).toBe(40);
    expect(choices.x).toBeGreaterThanOrEqual(0); expect(choices.x + choices.width).toBeLessThanOrEqual(800);
    for (const label of [TALL_LEFT, TALL_RIGHT]) await expect(layoutButton(page, label)).toHaveAttribute('title', label);
  });
}
