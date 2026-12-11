import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { featureCalls, installFeatures, type FeatureOptions } from './v2-feature-fixture';
import { chooseLanguage, openSettings } from './v2-ui-fixture';

// The top row is the window's title bar (the native one is turned off): the window buttons at its
// right end, the drag regions Tauri's page script reads, the window menu, and the dimmed look of an
// inactive window. Tab selection and reordering must work as before.

/**
 * The page script Tauri 2.12 adds to every window (tauri/src/window/scripts/drag.js, MIT or Apache-2.0),
 * reduced to its Windows path: a press on a drag region drags the window and a double press maximizes it.
 * The browser has no such script, so the specs install this copy to check what the bar would do.
 */
async function installTauriDragScript(page: Page) {
  await page.addInitScript(() => {
    const clickable = new Set(['A', 'BUTTON', 'INPUT', 'SELECT', 'TEXTAREA', 'LABEL', 'SUMMARY']);
    const roles = new Set(['button', 'link', 'menuitem', 'tab', 'checkbox', 'radio', 'switch', 'option']);
    const isClickable = (element: HTMLElement) => clickable.has(element.tagName)
      || (element.hasAttribute('contenteditable') && element.getAttribute('contenteditable') !== 'false')
      || (element.hasAttribute('tabindex') && element.getAttribute('tabindex') !== '-1')
      || roles.has(element.getAttribute('role') ?? '');
    const isDragRegion = (path: EventTarget[]) => {
      for (const element of path) {
        if (!(element instanceof HTMLElement)) continue;
        const attribute = element.getAttribute('data-tauri-drag-region');
        if (isClickable(element) && attribute === null) return false;
        if (attribute === null) continue;
        if (attribute === 'false') return false;
        if (attribute === 'deep') return true;
        if (attribute === '' || attribute === 'true') return element === path[0];
      }
      return false;
    };
    document.addEventListener('mousedown', event => {
      if (event.button !== 0 || (event.detail !== 1 && event.detail !== 2) || !isDragRegion(event.composedPath())) return;
      event.preventDefault(); event.stopImmediatePropagation();
      const internals = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
      void internals.invoke(`plugin:window|${event.detail === 2 ? 'internal_toggle_maximize' : 'start_dragging'}`);
    });
  });
}

async function open(page: Page, options: FeatureOptions = {}, projects = 2) {
  await installProjects(page, false, false, false, 1, projects);
  await installFeatures(page, options);
  await installTauriDragScript(page);
  await page.goto('/');
  await expect(page.getByRole('tablist', { name: /^(프로젝트|Projects)$/ }).getByRole('tab', { name: 'Alpha', exact: true })).toBeEnabled();
}
const windowButtons = (page: Page) => page.getByRole('group', { name: /^(창|Window)$/ });
const commands = (page: Page) => page.evaluate(() => (Reflect.get(window, 'featureCalls') as { command: string; args: unknown }[])
  .filter(call => call.command.startsWith('plugin:window|') && call.command !== 'plugin:window|is_maximized' || call.command === 'show_window_menu'));

test('the window buttons minimize, maximize and close the window through the window commands', async ({ page }) => {
  await open(page);
  const buttons = windowButtons(page);
  await expect(buttons.getByRole('button')).toHaveText(['', '', '']);
  await buttons.getByRole('button', { name: '최소화', exact: true }).click();
  await buttons.getByRole('button', { name: '최대화', exact: true }).click();
  await buttons.getByRole('button', { name: '닫기', exact: true }).click();
  expect(await commands(page)).toEqual([
    { command: 'plugin:window|minimize', args: { label: 'main' } },
    { command: 'plugin:window|toggle_maximize', args: { label: 'main' } },
    { command: 'plugin:window|close', args: { label: 'main' } },
  ]);
});

test('the maximize button turns into restore while the window is maximized, and back', async ({ page }) => {
  await open(page);
  const buttons = windowButtons(page);
  const maximize = buttons.getByRole('button', { name: '최대화', exact: true });
  await expect(maximize).toHaveAttribute('data-window-state', 'normal');
  await expect(maximize).toHaveAttribute('title', '최대화');
  const normalIcon = await maximize.locator('svg').innerHTML();
  await maximize.click();
  const restore = buttons.getByRole('button', { name: '이전 크기로 복원', exact: true });
  await expect(restore).toHaveAttribute('data-window-state', 'maximized');
  await expect(restore).toHaveAttribute('title', '이전 크기로 복원');
  expect(await restore.locator('svg').innerHTML()).not.toBe(normalIcon);
  await restore.click();
  await expect(buttons.getByRole('button', { name: '최대화', exact: true })).toHaveAttribute('data-window-state', 'normal');
  await chooseLanguage(page, 'en');
  for (const [index, name] of ['Minimize', 'Maximize', 'Close'].entries()) await expect(windowButtons(page).getByRole('button').nth(index)).toHaveAccessibleName(name);
});

