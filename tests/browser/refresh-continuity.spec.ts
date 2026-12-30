import { expect, test, type Locator, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { installProjects } from './p3-project-fixture';
import { columnTitle, openMore } from './v2-ui-fixture';
import { installPausedClock, runUntil } from './paused-clock';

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
  await expect(pane.getByRole('button', { name: '패널 1 이름 변경', exact: true })).toBeDisabled();
  // The view toolbar stays usable; a view change is applied after the swap.
  await expect(pane.getByRole('searchbox', { name: '이름 필터', exact: false })).toBeEnabled();
  await list.getByRole('option').nth(2).click();
  await expect(list.getByRole('option').nth(2)).toHaveAttribute('aria-selected', 'true');
  await expect(list.getByRole('option').nth(1)).toHaveAttribute('aria-selected', 'false');
  await page.evaluate(() => Reflect.get(window, 'releaseRefresh')());
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await expect(pane.getByRole('button', { name: '패널 1 이름 변경', exact: true })).toBeEnabled();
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
async function holdRefreshes(page: Page, options: { clock?: boolean } = {}) {
  // A clock stands still from the start; the page loads with time moved in small steps.
  if (options.clock) await installPausedClock(page);
  await installOperations(page, 3); await page.goto('/');
  const pane = page.getByRole('region', { name: '패널 1', exact: true });
  const list = pane.getByRole('listbox');
  const watchNotice = page.getByText('자동 갱신을 사용할 수 없습니다.', { exact: false });
  if (options.clock) await runUntil(page, async () => await list.getByRole('option').count() === 3 && await list.getAttribute('aria-busy') === 'false' && await watchNotice.count() > 0);
  await expect(list.getByRole('option')).toHaveCount(3);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  // The watch-unavailable notice moves the panes down; wait for it before any
  // test uses pointer coordinates.
  await expect(watchNotice).toBeVisible();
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
      // `listingEntries`, once set, replaces the folder contents for every later reply.
      const entries = Reflect.get(window, 'listingEntries') as { id: string; name: string }[] | undefined;
      if (entries && command === 'locate_entry') {
        const index = entries.findIndex(entry => entry.id === (args as { entryId?: string }).entryId);
        return { identity: args.identity, revision: 0, index: index < 0 ? null : index };
      }
      const value = await previous(command, args);
      if (entries && ['start_listing', 'read_listing', 'set_listing_view'].includes(command)) {
        const offset = value.batch.offset as number;
        value.batch.entries = entries.slice(offset, offset + 64).map(entry => ({ ...entry, kind: 'file', sizeBytes: 12, modifiedAtMs: 0 }));
        value.batch.total = entries.length;
      }
      return value;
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
// Releases the held refresh with these entries as the new folder contents.
const releaseWith = (page: Page, entries: readonly (readonly [string, string])[]) => page.evaluate(list => {
  Reflect.set(window, 'listingEntries', list.map(([id, name]) => ({ id, name })));
  Reflect.get(window, 'releaseRefresh')();
}, entries);
// Operation calls other than the background state polls.
const operationCalls = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p4Calls') as { command: string }[]).map(call => call.command)
  .filter(command => command !== 'get_operation_state' && command !== 'list_copy_jobs'));
const CHANGED = '목록이나 선택이 바뀌어 요청한 작업을 실행하지 않았습니다. 다시 시도하세요.';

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
  await expect(pane.getByRole('alert').filter({ hasText: '파일을 찾을 수 없습니다. 목록을 새로 고쳐 주세요. 링크라면 가리키는 대상이 없을 수 있습니다.' })).toBeVisible();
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
  const field = page.getByRole('textbox', { name: '새 이름', exact: true });
  await expect(field).toHaveCount(0);
  await release(page);
  await expect(field).toHaveValue('파일-1.txt');
  await expect(field).toBeFocused();
});

test('F2 pressed during a refresh edits the name after the swap', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await list.getByRole('option').nth(1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('F2');
  await expect(pane.locator('footer').getByText('실행 대기 중: 이름 변경', { exact: true })).toBeVisible();
  const field = page.getByRole('textbox', { name: '새 이름', exact: true });
  await expect(field).toHaveCount(0);
  await release(page);
  await expect(field).toHaveValue('파일-1.txt');
  await expect(field).toBeFocused();
});

