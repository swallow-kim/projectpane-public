import { expect, test, type Locator, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';

test('held refresh preserves rows, selection and geometry while stale actions are disabled', async ({ page }) => {
  await installOperations(page, 3); await page.goto('/');
  const pane = page.getByRole('region', { name: '패널 1', exact: true });
  const list = pane.getByRole('listbox');
  await expect(list.getByRole('option')).toHaveCount(3);
  await list.getByRole('option').nth(1).click();
  // Wait for this mock fixture's asynchronous watch-unavailable notice before
  // measuring refresh geometry; the notice itself intentionally changes layout.
  await expect(page.getByText('자동 갱신을 사용할 수 없습니다.', { exact: false })).toBeVisible();
  const before = await list.boundingBox();
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__');
    const previous = bridge.invoke;
    bridge.invoke = async (command: string, args: unknown) => {
      if (command === 'start_listing') await new Promise(resolve => Reflect.set(window, 'releaseRefresh', resolve));
      return previous(command, args);
    };
  });
  await pane.getByRole('button', { name: '새로 고침', exact: true }).click();
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await expect(list.getByRole('option')).toHaveCount(3);
  await expect(list.getByRole('option').nth(1)).toHaveAttribute('aria-selected', 'true');
  expect(await list.boundingBox()).toEqual(before);
  await expect(pane.getByRole('button', { name: '패널 1 파일 복사', exact: true })).toBeDisabled();
  // The view toolbar stays usable; a view change is applied after the swap.
  await expect(pane.getByRole('searchbox', { name: '이름 필터', exact: false })).toBeEnabled();
  await list.getByRole('option').nth(2).click();
  await expect(list.getByRole('option').nth(2)).toHaveAttribute('aria-selected', 'true');
  await expect(list.getByRole('option').nth(1)).toHaveAttribute('aria-selected', 'false');
  await page.evaluate(() => Reflect.get(window, 'releaseRefresh')());
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await expect(pane.getByRole('button', { name: '패널 1 파일 복사', exact: true })).toBeEnabled();
});

test('End cannot scroll retained rows away from selection while refresh is pending', async ({ page }) => {
  await installOperations(page, 600); await page.goto('/');
  const pane = page.getByRole('region', { name: '패널 1', exact: true });
  const list = pane.getByRole('listbox');
  await expect(pane.locator('.file-row').first()).toContainText('한글.txt');
  await pane.locator('.file-row').first().click();
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__');
    const previous = bridge.invoke;
    bridge.invoke = async (command: string, args: unknown) => {
      if (command === 'start_listing') await new Promise(resolve => Reflect.set(window, 'releaseRefresh', resolve));
      return previous(command, args);
    };
    window.addEventListener('keydown', event => { if (event.key === 'End') Reflect.set(window, 'endPrevented', event.defaultPrevented); });
  });
  await pane.getByRole('button', { name: '새로 고침', exact: true }).click();
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await list.press('End');
  expect(await page.evaluate(() => Reflect.get(window, 'endPrevented'))).toBe(true);
  expect(await list.evaluate(element => element.scrollTop)).toBe(0);
  await expect(pane.locator('.file-row[data-focused=true]')).toContainText('한글.txt');
  await page.evaluate(() => Reflect.get(window, 'releaseRefresh')());
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await list.press('End');
  await expect(pane.locator('.file-row[data-focused=true]')).toContainText('599');
});

