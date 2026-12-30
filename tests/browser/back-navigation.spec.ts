import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';

const list = (page: Page, pane = 1) => page.getByRole('listbox', { name: `패널 ${pane} 파일 목록`, exact: true });
const address = (page: Page, pane = 1) => page.getByRole('textbox', { name: `패널 ${pane} 주소`, exact: true });
const filter = (page: Page, pane = 1) => page.getByRole('searchbox', { name: `패널 ${pane} 이름 필터`, exact: true });
const starts = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string }[]).filter(call => call.command === 'start_listing').length);

// Every folder lists only folders: C:\Alpha holds 300, any other folder 5. Row
// names start with their folder's name, so a test can tell which folder is on
// screen. `holdStart` keeps start_listing until `releaseStart()`.
function folders() {
  type Args = { identity?: { requestId: string }; path?: string; offset?: number | null; entryId?: string };
  const api = Reflect.get(window, '__TAURI_INTERNALS__'), invoke = api.invoke;
  const calls: { command: string; path?: string; requestId?: string; offset?: number | null; entryId?: string }[] = [];
  const held: (() => void)[] = [];
  const listed = new Map<string, string>();
  Object.assign(window, { navCalls: calls, releaseStart: () => { Reflect.set(window, 'holdStart', false); for (const release of held.splice(0)) release(); } });
  const rows = (path: string) => Array.from({ length: path === 'C:\\Alpha' ? 300 : 5 }, (_, index) => ({
    id: `${path}#${index}`, name: `${path.split('\\').at(-1)}-${String(index).padStart(3, '0')}`, kind: 'folder', sizeBytes: null, modifiedAtMs: 0 }));
  api.invoke = async (command: string, args: Args) => {
    if (!['start_listing', 'read_listing', 'locate_entry', 'activate_entry'].includes(command)) return invoke(command, args);
    const identity = args.identity!;
    calls.push({ command, path: args.path, requestId: identity.requestId, offset: args.offset, entryId: args.entryId });
    if (command === 'start_listing') {
      listed.set(identity.requestId, args.path!);
      if (Reflect.get(window, 'holdStart')) await new Promise<void>(resolve => held.push(resolve));
    }
    const path = listed.get(identity.requestId) ?? '', entries = rows(path);
    if (command === 'locate_entry') {
      const index = entries.findIndex(entry => entry.id === args.entryId);
      return { identity, revision: 0, index: index < 0 ? null : index };
    }
    if (command === 'activate_entry') return { identity, kind: 'folder', path: `${path}\\${entries.find(entry => entry.id === args.entryId)?.name}` };
    const offset = args.offset ?? 0;
    return { identity, batch: { offset, entries: entries.slice(offset, offset + 64), total: entries.length, complete: true, capped: false, snapshotBytes: 128, capReason: null, revision: 0 } };
  };
}
type NavCall = { command: string; path?: string; requestId?: string };
const navCalls = (page: Page, command?: string) => page.evaluate(name => (Reflect.get(window, 'navCalls') as NavCall[]).filter(call => !name || call.command === name), command);
const lastStart = async (page: Page) => (await navCalls(page, 'start_listing')).at(-1)?.requestId;
const hold = (page: Page) => page.evaluate(() => Reflect.set(window, 'holdStart', true));
const release = (page: Page) => page.evaluate(() => Reflect.get(window, 'releaseStart')());
const pane1 = (page: Page) => page.getByRole('region', { name: '패널 1', exact: true });
const back = (page: Page) => pane1(page).getByRole('button', { name: '뒤로', exact: true });
const forward = (page: Page) => pane1(page).getByRole('button', { name: '앞으로', exact: true });
const row = (page: Page, name: string) => list(page).getByTitle(name, { exact: true });
async function folderFixture(page: Page) {
  await fixture(page, folders);
  // The watch-unavailable notice moves the panes; wait for it before pointer steps.
  await expect(page.getByText('자동 갱신을 사용할 수 없습니다', { exact: false })).toBeVisible();
}
// Scrolls C:\Alpha to row 150 and opens that row's folder.
async function enterScrolled(page: Page) {
  await list(page).evaluate(element => { element.scrollTop = 150 * 26; });
  await expect(row(page, 'Alpha-150')).toBeVisible();
  await row(page, 'Alpha-150').dblclick();
  await expect(row(page, 'Alpha-150-000')).toBeVisible();
}