test('a waiting F2 is dropped once another text is being typed or a dialog is open', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  const waiting = pane.locator('footer').getByText('실행 대기 중: 이름 변경', { exact: true });
  const dropped = page.getByText('다른 곳을 사용하는 중이라 요청한 작업을 실행하지 않았습니다. 다시 시도하세요.', { exact: true });
  const field = page.getByRole('textbox', { name: '새 이름', exact: true });
  await list.getByRole('option').nth(1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('F2');
  await expect(waiting).toBeVisible();
  await page.keyboard.press('Control+l');
  const address = pane.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await expect(address).toBeFocused();
  await page.keyboard.type('D:');
  await release(page);
  await expect(dropped).toBeVisible();
  await expect(field).toHaveCount(0);
  await expect(address).toBeFocused();
  await expect(address).toHaveValue('D:');
  await page.keyboard.press('Escape');

  await list.getByRole('option').nth(1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('F2');
  await expect(waiting).toBeVisible();
  await openMore(page, 'settings');
  const settings = page.getByRole('dialog', { name: '설정', exact: true });
  await expect(settings).toBeVisible();
  await release(page);
  await expect(dropped).toBeVisible();
  await expect(field).toHaveCount(0);
  await expect(settings).toBeVisible();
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
  await columnTitle(pane, '크기').click();
  await page.waitForTimeout(200);
  expect(await callsOf(page, 'set_listing_view')).toEqual([]);
  await release(page);
  await expect.poll(() => callsOf(page, 'set_listing_view')).toHaveLength(1);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await expect(columnTitle(pane, '크기')).toHaveAccessibleName('크기, 오름차순 정렬됨');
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
  await expect(menu.getByRole('menuitem', { name: '복사', exact: true })).toBeEnabled();
  await page.keyboard.press('Escape');
  await release(page);
});

async function chooseDuringRefresh(page: Page, pane: Locator, list: Locator, row: number, item: string) {
  await list.getByRole('option').nth(row).click();
  await startHeldRefresh(page, pane, list);
  await list.getByRole('option').nth(row).click({ button: 'right' });
  const menu = page.getByRole('menu', { name: '파일 작업 메뉴', exact: true });
  await menu.getByRole('menuitem', { name: item, exact: true }).click();
  await expect(menu).toHaveCount(0);
}

test('a menu item chosen during refresh acts on its entry after rows are inserted above it', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await chooseDuringRefresh(page, pane, list, 1, '이름 변경');
  const waiting = pane.locator('footer').getByText('실행 대기 중: 이름 변경', { exact: true });
  await expect(waiting).toBeVisible();
  await releaseWith(page, [['entry-new', '새-파일.txt'], ['entry-0', '한글.txt'], ['entry-1', '파일-1.txt'], ['entry-2', '파일-2.txt']]);
  const field = page.getByRole('textbox', { name: '새 이름', exact: true });
  await expect(field).toHaveValue('파일-1.txt');
  await expect(field).toBeFocused();
  const [over, row] = [await field.boundingBox(), await list.getByRole('option').filter({ hasText: '파일-1.txt' }).boundingBox()];
  expect(Math.abs(over!.y - row!.y)).toBeLessThan(4);
  await expect(waiting).toHaveCount(0);
});

test('a menu item whose entry vanished during refresh does not run and says so', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await chooseDuringRefresh(page, pane, list, 1, '복사');
  await releaseWith(page, [['entry-0', '한글.txt'], ['entry-2', '파일-2.txt']]);
  await expect(pane.getByRole('alert').filter({ hasText: CHANGED })).toBeVisible();
  await expect(pane.locator('footer').getByText('실행 대기 중', { exact: false })).toHaveCount(0);
  expect(await operationCalls(page)).toEqual([]);
});

test('a menu item is dropped when the selection changes before the refresh finishes', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await chooseDuringRefresh(page, pane, list, 1, '복사');
  await list.getByRole('option').nth(2).click();
  await release(page);
  await expect(pane.getByRole('alert').filter({ hasText: CHANGED })).toBeVisible();
  expect(await operationCalls(page)).toEqual([]);
  await expect(list.getByRole('option').nth(2)).toHaveAttribute('aria-selected', 'true');
});