type HeldCall = { command: string; args: { entryId?: string } };
// Records every IPC call, answers activate_entry, and holds start_listing while
// `holdRefresh` is set. A focus refresh restarts both panes, so keep every hold.
async function holdRefreshes(page: Page) {
  await installOperations(page, 3); await page.goto('/');
  const pane = page.getByRole('region', { name: '패널 1', exact: true });
  const list = pane.getByRole('listbox');
  await expect(list.getByRole('option')).toHaveCount(3);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  // The watch-unavailable notice moves the panes down; wait for it before any
  // test uses pointer coordinates.
  await expect(page.getByText('자동 갱신을 사용할 수 없습니다.', { exact: false })).toBeVisible();
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__');
    const previous = bridge.invoke;
    const calls: { command: string; args: unknown }[] = [];
    const held: (() => void)[] = [];
    Object.assign(window, { heldCalls: calls, releaseRefresh: () => { Reflect.set(window, 'holdRefresh', false); for (const release of held.splice(0)) release(); } });
    bridge.invoke = async (command: string, args: { identity?: unknown }) => {
      calls.push({ command, args: structuredClone(args) });
      if (command === 'start_listing' && Reflect.get(window, 'holdRefresh')) await new Promise<void>(resolve => held.push(resolve));
      if (command === 'activate_entry') {
        const fault = Reflect.get(window, 'activateFault');
        if (fault) throw { code: fault };
        return { identity: args.identity, kind: 'file', path: null };
      }
      return previous(command, args);
    };
  });
  return { pane, list };
}
const callsOf = (page: Page, command: string) => page.evaluate(name => (Reflect.get(window, 'heldCalls') as HeldCall[]).filter(call => call.command === name).map(call => call.args.entryId ?? null), command);
async function startHeldRefresh(page: Page, pane: Locator, list: Locator) {
  await page.evaluate(() => Reflect.set(window, 'holdRefresh', true));
  await pane.getByRole('button', { name: '새로 고침', exact: true }).click();
  await expect(list).toHaveAttribute('aria-busy', 'true');
}
const release = (page: Page) => page.evaluate(() => Reflect.get(window, 'releaseRefresh')());

test('double click during a background refresh opens the file after the swap', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await startHeldRefresh(page, pane, list);
  await list.getByRole('option').nth(2).dblclick();
  await expect(pane.locator('footer').getByText('여는 중: 파일-2.txt', { exact: true })).toBeVisible();
  expect(await callsOf(page, 'activate_entry')).toEqual([]);
  await release(page);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await expect.poll(() => callsOf(page, 'activate_entry')).toEqual(['entry-2']);
  await page.waitForTimeout(200);
  expect(await callsOf(page, 'activate_entry')).toEqual(['entry-2']);
});

test('queued open of a vanished entry reports not_found and opens nothing', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await page.evaluate(() => Reflect.set(window, 'activateFault', 'not_found'));
  await startHeldRefresh(page, pane, list);
  await list.getByRole('option').nth(1).dblclick();
  await release(page);
  await expect(pane.getByRole('alert').filter({ hasText: '파일을 찾을 수 없습니다' })).toBeVisible();
  expect(await callsOf(page, 'activate_entry')).toEqual(['entry-1']);
});

test('latest double click wins', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await startHeldRefresh(page, pane, list);
  await list.getByRole('option').nth(1).dblclick();
  await list.getByRole('option').nth(2).dblclick();
  await expect(pane.locator('footer').getByText('여는 중: 파일-2.txt', { exact: true })).toBeVisible();
  await release(page);
  await expect.poll(() => callsOf(page, 'activate_entry')).toEqual(['entry-2']);
  await page.waitForTimeout(200);
  expect(await callsOf(page, 'activate_entry')).toEqual(['entry-2']);
});

test('navigating away drops the queued open', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await startHeldRefresh(page, pane, list);
  await list.getByRole('option').nth(2).dblclick();
  await expect(pane.locator('footer').getByText('여는 중: 파일-2.txt', { exact: true })).toBeVisible();
  const address = pane.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.fill('C:\\Elsewhere');
  await address.press('Enter');
  await expect(pane.locator('footer').getByText('여는 중', { exact: false })).toHaveCount(0);
  await release(page);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await expect(list.getByRole('option')).toHaveCount(3);
  await page.waitForTimeout(200);
  expect(await callsOf(page, 'activate_entry')).toEqual([]);
});