async function fixture(page: Page, listing?: () => void) {
  await installProjects(page, false, false, true, 5);
  if (listing) await page.addInitScript(listing);
  await page.addInitScript(() => {
    const api = Reflect.get(window, '__TAURI_INTERNALS__'), invoke = api.invoke;
    api.invoke = async (command: string, args: Record<string, any>) => {
      const result = await invoke(command, args);
      if (command !== 'load_project') return result;
      const workspace = structuredClone(result.workspace);
      workspace.layout = 2;
      for (const pane of workspace.panes) for (const tab of pane.tabs) tab.path = { kind: 'absolute', value: 'C:\\Alpha' };
      return { ...result, workspace };
    };
  });
  await page.goto('/');
  await expect(list(page).getByRole('option').first()).toBeVisible();
  await expect(list(page, 2).getByRole('option').first()).toBeVisible();
  await expect(address(page)).toHaveValue('C:\\Alpha');
}
async function enter(page: Page, pane: number, path: string) {
  const box = address(page, pane);
  await box.fill(path);
  await box.press('Enter');
  await expect(box).toHaveValue(path);
  await expect(list(page, pane).getByRole('option').first()).toBeVisible();
}
const mouse = (page: Page, pane: number, button: number) => list(page, pane).getByRole('option').first().evaluate((element, value) => {
  const box = element.getBoundingClientRect();
  element.dispatchEvent(new MouseEvent('mouseup', { button: value, clientX: box.x + 4, clientY: box.y + 4, bubbles: true, cancelable: true }));
}, button);

test('backspace in the list goes back', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\docs');
  await list(page).focus();
  await page.keyboard.press('Backspace');
  await expect(address(page)).toHaveValue('C:\\Alpha');
});

test('backspace in the address bar edits text', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\docs');
  const before = await starts(page);
  await address(page).focus();
  await page.keyboard.press('Backspace');
  await expect(address(page)).toHaveValue('C:\\Alpha\\doc');
  expect(await starts(page)).toBe(before);
});

test('backspace with a filter erases the filter first', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\docs');
  await filter(page).fill('ab');
  await list(page).focus();
  await page.keyboard.press('Backspace');
  await expect(filter(page)).toHaveValue('a');
  await expect(address(page)).toHaveValue('C:\\Alpha\\docs');
});

test('backspace during IME composition does not navigate', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\docs');
  await list(page).focus();
  await list(page).dispatchEvent('keydown', { key: 'Backspace', isComposing: true, keyCode: 229 });
  await expect(address(page)).toHaveValue('C:\\Alpha\\docs');
});

test('mouse back acts on the pane under the pointer, and forward returns', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\one');
  await enter(page, 2, 'C:\\Alpha\\two');
  await list(page, 1).getByRole('option').first().click();
  await mouse(page, 2, 3);
  await expect(address(page, 2)).toHaveValue('C:\\Alpha');
  await expect(address(page, 1)).toHaveValue('C:\\Alpha\\one');
  await mouse(page, 2, 4);
  await expect(address(page, 2)).toHaveValue('C:\\Alpha\\two');
  await expect(address(page, 1)).toHaveValue('C:\\Alpha\\one');
});

test('mouse back is ignored while a dialog is open', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\docs');
  await list(page).getByRole('option').first().click();
  await list(page).press('Shift+Delete');
  await expect(page.getByRole('dialog')).toBeVisible();
  await mouse(page, 1, 3);
  await expect(address(page)).toHaveValue('C:\\Alpha\\docs');
});

test('mouse back while a name is edited goes back and renames nothing', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\docs');
  await list(page).getByRole('option').first().click();
  await list(page).press('F2');
  const field = page.getByRole('textbox', { name: '새 이름', exact: true });
  await field.fill('쓰던 이름.txt');
  await mouse(page, 1, 3);
  await expect(address(page)).not.toHaveValue('C:\\Alpha\\docs');
  await expect(field).toHaveCount(0);
  const asked = await page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string }[]).map(call => call.command));
  expect(asked).toContain('start_listing');
  expect(asked).not.toContain('prepare_operation');
});

