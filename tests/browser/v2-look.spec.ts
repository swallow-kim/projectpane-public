import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { chooseLanguage, closeSettings, openSettings, projectAction, projectDialog, statusNotice } from './v2-ui-fixture';

// The version 2 window: theme, project accent color, pane map, root-relative
// address, status bar, and the minimum window size.

const root = (page: Page) => page.locator('html');
const pane = (page: Page, number = 1) => page.getByRole('region', { name: `패널 ${number}`, exact: true });
const address = (page: Page, number = 1) => page.getByRole('textbox', { name: `패널 ${number} 주소`, exact: true });
const token = (page: Page, name: string) => page.evaluate(name => getComputedStyle(document.documentElement).getPropertyValue(name).trim().toLowerCase(), name);
const calls = (page: Page, command: string) => page.evaluate(command =>
  (Reflect.get(window, 'p3Calls') as { command: string; args: { request?: unknown } }[]).filter(call => call.command === command).map(call => call.args.request), command);

// The fixture's first pane starts in a folder that does not exist; the tests here want rows in it.
async function ready(page: Page) {
  await expect(page.getByRole('tablist', { name: '프로젝트', exact: true }).getByRole('tab', { name: 'Alpha', exact: true })).toBeEnabled();
  const field = address(page);
  await field.fill('C:' + String.fromCharCode(92) + 'Alpha');
  await field.press('Enter');
  await expect(pane(page).locator('.file-row').first()).toBeVisible();
  await pane(page).getByRole('listbox').focus();
}
async function open(page: Page, entries = 12) {
  await installProjects(page, false, false, true, entries);
  await page.goto('/');
  await ready(page);
}

test('the theme follows the system until Settings chooses one, and the choice is kept', async ({ page }) => {
  await page.emulateMedia({ colorScheme: 'dark' });
  await open(page);
  await expect(root(page)).toHaveAttribute('data-theme', 'dark');
  expect(await token(page, '--surface')).toBe('#232528');
  const dialog = await openSettings(page);
  await expect(dialog.getByRole('radio', { name: '시스템', exact: true })).toBeChecked();
  await dialog.getByRole('radio', { name: '밝게', exact: true }).check();
  await expect(root(page)).toHaveAttribute('data-theme', 'light');
  expect(await token(page, '--surface')).toBe('#ffffff');
  expect(await page.evaluate(() => localStorage.getItem('projectpane.pref.theme'))).toBe('"light"');
  await page.reload();
  await expect(root(page)).toHaveAttribute('data-theme', 'light');
  // Light stays light when Windows changes mode; "system" follows it again.
  await page.emulateMedia({ colorScheme: 'light' });
  await page.emulateMedia({ colorScheme: 'dark' });
  await expect(root(page)).toHaveAttribute('data-theme', 'light');
  await ready(page);
  const again = await openSettings(page);
  await expect(again.getByRole('radio', { name: '밝게', exact: true })).toBeChecked();
  await again.getByRole('radio', { name: '어둡게', exact: true }).check();
  await expect(root(page)).toHaveAttribute('data-theme', 'dark');
  await again.getByRole('radio', { name: '시스템', exact: true }).check();
  await expect(root(page)).toHaveAttribute('data-theme', 'dark');
  await page.emulateMedia({ colorScheme: 'light' });
  await expect(root(page)).toHaveAttribute('data-theme', 'light');
  await closeSettings(page);
});