test('a window that starts maximized shows restore', async ({ page }) => {
  await open(page, { maximized: true });
  await expect(windowButtons(page).getByRole('button', { name: '이전 크기로 복원', exact: true })).toHaveAttribute('data-window-state', 'maximized');
});

test('the window buttons are 46px wide, flush with the right edge and reachable by keyboard', async ({ page }) => {
  await open(page);
  const bar = (await page.locator('.top-bar').boundingBox())!;
  const boxes = await windowButtons(page).getByRole('button').evaluateAll(buttons => buttons.map(button => button.getBoundingClientRect().toJSON() as DOMRect));
  expect(boxes.map(box => box.width)).toEqual([46, 46, 46]);
  expect(boxes[2]!.right).toBe(bar.x + bar.width);
  for (const box of boxes) { expect(box.top).toBe(bar.y); expect(box.height).toBeGreaterThanOrEqual(39); }
  const close = windowButtons(page).getByRole('button', { name: '닫기', exact: true });
  await close.focus();
  await page.keyboard.press('Enter');
  expect((await commands(page)).map(call => call.command)).toEqual(['plugin:window|close']);
  // Close turns red on hover with a white glyph, in both themes.
  await page.mouse.move(boxes[2]!.x + 20, boxes[2]!.y + 20);
  await expect(close).toHaveCSS('background-color', 'rgb(196, 43, 28)');
  await expect(close).toHaveCSS('color', 'rgb(255, 255, 255)');
});

test('empty parts of the bar are drag regions; tabs, tools and window buttons are not', async ({ page }) => {
  await open(page);
  for (const selector of ['.top-bar', '.project-bar', '.project-tabs', '.top-tools']) await expect(page.locator(selector)).toHaveAttribute('data-tauri-drag-region', '');
  for (const control of await page.locator('.top-bar button, .top-bar [role=tab]').all()) await expect(control).not.toHaveAttribute('data-tauri-drag-region');
  const bar = (await page.locator('.top-bar').boundingBox())!;
  const add = (await page.getByRole('button', { name: '새 프로젝트', exact: true }).boundingBox())!;
  // A press on the empty stretch after the [+] button drags the window; a double press maximizes it.
  const empty = { x: add.x + add.width + 40, y: bar.y + bar.height / 2 };
  expect(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.hasAttribute('data-tauri-drag-region'), empty)).toBe(true);
  await page.mouse.click(empty.x, empty.y);
  expect((await commands(page)).map(call => call.command)).toEqual(['plugin:window|start_dragging']);
  await page.mouse.dblclick(empty.x, empty.y);
  expect((await commands(page)).map(call => call.command)).toEqual(['plugin:window|start_dragging', 'plugin:window|start_dragging', 'plugin:window|internal_toggle_maximize']);
  // A press on a tab, on the [+] button or on a tool never moves the window.
  const beta = page.locator('.project-tabs [data-project-id="beta"]');
  await beta.click();
  await expect(beta).toHaveAttribute('aria-selected', 'true');
  await page.getByRole('button', { name: '4패널', exact: true }).click();
  await page.mouse.click(add.x + add.width / 2, add.y + add.height / 2);
  await expect(page.getByRole('dialog')).toBeVisible();
  expect((await commands(page)).map(call => call.command)).toHaveLength(3);
});

test('right-click on an empty part of the bar, or Alt+Space, opens the window menu', async ({ page }) => {
  await open(page);
  const bar = (await page.locator('.top-bar').boundingBox())!;
  const add = (await page.getByRole('button', { name: '새 프로젝트', exact: true }).boundingBox())!;
  await page.mouse.click(add.x + add.width + 40, bar.y + bar.height / 2, { button: 'right' });
  expect(await commands(page)).toEqual([{ command: 'show_window_menu', args: { at: null } }]);
  // A tab keeps its own menu.
  await page.getByRole('tab', { name: 'Alpha', exact: true }).click({ button: 'right' });
  await expect(page.getByRole('menu')).toBeVisible();
  await page.keyboard.press('Escape');
  expect(await commands(page)).toHaveLength(1);
  await page.keyboard.press('Alt+Space');
  expect(await commands(page)).toEqual([{ command: 'show_window_menu', args: { at: null } }, { command: 'show_window_menu', args: { at: { x: 0, y: 40 } } }]);
});