test('Alt+Left in the name field goes back with the keyboard in the list', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\docs');
  await list(page).getByRole('option').first().click();
  await list(page).press('F2');
  await page.getByRole('textbox', { name: '새 이름', exact: true }).press('Alt+ArrowLeft');
  await expect(address(page)).not.toHaveValue('C:\\Alpha\\docs');
  await expect(list(page)).toBeFocused();
});

test('mouse back is ignored while a project is loading', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\docs');
  await page.evaluate(() => {
    const api = Reflect.get(window, '__TAURI_INTERNALS__'), invoke = api.invoke;
    api.invoke = async (command: string, args: unknown) => {
      if (command === 'load_project') await new Promise(resolve => Reflect.set(window, 'releaseLoad', resolve));
      return invoke(command, args);
    };
  });
  await page.getByRole('tablist', { name: '프로젝트', exact: true }).getByRole('tab', { name: 'Beta', exact: true }).click();
  await expect.poll(() => page.evaluate(() => typeof Reflect.get(window, 'releaseLoad'))).toBe('function');
  await mouse(page, 1, 3);
  await expect(address(page)).toHaveValue('C:\\Alpha\\docs');
  await page.evaluate(() => Reflect.get(window, 'releaseLoad')());
});

test('the history limit banner is gone', async ({ page }) => {
  await fixture(page);
  for (let index = 0; index < 33; index++) await enter(page, 1, `C:\\Alpha\\d${index}`);
  await expect(page.getByText('탐색 기록 최대 32개')).toHaveCount(0);
});

test('opening a folder does not ask the app to resolve it', async ({ page }) => {
  await folderFixture(page);
  await row(page, 'Alpha-001').dblclick();
  await expect(address(page)).toHaveValue('C:\\Alpha\\Alpha-001');
  await expect(row(page, 'Alpha-001-000')).toBeVisible();
  expect(await navCalls(page, 'activate_entry')).toEqual([]);
  expect((await navCalls(page, 'start_listing')).filter(call => call.path === 'C:\\Alpha\\Alpha-001')).toHaveLength(1);
});

test('going back shows remembered rows before the listing returns', async ({ page }) => {
  await folderFixture(page);
  await row(page, 'Alpha-001').dblclick();
  await expect(row(page, 'Alpha-001-000')).toBeVisible();
  await hold(page);
  await back(page).click();
  await expect(address(page)).toHaveValue('C:\\Alpha');
  await expect(row(page, 'Alpha-000')).toBeVisible();
  await expect(list(page)).toHaveAttribute('aria-busy', 'true');
  await release(page);
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await expect(row(page, 'Alpha-000')).toBeVisible();
});

test('going back to a scrolled folder shows the rows that were on screen', async ({ page }) => {
  await folderFixture(page);
  await enterScrolled(page);
  await hold(page);
  await back(page).click();
  await expect(row(page, 'Alpha-150')).toBeVisible();
  await expect(list(page)).toHaveAttribute('aria-busy', 'true');
  await release(page);
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await expect(row(page, 'Alpha-150')).toBeVisible();
});

test('going back to a scrolled folder never blanks the rows', async ({ page }) => {
  await folderFixture(page);
  await enterScrolled(page);
  const counts = await page.evaluate(() => new Promise<number[]>(resolve => {
    const pane = document.querySelector('[data-pane="0"]')!;
    const shown = () => [...pane.querySelectorAll('[role=listbox] .file-name[title]')].filter(element => /^Alpha-\d{3}$/.test(element.getAttribute('title')!)).length;
    const counts: number[] = [];
    pane.querySelector<HTMLButtonElement>('button[aria-label="뒤로"]')!.click();
    const frame = () => { counts.push(shown()); if (counts.length < 5) requestAnimationFrame(frame); else resolve(counts); };
    requestAnimationFrame(frame);
  }));
  expect(counts).not.toContain(0);
  await expect(row(page, 'Alpha-150')).toBeVisible();
});