test('the project color picker sets the accent of the window at once and saves it with the project', async ({ page }) => {
  await open(page);
  await expect(root(page)).toHaveAttribute('data-accent', 'windows');
  await projectAction(page, '프로젝트 편집');
  const dialog = projectDialog(page, '프로젝트 편집');
  const colors = dialog.getByRole('radiogroup', { name: '프로젝트 색', exact: true });
  await expect(colors.getByRole('radio')).toHaveCount(9);
  await expect(colors.getByRole('radio', { name: 'Windows 강조색', exact: true })).toBeChecked();
  await colors.getByRole('radio', { name: '보라', exact: true }).check();
  await expect(root(page)).toHaveAttribute('data-accent', 'violet');
  expect(await token(page, '--accent')).toBe(await token(page, '--c-violet'));
  await expect.poll(() => calls(page, 'set_project_color')).toEqual([{ projectId: 'alpha', expectedRevision: 0, color: 'violet' }]);
  // The picker is a radio group: the arrow keys move the choice.
  await expect(colors.getByRole('radio', { name: '보라', exact: true })).toBeFocused();
  await page.keyboard.press('ArrowRight');
  await expect(colors.getByRole('radio', { name: '분홍', exact: true })).toBeChecked();
  await expect(root(page)).toHaveAttribute('data-accent', 'pink');
  await expect.poll(async () => (await calls(page, 'set_project_color') as { color: string }[]).map(request => request.color)).toEqual(['violet', 'pink']);
  await dialog.getByRole('button', { name: '취소', exact: true }).click();
  const tabs = page.getByRole('tablist', { name: '프로젝트', exact: true });
  await expect(tabs.getByRole('tab', { name: 'Alpha', exact: true })).toHaveAttribute('data-project-color', 'pink');
  // The active pane's border and the selected project tab's rule use the accent.
  const accent = await page.evaluate(() => { const probe = document.createElement('i'); probe.style.color = 'var(--accent)'; document.body.append(probe); const color = getComputedStyle(probe).color; probe.remove(); return color; });
  expect(await pane(page).evaluate(element => getComputedStyle(element).borderTopColor)).toBe(accent);
  // Another project has its own accent; coming back loads the saved color.
  await tabs.getByRole('tab', { name: 'Beta', exact: true }).click();
  await expect(root(page)).toHaveAttribute('data-accent', 'windows');
  await tabs.getByRole('tab', { name: 'Alpha', exact: true }).click();
  await expect(root(page)).toHaveAttribute('data-accent', 'pink');
  // Back to the Windows accent color.
  await projectAction(page, '프로젝트 편집');
  await projectDialog(page, '프로젝트 편집').getByRole('radio', { name: 'Windows 강조색', exact: true }).check();
  await expect(root(page)).toHaveAttribute('data-accent', 'windows');
  await expect.poll(async () => (await calls(page, 'set_project_color') as { color: string | null }[]).at(-1)?.color).toBe(null);
});

test('the pane map shows the five layouts as pictures and marks the one in use', async ({ page }) => {
  await open(page);
  const map = page.getByRole('group', { name: '패널 분할', exact: true });
  const names = ['1패널', '2패널', '3패널 (긴 패널 왼쪽)', '3패널 (긴 패널 오른쪽)', '4패널'];
  await expect(map.getByRole('button')).toHaveCount(5);
  for (const [index, name] of names.entries()) {
    const button = map.getByRole('button', { name, exact: true });
    await button.click();
    for (const other of names) await expect(map.getByRole('button', { name: other, exact: true })).toHaveAttribute('aria-pressed', String(other === name));
    await expect(page.locator('.pane:visible')).toHaveCount([1, 2, 3, 3, 4][index]!);
    // A picture, never a text label.
    expect((await button.innerText()).trim()).toBe('');
    await expect(button.locator('.pane-map-picture i')).toHaveCount([1, 2, 3, 3, 4][index]!);
  }
  // The pictures stay pictures in a narrow window.
  await page.setViewportSize({ width: 800, height: 560 });
  for (const name of names) expect((await map.getByRole('button', { name, exact: true }).innerText()).trim()).toBe('');
});