test('the bar dims while the window is inactive', async ({ page }) => {
  await open(page);
  const header = page.locator('.top-bar');
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await expect(header).toHaveAttribute('data-window-active', 'true');
  await expect(page.locator('.project-tabs')).toHaveCSS('opacity', '1');
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await expect(header).toHaveAttribute('data-window-active', 'false');
  await expect(page.locator('.project-tabs')).toHaveCSS('opacity', '0.55');
  await expect(windowButtons(page).getByRole('button', { name: '닫기', exact: true })).toHaveCSS('opacity', '0.55');
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await expect(page.locator('.project-tabs')).toHaveCSS('opacity', '1');
});

test('at the minimum window size with many projects the window buttons stay whole and the tabs scroll', async ({ page }) => {
  await page.setViewportSize({ width: 800, height: 560 });
  await open(page, {}, 12);
  const fit = await page.evaluate(() => {
    const bar = document.querySelector('.top-bar')!.getBoundingClientRect(), controls = document.querySelector('.window-controls')!.getBoundingClientRect();
    const strip = document.querySelector('.project-tabs')!;
    return { right: controls.right, barRight: bar.right, width: controls.width, scrolls: strip.scrollWidth > strip.clientWidth, page: document.documentElement.scrollWidth };
  });
  expect(fit).toEqual({ right: 800, barRight: 800, width: 138, scrolls: true, page: 800 });
});

test('tabs still reorder by pointer drag with the drag script installed, without moving the window', async ({ page }) => {
  await open(page, {}, 4);
  // The fixture's unsupported watcher adds a notice asynchronously; wait for it before the pointer steps.
  await expect(page.locator('.notice').filter({ hasText: 'F5' })).toBeVisible();
  const tab = (id: string) => page.locator(`.project-tabs [data-project-id="${id}"]`);
  const source = (await tab('alpha').boundingBox())!, target = (await tab('beta').boundingBox())!;
  await page.mouse.move(source.x + source.width / 2, source.y + source.height / 2);
  await page.mouse.down();
  await page.mouse.move(target.x + target.width - 4, target.y + target.height / 2, { steps: 8 });
  await page.mouse.up();
  await expect.poll(() => page.locator('.project-tabs [role=tab]').evaluateAll(tabs => tabs.map(tab => tab.getAttribute('data-project-id'))))
    .toEqual(['beta', 'alpha', 'project-2', 'project-3']);
  await expect(tab('alpha')).toHaveAttribute('aria-selected', 'true');
  expect(await featureCalls(page, 'reorder_projects')).toHaveLength(1);
  expect(await commands(page)).toEqual([]);
});

test('while a modal dialog is open the bar still moves, maximizes and closes the window', async ({ page }) => {
  await open(page);
  const bar = (await page.locator('.top-bar').boundingBox())!;
  const close = (await windowButtons(page).getByRole('button', { name: '닫기', exact: true }).boundingBox())!;
  const maximize = (await windowButtons(page).getByRole('button', { name: '최대화', exact: true }).boundingBox())!;
  const settings = await openSettings(page);
  await expect(settings).toBeVisible();
  // The press lands on the dialog's backdrop, which covers the inert bar.
  await page.mouse.click(bar.x + 300, bar.y + bar.height / 2);
  await page.mouse.dblclick(bar.x + 300, bar.y + bar.height / 2);
  await page.mouse.click(maximize.x + maximize.width / 2, maximize.y + maximize.height / 2);
  await page.mouse.click(close.x + close.width / 2, close.y + close.height / 2);
  expect((await commands(page)).map(call => call.command)).toEqual(['plugin:window|start_dragging', 'plugin:window|start_dragging', 'plugin:window|toggle_maximize',
    'plugin:window|toggle_maximize', 'plugin:window|close']);
  // A press inside the dialog is the dialog's own.
  await expect(settings).toBeVisible();
});