test('scrolling during the remembered rows is kept', async ({ page }) => {
  await folderFixture(page);
  await enterScrolled(page);
  await hold(page);
  await back(page).click();
  await expect(row(page, 'Alpha-150')).toBeVisible();
  const box = (await list(page).boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.wheel(0, -100_000);
  await expect.poll(() => list(page).evaluate(element => element.scrollTop)).toBe(0);
  await release(page);
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await page.waitForTimeout(200);
  expect(await list(page).evaluate(element => element.scrollTop)).toBe(0);
  const before = (await navCalls(page, 'start_listing')).length;
  await list(page).focus();
  await page.keyboard.press('F5');
  await expect.poll(async () => (await navCalls(page, 'start_listing')).length).toBe(before + 1);
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await page.waitForTimeout(200);
  expect(await list(page).evaluate(element => element.scrollTop)).toBe(0);
});

test('a remembered screen is not shown at another scroll position', async ({ page }) => {
  await folderFixture(page);
  await enterScrolled(page);
  await enter(page, 1, 'C:\\Alpha');
  await expect(row(page, 'Alpha-000')).toBeVisible();
  await back(page).click();
  await expect(row(page, 'Alpha-150-000')).toBeVisible();
  await back(page).click();
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await expect(row(page, 'Alpha-150')).toBeVisible();
  await forward(page).click();
  await expect(row(page, 'Alpha-150-000')).toBeVisible();
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await hold(page);
  await forward(page).click();
  await expect(address(page)).toHaveValue('C:\\Alpha');
  await expect(list(page)).toHaveAttribute('aria-busy', 'true');
  await expect(row(page, 'Alpha-150')).toHaveCount(0);
  await release(page);
  await expect(row(page, 'Alpha-000')).toBeVisible();
});

test("switching tabs on one folder does not reuse the other tab's listing", async ({ page }) => {
  await folderFixture(page);
  const tabs = pane1(page).getByRole('tablist');
  const first = await tabs.getByRole('tab', { selected: true }).getAttribute('id');
  await pane1(page).getByRole('button', { name: '새 탭', exact: true }).click();
  const second = await tabs.getByRole('tab', { selected: true }).getAttribute('id');
  expect(second).not.toBe(first);
  await expect(row(page, 'Alpha-000')).toBeVisible();
  await page.locator(`[id="${first}"]`).click();
  await expect(row(page, 'Alpha-000')).toBeVisible();
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await row(page, 'Alpha-005').click();
  await expect(list(page).locator('.file-row[data-focused=true]')).toContainText('Alpha-005');
  const leaving = await lastStart(page);
  const mark = (await navCalls(page)).length;
  await page.locator(`[id="${second}"]`).click();
  await expect(page.locator(`[id="${second}"]`)).toHaveAttribute('aria-selected', 'true');
  await expect.poll(async () => lastStart(page)).not.toBe(leaving);
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await page.waitForTimeout(200);
  const late = (await navCalls(page)).slice(mark).filter(call => call.requestId === leaving && ['locate_entry', 'read_listing'].includes(call.command));
  expect(late).toEqual([]);
});

test('going back does not ask the folder being left to locate rows', async ({ page }) => {
  await folderFixture(page);
  await row(page, 'Alpha-001').dblclick();
  await expect(row(page, 'Alpha-001-000')).toBeVisible();
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  const leaving = await lastStart(page);
  const mark = (await navCalls(page)).length;
  await back(page).click();
  await expect(row(page, 'Alpha-001')).toBeVisible();
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await page.waitForTimeout(200);
  expect((await navCalls(page)).slice(mark).filter(call => call.requestId === leaving && call.command === 'locate_entry')).toEqual([]);
});

test('going up starts from the top without remembered rows', async ({ page }) => {
  await folderFixture(page);
  await enterScrolled(page);
  await hold(page);
  await list(page).focus();
  await page.keyboard.press('Alt+ArrowUp');
  await expect(address(page)).toHaveValue('C:\\Alpha');
  await expect(list(page)).toHaveAttribute('aria-busy', 'true');
  await expect(list(page).locator('[data-entry-id]')).toHaveCount(0);
  await release(page);
  await expect(row(page, 'Alpha-000')).toBeVisible();
});

// Scrolls the list and clicks `selector` one frame after the scroll event, well
// before the scrolled place would be stored by itself.
async function scrollThenClick(page: Page, top: number, selector: string) {
  await list(page).evaluate(async (element, { top, selector }) => {
    element.scrollTop = top;
    await new Promise(resolve => requestAnimationFrame(resolve));
    document.querySelector<HTMLElement>(selector)!.click();
  }, { top, selector });
}

test('going up right after scrolling keeps the scrolled place for going back', async ({ page }) => {
  await folderFixture(page);
  await scrollThenClick(page, 150 * 26, '[data-pane="0"] button[aria-label="상위 폴더"]');
  await expect(address(page)).toHaveValue('C:\\');
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await back(page).click();
  await expect(address(page)).toHaveValue('C:\\Alpha');
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await expect.poll(() => list(page).evaluate(element => element.scrollTop)).toBe(150 * 26);
  await expect(row(page, 'Alpha-150')).toBeVisible();
});

test('switching tabs right after scrolling keeps the scrolled place', async ({ page }) => {
  await folderFixture(page);
  const tabs = pane1(page).getByRole('tablist');
  const first = await tabs.getByRole('tab', { selected: true }).getAttribute('id');
  await pane1(page).getByRole('button', { name: '새 탭', exact: true }).click();
  const second = await tabs.getByRole('tab', { selected: true }).getAttribute('id');
  expect(second).not.toBe(first);
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await expect(row(page, 'Alpha-000')).toBeVisible();
  await scrollThenClick(page, 150 * 26, `[id="${first}"]`);
  await expect(page.locator(`[id="${first}"]`)).toHaveAttribute('aria-selected', 'true');
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await page.locator(`[id="${second}"]`).click();
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await expect.poll(() => list(page).evaluate(element => element.scrollTop)).toBe(150 * 26);
  await expect(row(page, 'Alpha-150')).toBeVisible();
});

test('the back button menu jumps to an older folder', async ({ page }) => {
  await folderFixture(page);
  for (const name of ['one', 'two', 'three']) await enter(page, 1, `C:\\Alpha\\${name}`);
  await expect(back(page)).toHaveAttribute('aria-haspopup', 'menu');
  await expect(forward(page)).toHaveAttribute('aria-haspopup', 'menu');
  await back(page).click({ button: 'right' });
  const menu = page.getByRole('menu', { name: '탐색 기록', exact: true });
  await expect(menu).toBeVisible();
  const items = menu.getByRole('menuitem');
  expect(await items.count()).toBeGreaterThanOrEqual(3);
  await expect(items.first()).toHaveText('three');
  await expect(items.first()).toBeDisabled();
  await expect(items.last()).toHaveText('Alpha');
  await expect(items.last()).toHaveAttribute('title', 'C:\\Alpha');
  await items.last().click();
  await expect(menu).toHaveCount(0);
  await expect(address(page)).toHaveValue('C:\\Alpha');
  await expect(row(page, 'Alpha-000')).toBeVisible();
  await expect(forward(page)).toBeEnabled();
});

test('the list keeps the keyboard through folder moves without another click', async ({ page }) => {
  await folderFixture(page);
  await row(page, 'Alpha-000').click();
  await page.keyboard.press('Enter');
  await expect(address(page)).toHaveValue('C:\\Alpha\\Alpha-000');
  await expect(row(page, 'Alpha-000-000')).toBeVisible();
  await expect(list(page)).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  await expect(address(page)).toHaveValue('C:\\Alpha\\Alpha-000\\Alpha-000-001');
  await expect(row(page, 'Alpha-000-001-000')).toBeVisible();
  await expect(list(page)).toBeFocused();
  await page.keyboard.press('Backspace');
  await expect(address(page)).toHaveValue('C:\\Alpha\\Alpha-000');
  await expect(list(page)).toBeFocused();
  await page.keyboard.press('Alt+ArrowUp');
  await expect(address(page)).toHaveValue('C:\\Alpha');
  await expect(list(page)).toBeFocused();
  await page.keyboard.press('Alt+ArrowLeft');
  await expect(address(page)).toHaveValue('C:\\Alpha\\Alpha-000');
  await expect(list(page)).toBeFocused();
});

test('a folder opened from the address bar leaves the keyboard in the address bar', async ({ page }) => {
  await folderFixture(page);
  await address(page).fill('C:\\Alpha\\docs');
  await address(page).press('Enter');
  await expect(row(page, 'docs-000')).toBeVisible();
  await expect(address(page)).toBeFocused();
});