const UNSETTLED = '새로 고침이 끝나지 않아 요청한 작업을 실행하지 않았습니다. 잠시 후 다시 시도하세요.';

test('a kept open whose refresh outlasts the wait is not run and says why', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page, { clock: true });
  await startHeldRefresh(page, pane, list);
  await list.getByRole('option').nth(2).dblclick();
  await expect(pane.locator('footer').getByText('여는 중: 파일-2.txt', { exact: true })).toBeVisible();
  await page.clock.fastForward(3100);
  await expect(pane.getByRole('alert').filter({ hasText: UNSETTLED })).toBeVisible();
  await expect(pane.getByText('앞선 실행 요청을 처리하고 있습니다', { exact: false })).toHaveCount(0);
  await release(page);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  expect(await callsOf(page, 'activate_entry')).toEqual([]);
});

test('cancelling the refresh drops a kept open and says why', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await startHeldRefresh(page, pane, list);
  await list.getByRole('option').nth(2).dblclick();
  await pane.getByRole('button', { name: '취소', exact: true }).click();
  await expect(pane.getByRole('alert').filter({ hasText: UNSETTLED })).toBeVisible();
  expect(await callsOf(page, 'activate_entry')).toEqual([]);
});

test('Enter on the focused row during refresh opens it after the swap', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await list.getByRole('option').nth(2).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Enter');
  await expect(pane.locator('footer').getByText('여는 중: 파일-2.txt', { exact: true })).toBeVisible();
  expect(await callsOf(page, 'activate_entry')).toEqual([]);
  await release(page);
  await expect.poll(() => callsOf(page, 'activate_entry')).toEqual(['entry-2']);
});

test('an invalid address replaces an earlier launch alert', async ({ page }) => {
  // A project root makes a root-relative address invalid; this fixture's
  // activate_entry reply is not a known fault, so a launch alert appears.
  await installProjects(page, false, false, true, 3); await page.goto('/');
  const pane = page.getByRole('region', { name: '패널 1', exact: true });
  const list = pane.getByRole('listbox');
  const address = pane.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.fill('C:\\Alpha');
  await address.press('Enter');
  await expect(list.getByRole('option')).toHaveCount(3);
  await list.getByRole('option').nth(1).dblclick();
  await expect(pane.getByRole('alert').filter({ hasText: '앱과 연결하지 못했습니다' })).toBeVisible();
  await address.fill('\\relative');
  await address.press('Enter');
  await expect(pane.getByRole('alert').filter({ hasText: '올바른 절대 경로를 입력하세요.' })).toBeVisible();
  await expect(pane.getByRole('alert')).toHaveCount(1);
});

test('the menu Open item chosen during refresh shows the entry name and opens it after the swap', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await chooseDuringRefresh(page, pane, list, 1, '열기');
  await expect(pane.locator('footer').getByText('여는 중: 파일-1.txt', { exact: true })).toBeVisible();
  expect(await callsOf(page, 'activate_entry')).toEqual([]);
  await release(page);
  await expect.poll(() => callsOf(page, 'activate_entry')).toEqual(['entry-1']);
});

test('cancelling the refresh drops a waiting menu item and says why', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await chooseDuringRefresh(page, pane, list, 1, '복사');
  await pane.getByRole('button', { name: '취소', exact: true }).click();
  await expect(pane.getByRole('alert').filter({ hasText: UNSETTLED })).toBeVisible();
  await expect(pane.locator('footer').getByText('실행 대기 중', { exact: false })).toHaveCount(0);
  expect(await operationCalls(page)).toEqual([]);
});

test('the Opening status stays for 1.5 seconds after a quick launch and then clears', async ({ page }) => {
  const { list, pane } = await holdRefreshes(page, { clock: true });
  await list.getByRole('option').nth(2).dblclick();
  const opening = pane.locator('footer').getByText('여는 중: 파일-2.txt', { exact: true });
  await expect(opening).toBeVisible();
  await expect.poll(() => callsOf(page, 'activate_entry')).toEqual(['entry-2']);
  await page.clock.runFor(1499);
  await expect(opening).toBeVisible();
  await page.clock.runFor(1);
  await expect(opening).toHaveCount(0);
});