test('the address is relative to the project root inside it and whole outside it, and edits as the full path', async ({ page }) => {
  await open(page);
  const field = address(page), drawn = pane(page).locator('.address-path');
  await field.fill('C:\\Alpha\\src\\deep');
  await field.press('Enter');
  await expect(field).toHaveValue('C:\\Alpha\\src\\deep');
  await pane(page).getByRole('listbox').focus();
  // Inside the root: the root's name with its marker, then the folders below it.
  await expect(drawn).toBeVisible();
  await expect(drawn.locator('.address-root')).toHaveText('Alpha');
  await expect(drawn.locator('.address-root .root-marker')).toBeVisible();
  await expect(drawn.locator('.address-segment')).toHaveText(['src', 'deep']);
  await expect(drawn).not.toContainText('C:');
  // The text box keeps the full path and its name for keyboards and screen readers.
  await expect(field).toHaveValue('C:\\Alpha\\src\\deep');
  // Clicking the address shows the full path for editing.
  await field.click();
  await expect(field).toBeFocused();
  await expect(drawn).toBeHidden();
  expect(await field.evaluate(element => getComputedStyle(element).color)).not.toBe('rgba(0, 0, 0, 0)');
  await page.keyboard.press('Escape');
  await pane(page).getByRole('listbox').focus();
  // Ctrl+L does the same.
  await page.keyboard.press('Control+l');
  await expect(field).toBeFocused();
  await expect(drawn).toBeHidden();
  await pane(page).getByRole('listbox').focus();
  // A drawn folder goes to that folder.
  await drawn.locator('.address-segment', { hasText: 'src' }).click();
  await expect(field).toHaveValue('C:\\Alpha\\src');
  await expect(drawn.locator('.address-segment')).toHaveText(['src']);
  await drawn.locator('.address-root').click();
  await expect(field).toHaveValue('C:\\Alpha');
  await expect(drawn.locator('.address-segment')).toHaveCount(0);
  // Outside the root: the whole path, without the root marker.
  await field.fill('D:\\Other\\notes');
  await field.press('Enter');
  await expect(field).toHaveValue('D:\\Other\\notes');
  await pane(page).getByRole('listbox').focus();
  await expect(drawn.locator('.address-root')).toHaveCount(0);
  await expect(drawn.locator('.address-segment')).toHaveText(['D:', 'Other', 'notes']);
  await expect(pane(page).locator('.address')).not.toHaveAttribute('data-inside');
});

test('a notice appears in the status bar without moving the panes, opens in full and can be dismissed', async ({ page }) => {
  // The watch service answers until the spec takes it away; then the "automatic refresh" notice appears.
  await page.addInitScript(() => { Reflect.set(window, 'p3Watch', { changed: [], unavailable: [] }); });
  await open(page);
  const notice = statusNotice(page, '자동 갱신을 사용할 수 없습니다.');
  await expect(notice).toHaveCount(0);
  const boxes = () => Promise.all([pane(page).boundingBox(), page.locator('.explorer-workspace').boundingBox(), pane(page).locator('.file-list').boundingBox()]);
  const before = await boxes();
  await page.evaluate(() => { Reflect.deleteProperty(window, 'p3Watch'); });
  await expect(notice).toBeVisible({ timeout: 15_000 });
  await expect(notice).toHaveAttribute('role', 'status');
  expect(await boxes()).toEqual(before);
  // The whole text can be read, and the notice dismissed.
  const text = '자동 갱신을 사용할 수 없습니다. F5 또는 앱으로 돌아와 목록을 갱신하세요.';
  await expect(notice).toHaveText(text);
  await page.locator('.status-bar').getByRole('button', { name: '알림 1개', exact: true }).click();
  const panel = page.getByRole('group', { name: '알림', exact: true });
  await expect(panel).toContainText(text);
  expect(await panel.locator('p').evaluate(element => element.scrollWidth <= element.clientWidth)).toBe(true);
  expect(await boxes()).toEqual(before);
  await panel.getByRole('button', { name: '알림 닫기', exact: true }).click();
  await expect(notice).toHaveCount(0);
  await expect(panel).toHaveCount(0);
  expect(await boxes()).toEqual(before);
});