test('an open menu survives a background refresh and its item runs after the swap', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await page.evaluate(() => { Reflect.set(window, 'holdRefresh', true); window.dispatchEvent(new FocusEvent('blur')); });
  await list.getByRole('option').nth(1).click({ button: 'right' });
  const menu = page.getByRole('menu', { name: '파일 작업 메뉴', exact: true });
  await expect(menu).toBeVisible();
  await page.evaluate(() => window.dispatchEvent(new FocusEvent('focus')));
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await expect(menu).toBeVisible();
  await menu.getByRole('menuitem', { name: '이름 변경', exact: false }).click();
  await expect(menu).toHaveCount(0);
  await expect(page.getByRole('dialog', { name: '이름 변경', exact: true })).toHaveCount(0);
  await release(page);
  await expect(page.getByRole('dialog', { name: '이름 변경', exact: true })).toBeVisible();
});

test('a menu opened during refresh reflects the row that was right-clicked', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await list.getByRole('option').nth(0).click();
  await list.getByRole('option').nth(2).click({ modifiers: ['Control'] });
  await expect(list.getByRole('option').nth(2)).toHaveAttribute('aria-selected', 'true');
  await startHeldRefresh(page, pane, list);
  await list.getByRole('option').nth(1).click({ button: 'right' });
  const menu = page.getByRole('menu', { name: '파일 작업 메뉴', exact: true });
  await expect(menu).toBeVisible();
  await expect(list.getByRole('option').nth(1)).toHaveAttribute('aria-selected', 'true');
  await expect(list.getByRole('option').nth(0)).toHaveAttribute('aria-selected', 'false');
  await expect(menu.getByRole('menuitem', { name: '이름 변경', exact: false })).toBeEnabled();
  await page.keyboard.press('Escape');
  await release(page);
});

test('a plain click during refresh selects the row', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await list.getByRole('option').nth(0).click();
  await startHeldRefresh(page, pane, list);
  await list.getByRole('option').nth(2).click();
  await expect(list.getByRole('option').nth(2)).toHaveAttribute('aria-selected', 'true');
  await expect(list.getByRole('option').nth(0)).toHaveAttribute('aria-selected', 'false');
  await expect(pane.locator('.file-row[data-focused=true]')).toContainText('파일-2.txt');
  await list.getByRole('option').nth(1).click({ modifiers: ['Shift'] });
  await expect(list.getByRole('option').nth(1)).toHaveAttribute('aria-selected', 'false');
  await release(page);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await expect(list.getByRole('option').nth(2)).toHaveAttribute('aria-selected', 'true');
});

test('a sort change during refresh is applied after the swap', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await startHeldRefresh(page, pane, list);
  await pane.getByRole('combobox', { name: '정렬 기준', exact: true }).selectOption('size');
  await page.waitForTimeout(200);
  expect(await callsOf(page, 'set_listing_view')).toEqual([]);
  await release(page);
  await expect.poll(() => callsOf(page, 'set_listing_view')).toHaveLength(1);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await expect(pane.getByRole('combobox', { name: '정렬 기준', exact: true })).toHaveValue('size');
});

for (const key of ['Shift+F10', 'ContextMenu']) test(`${key} during refresh keeps a multi-selection and opens the row menu`, async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await list.getByRole('option').nth(0).click();
  await list.getByRole('option').nth(2).click({ modifiers: ['Control'] });
  await expect(pane.locator('.selection-status')).toHaveText('2개 선택');
  await startHeldRefresh(page, pane, list);
  await list.focus();
  await page.keyboard.press(key);
  const menu = page.getByRole('menu', { name: '파일 작업 메뉴', exact: true });
  await expect(menu).toBeVisible();
  await expect(pane.locator('.selection-status')).toHaveText('2개 선택');
  await expect(list.getByRole('option').nth(0)).toHaveAttribute('aria-selected', 'true');
  await expect(list.getByRole('option').nth(2)).toHaveAttribute('aria-selected', 'true');
  await expect(menu.getByRole('menuitem', { name: '복사 담기', exact: true })).toBeEnabled();
  await page.keyboard.press('Escape');
  await release(page);
});