test('a menu action run at once clears the alert of an earlier action that was not run', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await chooseDuringRefresh(page, pane, list, 1, '복사');
  await releaseWith(page, [['entry-0', '한글.txt'], ['entry-2', '파일-2.txt']]);
  const alert = pane.getByRole('alert').filter({ hasText: CHANGED });
  await expect(alert).toBeVisible();
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await list.getByRole('option').nth(1).click({ button: 'right' });
  await page.getByRole('menu', { name: '파일 작업 메뉴', exact: true }).getByRole('menuitem', { name: '복사', exact: true }).click();
  await expect(alert).toHaveCount(0);
});

test('an empty-space item chosen during refresh runs though the fresh rows take the focus', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  // A folder opened while empty has no focused row until its first entry arrives.
  await page.evaluate(() => Reflect.set(window, 'listingEntries', []));
  const address = pane.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.fill('C:\\Empty');
  await address.press('Enter');
  await expect(list.getByRole('option')).toHaveCount(0);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await startHeldRefresh(page, pane, list);
  await list.click({ button: 'right' });
  await page.getByRole('menu', { name: '파일 작업 메뉴', exact: true }).getByRole('menuitem', { name: '새 폴더', exact: true }).click();
  await expect(pane.locator('footer').getByText('실행 대기 중: 새 폴더', { exact: true })).toBeVisible();
  await releaseWith(page, [['entry-0', '한글.txt']]);
  await expect(page.getByRole('dialog', { name: '새 폴더', exact: true })).toBeVisible();
  await expect(pane.getByRole('alert').filter({ hasText: CHANGED })).toHaveCount(0);
});

test('a Windows command chosen during refresh runs after the swap', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await page.evaluate(() => {
    localStorage.setItem('projectpane.pref.menuPrograms', JSON.stringify({ 'verb:code': { items: true } }));
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__');
    const previous = bridge.invoke;
    const runs: unknown[] = [];
    Reflect.set(window, 'verbRuns', runs);
    bridge.invoke = async (command: string, args: unknown) => {
      if (command === 'installed_menu_programs') return { programs: [{ id: 'verb:code', name: 'Code로 열기', items: true, space: false }], commands: [{ id: 'file|code', label: 'Code로 열기', program: 'verb:code' }] };
      if (command === 'run_static_verb') { runs.push(structuredClone(args)); return null; }
      return previous(command, args);
    };
  });
  const runs = () => page.evaluate(() => Reflect.get(window, 'verbRuns') as unknown[]);
  const menu = page.getByRole('menu', { name: '파일 작업 메뉴', exact: true });
  // The first menu asks Windows for the commands; the one during the refresh reuses them.
  await list.getByRole('option').nth(1).click({ button: 'right' });
  await expect(menu.getByRole('menuitem', { name: 'Code로 열기', exact: true })).toBeVisible();
  await page.keyboard.press('Escape');
  await startHeldRefresh(page, pane, list);
  await list.getByRole('option').nth(1).click({ button: 'right' });
  await menu.getByRole('menuitem', { name: 'Code로 열기', exact: true }).click();
  await expect(menu).toHaveCount(0);
  await expect(pane.locator('footer').getByText('실행 대기 중: Code로 열기', { exact: true })).toBeVisible();
  expect(await runs()).toEqual([]);
  await release(page);
  await expect.poll(runs).toHaveLength(1);
  expect((await runs())[0]).toMatchObject({ entryId: 'entry-1', verbId: 'file|code' });
});