test('the status bar shows the save state and the app version', async ({ page }) => {
  await open(page);
  const bar = page.getByRole('group', { name: '상태 표시줄', exact: true });
  await expect(bar.locator('.project-save-status')).toHaveText(/저장/);
  await expect(bar.locator('.app-version')).toHaveText(/^버전 \d+\.\d+\.\d+/);
  const box = await bar.boundingBox(), viewport = page.viewportSize()!;
  expect(box!.height).toBe(24);
  expect(Math.round(box!.y + box!.height)).toBe(viewport.height);
  // The version is the last thing of the bar, after the save state.
  const [save, version] = await Promise.all([bar.locator('.project-save-status').boundingBox(), bar.locator('.app-version').boundingBox()]);
  expect(save!.x + save!.width).toBeLessThanOrEqual(version!.x);
});

test('a new pane has no test tab and no test placeholder', async ({ page }) => {
  await open(page);
  await page.getByRole('button', { name: '4패널', exact: true }).click();
  await expect(page.getByRole('tab', { name: /10만 항목|100,000 items/ })).toHaveCount(0);
  await expect(page.locator('[data-source=synthetic]')).toHaveCount(0);
  await expect(page.locator('[placeholder*="IME"]')).toHaveCount(0);
  expect(await page.locator('body').innerText()).not.toMatch(/IME|합성 데이터|10만 항목/);
  await pane(page).getByRole('button', { name: '새 탭', exact: true }).click();
  await expect(pane(page).getByRole('tab')).toHaveCount(2);
  await expect(page.locator('[data-source=synthetic]')).toHaveCount(0);
});