// ALZip, turned on for both menus, with one submenu for anything that is asked about. An entry
// that is gone fails, and the empty space offers nothing.
const installExtension = (page: Page) => page.evaluate(() => {
    localStorage.setItem('projectpane.pref.menuPrograms', JSON.stringify({ 'ext:alzip': { items: true, space: true } }));
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__');
    const previous = bridge.invoke;
    const runs: unknown[] = [];
    const asked: string[][] = [];
    Object.assign(window, { extensionRuns: runs, extensionAsked: asked });
    bridge.invoke = async (command: string, args: { entryIds: string[] }) => {
      if (command === 'installed_menu_programs') return { programs: [{ id: 'ext:alzip', name: 'ALZip', items: true, space: true }], commands: [] };
      if (command === 'list_static_verbs') return [];
      if (command === 'list_extension_items') {
        asked.push(args.entryIds);
        const entries = Reflect.get(window, 'listingEntries') as { id: string }[] | undefined;
        if (entries && args.entryIds.some(id => !entries.some(entry => entry.id === id))) throw { code: 'not_found' };
        if (!args.entryIds.length) return [];
        return [{ program: 'ext:alzip', class: '{4EB37360-49E8-11D3-95B5-004033382980}', items: [{ label: '다른 형식', command: null, disabled: false, children: [{ label: '7z로 압축', command: 2, disabled: false, children: [] }] }] }];
      }
      if (command === 'run_extension_item') { runs.push(structuredClone(args)); return true; }
      return previous(command, args);
    };
});

test('an item of an extension\'s submenu chosen during refresh runs after the swap', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await installExtension(page);
  const runs = () => page.evaluate(() => Reflect.get(window, 'extensionRuns') as unknown[]);
  await list.getByRole('option').nth(1).click({ button: 'right' });
  await page.getByRole('menuitem', { name: '프로그램 더 보기', exact: true }).click();
  const formats = page.getByRole('menuitem', { name: '다른 형식', exact: true });
  await formats.waitFor();
  await page.waitForTimeout(450);
  // The refresh starts while the menu is open, as after a change on the disk.
  await page.evaluate(() => Reflect.set(window, 'holdRefresh', true));
  await pane.getByRole('button', { name: '새로 고침', exact: true }).evaluate(button => (button as HTMLButtonElement).click());
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await formats.click();
  await page.getByRole('menuitem', { name: '7z로 압축', exact: true }).click();
  await expect(page.getByRole('menu')).toHaveCount(0);
  await expect(pane.locator('footer').getByText('실행 대기 중: 7z로 압축', { exact: true })).toBeVisible();
  expect(await runs()).toEqual([]);
  await release(page);
  await expect.poll(runs).toHaveLength(1);
  expect((await runs())[0]).toMatchObject({ entryIds: ['entry-1'], command: 2, label: '7z로 압축' });
});

test('extension items leave an open menu when their entry disappears', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await installExtension(page);
  await list.getByRole('option').nth(1).click({ button: 'right' });
  await page.getByRole('menuitem', { name: '프로그램 더 보기', exact: true }).click();
  const formats = page.getByRole('menuitem', { name: '다른 형식', exact: true });
  await formats.waitFor();
  // The entry is deleted on the disk while its menu is open.
  await page.evaluate(() => Reflect.set(window, 'holdRefresh', true));
  await pane.getByRole('button', { name: '새로 고침', exact: true }).evaluate(button => (button as HTMLButtonElement).click());
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await releaseWith(page, [['entry-0', '한글.txt'], ['entry-2', '셋.txt']]);
  await expect(list.getByRole('option')).toHaveCount(2);
  // The menu is now the one of the empty space: what was offered for the entry
  // must not run on the folder.
  await expect(page.getByRole('menuitem', { name: '탐색기에서 해당 폴더 열기', exact: true })).toBeVisible();
  await expect(formats).toHaveCount(0);
  await expect.poll(() => page.evaluate(() => (Reflect.get(window, 'extensionAsked') as string[][]).at(-1))).toEqual([]);
});

test('an open menu keeps its items while a refresh looks for the row that moved', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await page.evaluate(() => {
    localStorage.setItem('projectpane.pref.menuPrograms', JSON.stringify({ 'verb:scan': { items: true }, 'verb-type': { items: true } }));
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__');
    const previous = bridge.invoke;
    // The pane's helper answers one request at a time: the first question for the type meets another.
    let refused = false;
    bridge.invoke = async (command: string, args: unknown) => {
      if (command === 'installed_menu_programs') return { programs: [{ id: 'verb:scan', name: '검사', items: true, space: false }, { id: 'verb-type', name: 'type', items: true, space: false }], commands: [{ id: 'file|scan', label: '검사', program: 'verb:scan' }] };
      if (command === 'list_static_verbs') {
        if (!refused) { refused = true; throw { code: 'busy' }; }
        return [{ id: 'file|convert', label: '변환', program: 'verb-type' }];
      }
      if (command === 'locate_entry' && Reflect.get(window, 'holdLocate')) await new Promise(resolve => Reflect.set(window, 'answerLocate', resolve));
      return previous(command, args);
    };
  });
  // Reads the programs again, now with the ones above.
  await page.getByRole('button', { name: '더 보기' }).click();
  await page.getByRole('menuitem', { name: '설정' }).click();
  await page.getByRole('dialog', { name: '설정', exact: true }).getByRole('checkbox', { name: '검사, 파일·폴더', exact: true }).waitFor();
  await page.getByRole('dialog', { name: '설정', exact: true }).getByRole('button', { name: '닫기', exact: true }).click();
  await list.getByRole('option').nth(1).click({ button: 'right' });
  const menu = page.getByRole('menu', { name: '파일 작업 메뉴', exact: true });
  const items = () => menu.locator(':scope > button').allInnerTexts();
  const before = await items();
  expect(before).toEqual(expect.arrayContaining(['연결 프로그램…', '검사', '프로그램 더 보기']));
  await page.getByRole('menuitem', { name: '프로그램 더 보기', exact: true }).click();
  const more = page.getByRole('menu', { name: '프로그램 더 보기', exact: true }).getByRole('menuitem');
  await expect(more).toHaveText(['변환']);
  await page.evaluate(() => { Reflect.set(window, 'holdRefresh', true); Reflect.set(window, 'holdLocate', true); });
  await pane.getByRole('button', { name: '새로 고침', exact: true }).evaluate(button => (button as HTMLButtonElement).click());
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await releaseWith(page, [['entry-new', '새-파일.txt'], ['entry-0', '한글.txt'], ['entry-1', '파일-1.txt'], ['entry-2', '파일-2.txt']]);
  await expect(list.getByRole('option')).toHaveCount(4);
  await expect.poll(() => page.evaluate(() => typeof Reflect.get(window, 'answerLocate'))).toBe('function');
  expect(await items()).toEqual(before);
  await expect(more).toHaveText(['변환']);
  await page.evaluate(() => { Reflect.set(window, 'holdLocate', false); Reflect.get(window, 'answerLocate')(); });
  await expect(list.getByRole('option', { selected: true })).toContainText('파일-1.txt');
  expect(await items()).toEqual(before);
  await expect(more).toHaveText(['변환']);
  await page.keyboard.press('Escape');
  await expect(page.getByRole('menuitem', { name: '프로그램 더 보기', exact: true })).toBeFocused();
});

test('a submenu that loses its items during a refresh keeps the keyboard', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await installExtension(page);
  await list.getByRole('option').nth(1).click({ button: 'right' });
  await page.getByRole('menuitem', { name: '프로그램 더 보기', exact: true }).click();
  await expect(page.getByRole('menuitem', { name: '다른 형식', exact: true })).toBeFocused();
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__');
    const previous = bridge.invoke;
    bridge.invoke = (command: string, args: unknown) => command === 'list_extension_items' ? Promise.resolve([]) : previous(command, args);
    Reflect.set(window, 'holdRefresh', true);
  });
  await pane.getByRole('button', { name: '새로 고침', exact: true }).evaluate(button => (button as HTMLButtonElement).click());
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await release(page);
  const more = page.getByRole('menu', { name: '프로그램 더 보기', exact: true });
  await expect(more.getByRole('menuitem')).toHaveText(['표시할 항목이 없습니다']);
  await expect(more).toBeFocused();
});

test('Escape still closes a menu whose focused item disappeared', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await list.getByRole('option').nth(1).click({ button: 'right' });
  await expect(page.getByRole('menuitem', { name: '열기', exact: true })).toBeFocused();
  await page.evaluate(() => Reflect.set(window, 'holdRefresh', true));
  await pane.getByRole('button', { name: '새로 고침', exact: true }).evaluate(button => (button as HTMLButtonElement).click());
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await releaseWith(page, [['entry-0', '한글.txt'], ['entry-2', '셋.txt']]);
  // The entry is gone, so its menu became the one of the empty space.
  await expect(page.getByRole('menuitem', { name: '탐색기에서 해당 폴더 열기', exact: true })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('menu')).toHaveCount(0);
});