const LAYOUTS = [['1패널', '1 pane', 1], ['2패널', '2 panes', 2], ['3패널 (긴 패널 왼쪽)', '3 panes (tall left)', 3], ['3패널 (긴 패널 오른쪽)', '3 panes (tall right)', 3], ['4패널', '4 panes', 4]] as const;
for (const language of ['ko', 'en'] as const) for (const theme of ['light', 'dark'] as const) {
  test(`the smallest window (800x560) fits every layout without overlap or clipping · ${language} · ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 800, height: 560 });
    await page.emulateMedia({ colorScheme: theme });
    await installProjects(page, false, false, true, 30, 5);
    await page.goto('/');
    await ready(page);
    if (language === 'en') await chooseLanguage(page, 'en');
    await expect(root(page)).toHaveAttribute('data-theme', theme);
    for (const [korean, english, count] of LAYOUTS) {
      await page.getByRole('button', { name: language === 'ko' ? korean : english, exact: true }).click();
      await expect(page.locator('.pane:visible')).toHaveCount(count);
      await expect(page.locator('.pane:visible .file-row').last()).toBeVisible();
      const problems = await page.evaluate(() => {
        const found: string[] = [];
        const box = (element: Element) => element.getBoundingClientRect();
        const shown = (element: Element) => { const rect = box(element); return rect.width > 0 && rect.height > 0 && getComputedStyle(element).visibility !== 'hidden'; };
        const name = (element: Element) => element.getAttribute('aria-label') ?? element.className.toString() ?? element.tagName;
        const inside = (inner: DOMRect, outer: DOMRect) => inner.left >= outer.left - 0.5 && inner.right <= outer.right + 0.5 && inner.top >= outer.top - 0.5 && inner.bottom <= outer.bottom + 0.5;
        const overlap = (a: DOMRect, b: DOMRect) => a.left < b.right - 0.5 && b.left < a.right - 0.5 && a.top < b.bottom - 0.5 && b.top < a.bottom - 0.5;
        const separate = (elements: Element[], where: string) => {
          for (const [index, first] of elements.entries()) for (const second of elements.slice(index + 1)) if (overlap(box(first), box(second))) found.push(`${where}: ${name(first)} overlaps ${name(second)}`);
        };
        const view = new DOMRect(0, 0, innerWidth, innerHeight);
        if (document.documentElement.scrollWidth > innerWidth || document.documentElement.scrollHeight > innerHeight) found.push('the page scrolls');
        // Top bar: every tool is whole, inside the window, and apart from the others and from the project tabs.
        const bar = document.querySelector('.top-bar')!, tools = [...document.querySelectorAll('.top-tools > *')].filter(shown);
        if (box(bar).height !== 40) found.push(`top bar is ${box(bar).height}px tall`);
        for (const tool of tools) if (!inside(box(tool), box(bar))) found.push(`top bar clips ${name(tool)}`);
        // The window buttons of the custom title bar stay whole at the right end of the row.
        const controls = document.querySelector('.window-controls');
        if (controls && !inside(box(controls), box(bar))) found.push('top bar clips the window buttons');
        if (controls && Math.abs(box(controls).right - box(bar).right) > 0.5) found.push('the window buttons are not at the right end');
        separate([document.querySelector('.project-bar')!, ...tools, ...(controls ? [controls] : [])], 'top bar');
        for (const button of document.querySelectorAll('.top-tools button')) if (shown(button) && !button.closest('.jobs-panel') && (box(button).width < 24 || box(button).height < 24)) found.push(`${name(button)} is too small`);
        // The project tabs scroll sideways inside their own strip.
        const strip = document.querySelector('.project-tabs')!;
        if (!inside(box(strip), box(bar))) found.push('project tabs leave the top bar');
        // Workspace: the panes fill it without scrolling and do not overlap.
        const workspace = document.querySelector('.explorer-workspace')!;
        if (workspace.scrollHeight > workspace.clientHeight || workspace.scrollWidth > workspace.clientWidth) found.push('the workspace scrolls');
        const panes = [...document.querySelectorAll('.pane')].filter(shown);
        separate(panes, 'workspace');
        for (const pane of panes) {
          const label = name(pane), rect = box(pane);
          if (!inside(rect, box(workspace))) found.push(`${label} leaves the workspace`);
          // Both rows above the list and the bottom row show every control whole.
          for (const row of ['.tabs', '.pane-bar', 'footer']) {
            const element = pane.querySelector(row)!;
            if (!inside(box(element), rect)) found.push(`${label} clips ${row}`);
            const controls = [...element.querySelectorAll('button, input')].filter(control => shown(control) && !control.closest('.tab-items, .address-path'));
            for (const control of controls) if (!inside(box(control), box(element))) found.push(`${label} ${row} clips ${name(control)}`);
            separate(controls.filter(control => !control.closest('.address, .name-filter')), `${label} ${row}`);
          }
          const [tabs, bar, heading, list, footer] = ['.tabs', '.pane-bar', '.column-heading', '.file-list', 'footer'].map(selector => box(pane.querySelector(selector)!)) as [DOMRect, DOMRect, DOMRect, DOMRect, DOMRect];
          if (!(tabs.bottom <= bar.top + 0.5 && bar.bottom <= heading.top + 0.5 && heading.bottom <= list.top + 0.5 && list.bottom <= footer.top + 0.5)) found.push(`${label} rows are out of order`);
          if (list.height < 26 * 3) found.push(`${label} shows fewer than three rows (${list.height}px)`);
          if (box(pane.querySelector('.address')!).width < 60) found.push(`${label} address is ${box(pane.querySelector('.address')!).width}px wide`);
          const letter = pane.querySelector('.pane-letter')!;
          if (!shown(letter) || !inside(box(letter), tabs)) found.push(`${label} letter is clipped`);
        }
        // Status bar: at the bottom, its two sides apart.
        const status = document.querySelector('.status-bar')!;
        if (!inside(box(status), view) || Math.round(box(status).bottom) !== innerHeight) found.push('status bar is not at the bottom');
        if (overlap(box(status.querySelector('.status-main')!), box(status.querySelector('.status-side')!))) found.push('status bar sides overlap');
        for (const item of status.querySelectorAll('.status-side > *')) if (!inside(box(item), box(status))) found.push(`status bar clips ${name(item)}`);
        return found;
      });
      expect(problems, `${english} · ${language} · ${theme}`).toEqual([]);
    }
    // The search button is an icon at this width and keeps its name.
    const find = page.getByRole('button', { name: /Ctrl\+Shift\+P$/ });
    await expect(find).toBeVisible();
    expect((await find.boundingBox())!.width).toBeLessThanOrEqual(32);
    await expect(find.locator('.find-button__label')).toBeHidden();
    // Five long project names do not fit: the strip scrolls, and the [+] button stays reachable.
    expect(await page.locator('.project-tabs').evaluate(element => element.scrollWidth > element.clientWidth)).toBe(true);
    await expect(page.getByRole('button', { name: language === 'ko' ? '새 프로젝트' : 'New project', exact: true })).toBeInViewport({ ratio: 1 });
    await page.getByRole('tablist').first().getByRole('tab').last().scrollIntoViewIfNeeded();
    await expect(page.getByRole('tablist').first().getByRole('tab').last()).toBeInViewport({ ratio: 1 });
  });
}

test('high contrast keeps borders, focus and selection visible', async ({ page }) => {
  await page.emulateMedia({ forcedColors: 'active' });
  await open(page);
  await page.getByRole('button', { name: '2패널', exact: true }).click();
  const style = (selector: string, pseudo?: string) => page.locator(selector).first().evaluate((element, pseudo) => {
    const computed = getComputedStyle(element, pseudo ?? undefined);
    return { color: computed.color, background: computed.backgroundColor, border: computed.borderTopColor, borderWidth: computed.borderTopWidth, outline: computed.outlineStyle, outlineWidth: computed.outlineWidth };
  }, pseudo);
  const canvas = await page.evaluate(() => { const probe = document.createElement('i'); probe.style.cssText = 'color:CanvasText;background:Canvas'; document.body.append(probe); const computed = getComputedStyle(probe); const colors = { text: computed.color, canvas: computed.backgroundColor }; probe.remove(); return colors; });
  // Panes and bars keep a border that differs from the canvas.
  for (const selector of ['.pane', '.pane:not([data-active])']) {
    const pane = await style(selector);
    expect(pane.border).not.toBe(canvas.canvas);
    expect(parseFloat(pane.borderWidth)).toBeGreaterThanOrEqual(1);
  }
  expect((await style('.status-bar')).border).not.toBe(canvas.canvas);
  expect((await style('.top-bar')).border).toBe((await style('.status-bar')).border);
  // A selected row uses the system selection colors.
  const row = pane(page).locator('.file-row').first();
  await row.click();
  await expect(row).toHaveAttribute('aria-selected', 'true');
  const selected = await style('[data-pane="0"] .file-row[aria-selected=true]');
  expect(selected.background).not.toBe(canvas.canvas);
  expect(selected.color).not.toBe(selected.background);
  expect(selected.outline).not.toBe('none');
  // The selected project tab and the pressed layout stand out the same way.
  expect((await style('.project-tabs [aria-selected=true]')).background).toBe(selected.background);
  expect((await style('.pane-map [aria-pressed=true]')).background).toBe(selected.background);
  // Keyboard focus is drawn on a button, a text box and the list.
  await page.getByRole('button', { name: '1패널', exact: true }).focus();
  await page.keyboard.press('Tab');
  for (const target of [page.locator(':focus'), address(page)]) {
    await target.focus();
    await page.keyboard.press('Shift+Tab'); await page.keyboard.press('Tab');
    const focused = await page.locator(':focus').evaluate(element => ({ style: getComputedStyle(element).outlineStyle, width: parseFloat(getComputedStyle(element).outlineWidth) }));
    expect(focused.style).not.toBe('none');
    expect(focused.width).toBeGreaterThanOrEqual(2);
  }
});
