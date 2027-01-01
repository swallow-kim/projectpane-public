import { expect, test, type Locator, type Page } from '@playwright/test';
import { CHANGED, callsOf, holdRefreshes, release, releaseWith, startHeldRefresh, UNCOPIED, UNSETTLED } from './refresh-fixture';
import { openMore } from './v2-ui-fixture';

// Keys pressed in the list while it is being read, sorted, filtered or refreshed,
// or while a selection is still collected, run in order once the list can act.

type Call = { command: string; args: { request?: { selection?: { entryIds: string[] }; destination?: string }; action?: string } };
const calls = (page: Page, command: string) => page.evaluate(name => (Reflect.get(window, 'p4Calls') as Call[]).filter(call => call.command === name).map(call => call.args), command);
/** The entries of each cut. */
const cuts = async (page: Page) => (await calls(page, 'capture_transfer')).map(args => args.request?.selection?.entryIds);
/** The entries of each copy. */
const copies = async (page: Page) => (await calls(page, 'append_copy_capture')).map(args => args.request?.selection?.entryIds);
const pastes = async (page: Page) => (await calls(page, 'begin_copy_job')).map(args => args.request?.destination);
const waiting = (pane: Locator, label: string) => pane.locator('footer').getByText(`실행 대기 중: ${label}`, { exact: true });
const holdCommand = (page: Page, command: string) => page.evaluate(name => Reflect.set(window, 'holdCommand', name), command);
const row = (list: Locator, index: number) => list.getByRole('option').nth(index);

test('Ctrl+C during a refresh copies after the swap', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Control+c');
  await expect(waiting(pane, '복사')).toBeVisible();
  expect(await copies(page)).toEqual([]);
  await release(page);
  await expect.poll(() => copies(page)).toEqual([['entry-1']]);
  await expect(waiting(pane, '복사')).toHaveCount(0);
});

test('Ctrl+X during a refresh cuts after the swap', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Control+x');
  await expect(waiting(pane, '잘라내기')).toBeVisible();
  await release(page);
  await expect.poll(() => cuts(page)).toEqual([['entry-1']]);
});

test('Ctrl+X of an entry that vanished in the refresh cuts nothing and says so', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Control+x');
  await releaseWith(page, [['entry-0', '한글.txt'], ['entry-2', '파일-2.txt']]);
  await expect(pane.getByRole('alert').filter({ hasText: CHANGED })).toBeVisible();
  expect(await cuts(page)).toEqual([]);
});

test('Ctrl+V pressed three times during a refresh pastes once, whatever is selected', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  for (let press = 0; press < 3; press++) await list.press('Control+v');
  await expect(waiting(pane, '붙여넣기')).toBeVisible();
  await row(list, 2).click();
  expect(await pastes(page)).toEqual([]);
  // For a folder of this PC the clipboard is only looked at when the paste runs.
  expect([...await calls(page, 'clipboard_sequence'), ...await calls(page, 'clipboard_state')]).toEqual([]);
  await release(page);
  await expect.poll(() => pastes(page)).toHaveLength(1);
  expect([...await calls(page, 'clipboard_sequence'), ...await calls(page, 'clipboard_state')]).toEqual([{}]);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await page.waitForTimeout(300);
  expect(await pastes(page)).toHaveLength(1);
  await expect(pane.getByRole('alert').filter({ hasText: CHANGED })).toHaveCount(0);
});

for (const [key, title] of [['Delete', '휴지통으로 이동'], ['Shift+Delete', '영구 삭제']] as const) test(`${key} during a refresh asks after the swap`, async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press(key);
  await expect(waiting(pane, title)).toBeVisible();
  await expect(page.locator('dialog[open]')).toHaveCount(0);
  await release(page);
  await expect(page.locator('dialog[open]')).toHaveCount(1);
  await expect(page.locator('dialog[open]')).toContainText('entry-1');
});

for (const [key, action] of [['Alt+Enter', 'properties'], ['Control+Shift+c', 'absolute_path']] as const) test(`${key} during a refresh runs after the swap`, async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press(key);
  expect(await calls(page, 'export_to_explorer')).toEqual([]);
  await release(page);
  await expect.poll(async () => (await calls(page, 'export_to_explorer')).map(args => args.action ?? (args.request as { action?: string } | undefined)?.action)).toEqual([action]);
});

test('Ctrl+A then Ctrl+X during a refresh cuts everything the fresh list holds', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await startHeldRefresh(page, pane, list);
  await list.press('Control+a');
  await list.press('Control+x');
  await expect(waiting(pane, '모두 선택')).toBeVisible();
  await releaseWith(page, [['entry-0', '한글.txt'], ['entry-1', '파일-1.txt'], ['entry-2', '파일-2.txt'], ['entry-new', '새-파일.txt']]);
  await expect.poll(() => cuts(page)).toEqual([['entry-0', 'entry-1', 'entry-2', 'entry-new']]);
  await expect(pane.locator('.selection-status')).toHaveText('4개 선택');
});

test('Ctrl+X right after Ctrl+A cuts all of them once they are selected', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page, { entries: 200 });
  await row(list, 1).click();
  await holdCommand(page, 'read_listing');
  await list.press('Control+a');
  await expect(pane.getByText('선택 중…', { exact: true })).toBeVisible();
  await list.press('Control+x');
  await expect(waiting(pane, '잘라내기')).toBeVisible();
  expect(await cuts(page)).toEqual([]);
  await release(page);
  await expect.poll(async () => (await cuts(page)).map(ids => ids?.length)).toEqual([200]);
});

test('an arrow key then Ctrl+X during a refresh cuts the row the arrow goes to', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 0).click();
  await startHeldRefresh(page, pane, list);
  await list.press('ArrowDown');
  await list.press('Control+x');
  await releaseWith(page, [['entry-new', '새-파일.txt'], ['entry-0', '한글.txt'], ['entry-1', '파일-1.txt'], ['entry-2', '파일-2.txt']]);
  await expect.poll(() => cuts(page)).toEqual([['entry-1']]);
  await expect(list.locator('[data-entry-id="entry-1"]')).toHaveAttribute('aria-selected', 'true');
  await expect(list.locator('[data-entry-id="entry-1"]')).toHaveAttribute('data-focused', 'true');
  await expect(list.locator('[aria-selected="true"]')).toHaveCount(1);
});

test('Ctrl+C then Ctrl+V during a refresh pastes what was just copied', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Control+c');
  await list.press('Control+v');
  await release(page);
  await expect.poll(() => pastes(page)).toHaveLength(1);
  expect(await copies(page)).toEqual([['entry-1']]);
  // Read from the app's copy, not from what Windows held before it.
  expect(await calls(page, 'capture_copy_clipboard')).toEqual([]);
});

test('Ctrl+A and Ctrl+C pressed before a folder was read run once it is', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await page.evaluate(() => Reflect.set(window, 'holdRefresh', true));
  const address = pane.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.fill('C:\\Elsewhere'); await address.press('Enter');
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await list.focus();
  await page.keyboard.press('Control+a');
  await page.keyboard.press('Control+c');
  await expect(pane.locator('.selection-feedback')).toHaveCount(0);
  await release(page);
  await expect.poll(() => copies(page)).toEqual([['entry-0', 'entry-1', 'entry-2']]);
});

test('Ctrl+V pressed before a folder was read pastes into that folder', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await page.evaluate(() => Reflect.set(window, 'holdRefresh', true));
  const address = pane.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.fill('C:\\Elsewhere'); await address.press('Enter');
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await list.focus();
  await page.keyboard.press('Control+v');
  await release(page);
  await expect.poll(() => pastes(page)).toEqual(['C:\\Elsewhere']);
});

test('Ctrl+C while a sort is applied copies once the rows are back', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await holdCommand(page, 'set_listing_view');
  await pane.getByRole('button', { name: /^크기/ }).first().click();
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await list.focus();
  await page.keyboard.press('Control+c');
  await expect(waiting(pane, '복사')).toBeVisible();
  await release(page);
  await expect.poll(() => copies(page)).toEqual([['entry-1']]);
});

test('F2 right after an arrow key whose row is still read edits that row', async ({ page }) => {
  const { list } = await holdRefreshes(page, { entries: 600 });
  await row(list, 0).click();
  await holdCommand(page, 'read_listing');
  await list.press('End');
  await list.press('F2');
  await release(page);
  await expect(page.getByRole('textbox', { name: '새 이름', exact: true })).toHaveValue('파일-599.txt');
});

test('Enter right after End opens the last row', async ({ page }) => {
  const { list } = await holdRefreshes(page, { entries: 600 });
  await row(list, 0).click();
  await holdCommand(page, 'read_listing');
  await list.press('End');
  await list.press('Enter');
  await release(page);
  await expect.poll(() => callsOf(page, 'activate_entry')).toEqual(['entry-599']);
});

test('the menu key right after Ctrl+A opens the menu of the whole selection', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page, { entries: 200 });
  await row(list, 0).click();
  await holdCommand(page, 'read_listing');
  await list.press('Control+a');
  await list.press('ContextMenu');
  await release(page);
  await expect(page.getByRole('menu', { name: '파일 작업 메뉴', exact: true })).toBeVisible();
  await expect(pane.locator('.selection-status')).toHaveText('200개 선택');
});

test('keys waiting for a refresh that does not finish are not run and say why', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page, { clock: true });
  await startHeldRefresh(page, pane, list);
  await list.press('Control+a');
  await list.press('Control+x');
  await page.clock.fastForward(3100);
  await expect(pane.getByRole('alert').filter({ hasText: UNSETTLED })).toBeVisible();
  await expect(pane.locator('footer').getByText('실행 대기 중', { exact: false })).toHaveCount(0);
  await release(page);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await page.clock.fastForward(500);
  expect(await cuts(page)).toEqual([]);
});

test('Escape forgets the waiting keys', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page, { entries: 200 });
  await row(list, 0).click();
  await holdCommand(page, 'read_listing');
  await list.press('Control+a');
  await list.press('Control+x');
  await list.press('Escape');
  await expect(pane.locator('footer').getByText('실행 대기 중', { exact: false })).toHaveCount(0);
  await release(page);
  await page.waitForTimeout(300);
  expect(await cuts(page)).toEqual([]);
  await expect(pane.getByRole('alert')).toHaveCount(0);
});

test('choosing another row while keys wait drops them and says so', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page, { entries: 200 });
  await row(list, 0).click();
  await holdCommand(page, 'read_listing');
  await list.press('Control+a');
  await list.press('Control+x');
  await row(list, 2).click();
  await expect(pane.getByRole('alert').filter({ hasText: CHANGED })).toBeVisible();
  await release(page);
  await page.waitForTimeout(300);
  expect(await cuts(page)).toEqual([]);
  await expect(row(list, 2)).toHaveAttribute('aria-selected', 'true');
  await expect(pane.locator('.selection-status')).toHaveText('1개 선택');
});

test('a selection that could not be made drops the keys that waited for it', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page, { entries: 200 });
  await row(list, 0).click();
  await holdCommand(page, 'read_listing');
  await list.press('Control+a');
  await list.press('Control+x');
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'); const previous = bridge.invoke;
    bridge.invoke = (command: string, args: unknown) => command === 'read_listing' ? Promise.reject({ code: 'access_denied' }) : previous(command, args);
  });
  await release(page);
  await expect(pane.locator('.selection-feedback[role=alert]')).toBeVisible();
  await page.waitForTimeout(300);
  expect(await cuts(page)).toEqual([]);
});

test('waiting keys are dropped when a dialog opened meanwhile', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await startHeldRefresh(page, pane, list);
  await list.press('Control+a');
  await list.press('Control+x');
  await openMore(page, 'settings');
  await expect(page.getByRole('dialog', { name: '설정', exact: true })).toBeVisible();
  await release(page);
  await expect(page.getByText('다른 곳을 사용하는 중이라 요청한 작업을 실행하지 않았습니다. 다시 시도하세요.', { exact: true })).toBeVisible();
  expect(await cuts(page)).toEqual([]);
});

test('keys after one that opens a dialog are not given to the dialog', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Delete');
  await list.press('Enter');
  await release(page);
  await expect(page.locator('dialog[open]')).toHaveCount(1);
  await page.waitForTimeout(300);
  await expect(page.locator('dialog[open]')).toHaveCount(1);
  expect(await calls(page, 'begin_delete_job')).toEqual([]);
  expect(await callsOf(page, 'activate_entry')).toEqual([]);
});

test('a paste in the other pane waits for a cut that still waits for its list', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  const other = await secondPane(page);
  await earlier(page, list, 'Control+x');
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Control+x');
  await expect(waiting(pane, '잘라내기')).toBeVisible();
  await other.getByRole('listbox').focus();
  await page.keyboard.press('Control+v');
  await expect(waiting(other, '붙여넣기')).toBeVisible();
  expect(await pasted(page)).toEqual([]);
  await release(page);
  await expect.poll(async () => (await calls(page, 'prepare_transfer')).length).toBe(1);
  expect((await cuts(page)).at(-1)).toEqual(['entry-1']);
  expect((await transfers(page))).toEqual([(await lastCut(page))]);
});

test('a paste pressed after a copy that failed does not paste what was copied earlier', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await page.evaluate(() => Reflect.set(window, 'p4AppendError', 'access_denied'));
  await startHeldRefresh(page, pane, list);
  await list.press('Control+c');
  await list.press('Control+v');
  await release(page);
  await expect(page.getByRole('alert').filter({ hasText: '선택 항목 수집' })).toBeVisible();
  await page.waitForTimeout(300);
  expect(await pastes(page)).toEqual([]);
});

test('a paste pressed after a copy whose entry vanished does not paste what was copied earlier', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Control+c');
  await list.press('Control+v');
  await releaseWith(page, [['entry-0', '한글.txt'], ['entry-2', '파일-2.txt']]);
  await expect(pane.getByRole('alert').filter({ hasText: CHANGED })).toBeVisible();
  await page.waitForTimeout(300);
  expect(await pastes(page)).toEqual([]);
});

test('an arrow key whose row vanished in the refresh moves nothing and drops what follows', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('ArrowDown');
  await list.press('Control+x');
  await releaseWith(page, [['entry-0', '한글.txt'], ['entry-2', '파일-2.txt']]);
  await expect(pane.getByRole('alert').filter({ hasText: CHANGED })).toBeVisible();
  await page.waitForTimeout(300);
  expect(await cuts(page)).toEqual([]);
});

test('keys waiting for a folder that cannot be read are forgotten', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await page.evaluate(() => {
    Reflect.set(window, 'holdRefresh', true);
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'); const previous = bridge.invoke;
    bridge.invoke = async (command: string, args: unknown) => {
      const value = await previous(command, args);
      if (command === 'start_listing' && Reflect.get(window, 'failListing')) throw { code: 'access_denied' };
      return value;
    };
  });
  await startHeldRefresh(page, pane, list);
  await list.press('Control+a');
  await list.press('Control+x');
  await page.evaluate(() => Reflect.set(window, 'failListing', true));
  await release(page);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await expect(pane.locator('footer').getByText('실행 대기 중', { exact: false })).toHaveCount(0);
  await page.evaluate(() => Reflect.set(window, 'failListing', false));
  await pane.getByRole('button', { name: '새로 고침', exact: true }).click();
  await expect(row(list, 0)).toBeVisible();
  await page.waitForTimeout(300);
  expect(await cuts(page)).toEqual([]);
});

test('a copy that failed does not swallow a paste asked for later', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await page.evaluate(() => Reflect.set(window, 'p4AppendError', 'access_denied'));
  await startHeldRefresh(page, pane, list);
  await list.press('Control+c');
  await release(page);
  await expect(page.getByRole('alert').filter({ hasText: '선택 항목 수집' })).toBeVisible();
  await startHeldRefresh(page, pane, list);
  // The arrow makes the paste wait in the same queue.
  await list.press('ArrowDown');
  await list.press('Control+v');
  await release(page);
  await expect.poll(() => pastes(page)).toHaveLength(1);
});

test('keys pressed after F2 do not move the selection away from the name being edited', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('F2');
  await list.press('ArrowDown');
  await list.press('Control+x');
  await release(page);
  await expect(page.getByRole('textbox', { name: '새 이름', exact: true })).toHaveValue('파일-1.txt');
  await page.waitForTimeout(300);
  await expect(page.getByRole('textbox', { name: '새 이름', exact: true })).toBeFocused();
  await expect(row(list, 1)).toHaveAttribute('aria-selected', 'true');
  expect(await cuts(page)).toEqual([]);
});

test('letters typed to jump during a refresh find their row before the next shortcut', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('projectpane.pref.typing', '"jump"'));
  const { pane, list } = await holdRefreshes(page);
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'); const previous = bridge.invoke;
    bridge.invoke = (command: string, args: { identity?: unknown }) => command === 'find_entry' ? Promise.resolve({ identity: args.identity, revision: 0, index: 2, entryId: 'entry-2' }) : previous(command, args);
  });
  await row(list, 0).click();
  await startHeldRefresh(page, pane, list);
  await list.press('z');
  await list.press('Control+x');
  await release(page);
  await expect.poll(() => cuts(page)).toEqual([['entry-2']]);
});

// A paste acts on what was copied when it was pressed. These start with an earlier copy or cut in the app.
const earlier = async (page: Page, list: Locator, key: 'Control+c' | 'Control+x') => {
  await row(list, 0).click(); await list.press(key);
  await expect(page.locator('.transfer-status')).toContainText(key === 'Control+c' ? '복사 1개' : '잘라내기 1개');
  await expect(page.locator('.transfer-status')).not.toContainText(/수집|전달/);
};
/** Every request that would copy or move items somewhere. */
const pasted = async (page: Page) => [...await calls(page, 'begin_copy_job'), ...await calls(page, 'prepare_transfer'), ...await calls(page, 'capture_copy_clipboard')];
/** The token of each move that was asked for, and of the last cut. */
const transfers = async (page: Page) => (await calls(page, 'prepare_transfer')).map(args => (args.request as { token?: string } | undefined)?.token);
const lastCut = (page: Page) => page.evaluate(() => Reflect.get(window, 'cutTokens').at(-1) as string);
const secondPane = async (page: Page) => {
  const other = page.getByRole('region', { name: '패널 2', exact: true });
  const address = other.getByRole('textbox', { name: '패널 2 주소', exact: true });
  await address.fill('C:\\Other'); await address.press('Enter');
  await expect(row(other.getByRole('listbox'), 0)).toBeVisible();
  return other;
};

test('a paste held while a copy is still collected is dropped when that copy fails', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await earlier(page, list, 'Control+x');
  await row(list, 1).click();
  await holdCommand(page, 'append_copy_capture');
  await list.press('Control+c');
  await expect(page.locator('.transfer-status')).toContainText('선택 항목 수집');
  await startHeldRefresh(page, pane, list);
  await list.press('Control+v');
  await page.evaluate(() => Reflect.set(window, 'p4AppendError', 'access_denied'));
  await release(page);
  await expect(pane.getByRole('alert').filter({ hasText: UNCOPIED })).toBeVisible();
  await page.waitForTimeout(300);
  expect(await pasted(page)).toEqual([]);
});

test('a paste held after a cut that failed is dropped although an earlier cut is gone', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await earlier(page, list, 'Control+x');
  await row(list, 1).click();
  await page.evaluate(() => Reflect.set(window, 'p4CaptureTransferError', 'not_found'));
  await startHeldRefresh(page, pane, list);
  await list.press('Control+x');
  await list.press('Control+v');
  await release(page);
  await expect(pane.getByRole('alert').filter({ hasText: UNCOPIED })).toBeVisible();
  await expect(page.getByRole('alert').filter({ hasText: '선택 항목 수집' })).toBeVisible();
  await page.waitForTimeout(300);
  expect(await pasted(page)).toEqual([]);
});

test('a paste held in the other pane is dropped when the cut it was for did not happen', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  const other = await secondPane(page);
  await earlier(page, list, 'Control+x');
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await startHeldRefresh(page, other, other.getByRole('listbox'));
  await list.press('Control+x');
  await expect(waiting(pane, '잘라내기')).toBeVisible();
  await other.getByRole('listbox').press('Control+v');
  await expect(waiting(other, '붙여넣기')).toBeVisible();
  await page.evaluate(entries => Reflect.set(window, 'listingEntries', entries), [{ id: 'entry-0', name: '한글.txt' }]);
  await release(page, 0);
  await expect(pane.getByRole('alert').filter({ hasText: CHANGED })).toBeVisible();
  await release(page);
  await expect(other.getByRole('alert').filter({ hasText: UNCOPIED })).toBeVisible();
  await page.waitForTimeout(300);
  expect(await pasted(page)).toEqual([]);
});

test('a paste held in the other pane does not paste what was copied after it was pressed', async ({ page }) => {
  const { list } = await holdRefreshes(page);
  const other = await secondPane(page);
  await earlier(page, list, 'Control+c');
  await startHeldRefresh(page, other, other.getByRole('listbox'));
  await other.getByRole('listbox').press('Control+v');
  await expect(waiting(other, '붙여넣기')).toBeVisible();
  await row(list, 1).click(); await list.press('Control+c');
  await expect.poll(async () => (await copies(page)).at(-1)).toEqual(['entry-1']);
  await expect(page.locator('.transfer-status')).not.toContainText(/수집|전달/);
  await release(page);
  await expect(other.getByRole('alert').filter({ hasText: UNCOPIED })).toBeVisible();
  await page.waitForTimeout(300);
  expect(await pasted(page)).toEqual([]);
});

test('a paste held in the other pane after a finished cut moves it', async ({ page }) => {
  const { list } = await holdRefreshes(page);
  const other = await secondPane(page);
  await earlier(page, list, 'Control+x');
  await startHeldRefresh(page, other, other.getByRole('listbox'));
  await other.getByRole('listbox').press('Control+v');
  await release(page);
  await expect.poll(async () => (await calls(page, 'prepare_transfer')).length).toBe(1);
});

const answerFind = (page: Page, answer: 'busy' | 'none') => page.evaluate(kind => {
  const bridge = Reflect.get(window, '__TAURI_INTERNALS__'); const previous = bridge.invoke;
  Reflect.set(window, 'finds', []);
  bridge.invoke = (command: string, args: { identity?: unknown; prefix?: string }) => {
    if (command !== 'find_entry') return previous(command, args);
    Reflect.get(window, 'finds').push(args.prefix);
    return kind === 'busy' ? Promise.reject({ code: 'stale_request' }) : Promise.resolve({ identity: args.identity, revision: 0, index: null, entryId: null });
  };
}, answer);

test('a search for a typed letter that fails drops the shortcut after it', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('projectpane.pref.typing', '"jump"'));
  const { pane, list } = await holdRefreshes(page);
  await answerFind(page, 'busy');
  await row(list, 0).click();
  await startHeldRefresh(page, pane, list);
  await list.press('z');
  await list.press('Control+x');
  await release(page);
  await expect(pane.getByRole('alert').filter({ hasText: CHANGED })).toBeVisible();
  await page.waitForTimeout(300);
  expect(await cuts(page)).toEqual([]);
});

test('letters typed with a pause while the list is read search one by one', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('projectpane.pref.typing', '"jump"'));
  const { pane, list } = await holdRefreshes(page);
  await answerFind(page, 'none');
  await row(list, 0).click();
  await startHeldRefresh(page, pane, list);
  await list.press('a');
  await page.waitForTimeout(1100);
  await list.press('b');
  await list.press('c');
  await release(page);
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'finds'))).toEqual(['a', 'b', 'bc']);
});

test('changing the filter drops the keys pressed for the list before it', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await startHeldRefresh(page, pane, list);
  await list.press('Control+a');
  await list.press('Control+x');
  await pane.getByRole('searchbox', { name: '패널 1 이름 필터', exact: true }).fill('파일');
  await expect(pane.getByRole('alert').filter({ hasText: CHANGED })).toBeVisible();
  await release(page);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await page.waitForTimeout(300);
  expect(await cuts(page)).toEqual([]);
});

test('Backspace that shortens the filter drops the keys pressed before it', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await pane.getByRole('searchbox', { name: '패널 1 이름 필터', exact: true }).fill('파일');
  await expect.poll(async () => (await callsOf(page, 'set_listing_view')).length).toBeGreaterThan(0);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await holdCommand(page, 'set_listing_view');
  await pane.getByRole('button', { name: /^크기/ }).first().click();
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await list.press('Control+a');
  await list.press('Control+x');
  await list.press('Backspace');
  await expect(pane.getByRole('alert').filter({ hasText: CHANGED })).toBeVisible();
  await release(page);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await page.waitForTimeout(300);
  expect(await cuts(page)).toEqual([]);
});

const openPart = async (page: Page, pane: Locator) => {
  await page.evaluate(() => Reflect.set(window, 'partialListing', true));
  await holdCommand(page, 'read_listing');
  const address = pane.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.fill('C:\\Elsewhere'); await address.press('Enter');
  const list = pane.getByRole('listbox');
  await expect(list.getByRole('option')).toHaveCount(2);
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await list.focus();
  return list;
};

test('arrow keys and Enter work at once on the rows of a folder still being read', async ({ page }) => {
  const { pane } = await holdRefreshes(page);
  const list = await openPart(page, pane);
  await page.keyboard.press('ArrowDown');
  await expect(row(list, 1)).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Enter');
  await expect(waiting(pane, '열기')).toHaveCount(0);
  // The read of the next rows is held here, and the app asks for one thing at a time.
  await release(page);
  await expect.poll(() => callsOf(page, 'activate_entry')).toEqual(['entry-1']);
});

test('Ctrl+X on a row of a folder still being read cuts it once the folder is read', async ({ page }) => {
  const { pane } = await holdRefreshes(page);
  const list = await openPart(page, pane);
  await page.keyboard.press('ArrowDown');
  await expect(row(list, 1)).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Control+x');
  await expect(waiting(pane, '잘라내기')).toBeVisible();
  await release(page);
  await expect.poll(() => cuts(page)).toEqual([['entry-1']]);
});

test('Enter pressed before a folder was read opens its first row', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await page.evaluate(() => Reflect.set(window, 'holdRefresh', true));
  const address = pane.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.fill('C:\\Elsewhere'); await address.press('Enter');
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await list.focus();
  await page.keyboard.press('Enter');
  await release(page);
  await expect.poll(() => callsOf(page, 'activate_entry')).toEqual(['entry-0']);
});

test('a shortcut that does not fit the selection does not swallow the next one', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await startHeldRefresh(page, pane, list);
  await list.press('Control+a');
  await list.press('F2');
  await list.press('Control+x');
  await release(page);
  await expect.poll(() => cuts(page)).toEqual([['entry-0', 'entry-1', 'entry-2']]);
});

test('keys waiting while text is composed in another field are dropped with a notice', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await startHeldRefresh(page, pane, list);
  await list.press('Control+a');
  await list.press('Control+c');
  const address = pane.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.focus();
  await address.dispatchEvent('compositionstart');
  await release(page);
  await expect(page.getByText('다른 곳을 사용하는 중이라 요청한 작업을 실행하지 않았습니다. 다시 시도하세요.', { exact: true })).toBeVisible();
  expect(await copies(page)).toEqual([]);
});

test('Escape forgets a single waiting shortcut and lets the refresh go on', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Control+x');
  await expect(waiting(pane, '잘라내기')).toBeVisible();
  await list.press('Escape');
  await expect(waiting(pane, '잘라내기')).toHaveCount(0);
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await release(page);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await expect(row(list, 1)).toHaveAttribute('aria-selected', 'true');
  await page.waitForTimeout(300);
  expect(await cuts(page)).toEqual([]);
  await expect(pane.getByRole('alert')).toHaveCount(0);
});

test('Ctrl+X after Enter on a file runs too', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 0).click();
  await startHeldRefresh(page, pane, list);
  for (const key of ['ArrowDown', 'Enter', 'Control+x']) await list.press(key);
  await release(page);
  await expect.poll(() => callsOf(page, 'activate_entry')).toEqual(['entry-1']);
  await expect.poll(() => cuts(page)).toEqual([['entry-1']]);
});

test('a cut given up because a dialog opened is not replaced by an earlier one in the other pane', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  const other = await secondPane(page);
  await earlier(page, list, 'Control+x');
  await startHeldRefresh(page, pane, list);
  await startHeldRefresh(page, other, other.getByRole('listbox'));
  for (const key of ['ArrowDown', 'Delete', 'Control+x']) await list.press(key);
  await other.getByRole('listbox').press('Control+v');
  await release(page, 0);
  await expect(page.locator('dialog[open]')).toHaveCount(1);
  await expect(pane.getByRole('alert').filter({ hasText: '다른 곳을 사용하는 중이라' })).toBeVisible();
  await page.locator('dialog[open]').getByRole('button', { name: '취소', exact: true }).click();
  await release(page);
  await expect(other.getByRole('alert').filter({ hasText: UNCOPIED })).toBeVisible();
  await page.waitForTimeout(300);
  expect(await pasted(page)).toEqual([]);
});

test('a waiting paste is dropped when something else was copied after the cut it was for', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  const other = await secondPane(page);
  await row(list, 0).click();
  await startHeldRefresh(page, pane, list);
  await startHeldRefresh(page, other, other.getByRole('listbox'));
  await list.press('Control+x');
  await other.getByRole('listbox').press('Control+v');
  await release(page, 0);
  await expect.poll(() => cuts(page)).toEqual([['entry-0']]);
  await expect(page.locator('.transfer-status')).toContainText('잘라내기 1개');
  await expect(page.locator('.transfer-status')).not.toContainText(/수집|전달/);
  await row(list, 2).click(); await list.press('Control+c');
  await expect(page.locator('.transfer-status')).toContainText('복사 1개');
  await expect(page.locator('.transfer-status')).not.toContainText(/수집|전달/);
  await release(page);
  await expect(other.getByRole('alert').filter({ hasText: UNCOPIED })).toBeVisible();
  await page.waitForTimeout(300);
  expect(await pasted(page)).toEqual([]);
});

for (const [name, key] of [['잘라내기', 'Control+x'], ['붙여넣기', 'Control+v']] as const) test(`leaving the folder while ${key} waits says that it was not run`, async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await earlier(page, list, 'Control+x');
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press(key);
  await expect(waiting(pane, name)).toBeVisible();
  const address = pane.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.fill('C:\\Elsewhere'); await address.press('Enter');
  await release(page);
  await expect(page.getByRole('alert').filter({ hasText: `기다리던 작업(${name})을 실행하지 않았습니다` })).toBeVisible();
  await expect(list).toHaveAttribute('aria-busy', 'false');
  expect(await pasted(page)).toEqual([]);
  // The earlier cut is still there. After a cut that did not happen a paste must not move it unasked.
  await list.focus(); await page.keyboard.press('Control+v');
  if (key === 'Control+x') {
    await expect(page.getByRole('alert').filter({ hasText: '앞의 복사나 잘라내기가 실행되지 않아 붙여넣지 않았습니다' })).toBeVisible();
    await page.waitForTimeout(300);
    expect(await pasted(page)).toEqual([]);
    await page.keyboard.press('Control+v');
  }
  await expect.poll(async () => (await calls(page, 'prepare_transfer')).length).toBe(1);
});

test('a waiting paste survives a click on another row and a changed sort', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await holdCommand(page, 'set_listing_view');
  await pane.getByRole('button', { name: /^크기/ }).first().click();
  await expect(list).toHaveAttribute('aria-busy', 'true');
  await list.press('Control+v');
  await expect(waiting(pane, '붙여넣기')).toBeVisible();
  await list.click({ position: { x: 60, y: 15 } });
  await pane.getByRole('button', { name: /^크기/ }).first().click();
  await expect(waiting(pane, '붙여넣기')).toBeVisible();
  await release(page);
  await expect.poll(() => pastes(page)).toHaveLength(1);
});

test('Ctrl+C with nothing selected does not drop a paste that waits in the other pane', async ({ page }) => {
  const { list } = await holdRefreshes(page);
  const other = await secondPane(page);
  await earlier(page, list, 'Control+x');
  await startHeldRefresh(page, other, other.getByRole('listbox'));
  await other.getByRole('listbox').press('Control+v');
  await row(list, 0).click({ modifiers: ['Control'] });
  await expect(list.locator('[aria-selected="true"]')).toHaveCount(0);
  await list.press('Control+c');
  await release(page);
  await expect.poll(async () => (await calls(page, 'prepare_transfer')).length).toBe(1);
});

test('Ctrl+X right after a typed letter waits for the row it goes to', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('projectpane.pref.typing', '"jump"'));
  const { list } = await holdRefreshes(page);
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'); const previous = bridge.invoke;
    bridge.invoke = (command: string, args: { identity?: unknown }) => command === 'find_entry'
      ? new Promise(resolve => setTimeout(() => resolve({ identity: args.identity, revision: 0, index: 2, entryId: 'entry-2' }), 300)) : previous(command, args);
  });
  await row(list, 0).click();
  await list.press('z');
  await list.press('Control+x');
  await expect.poll(() => cuts(page)).toEqual([['entry-2']]);
});

const settledTransfer = async (page: Page, text: string) => {
  await expect(page.locator('.transfer-status')).toContainText(text);
  await expect(page.locator('.transfer-status')).not.toContainText(/수집|전달/);
};

for (const early of [true, false]) test(`a cut that waited does not replace a copy made after it, pasted ${early ? 'while the cut waits' : 'afterwards'}`, async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  const other = await secondPane(page), otherList = other.getByRole('listbox');
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Control+x');
  await expect(waiting(pane, '잘라내기')).toBeVisible();
  await row(otherList, 0).click(); await otherList.press('Control+c');
  await settledTransfer(page, '복사 1개');
  if (early) {
    await otherList.press('Control+v');
    await expect.poll(() => pastes(page)).toEqual(['C:\\Other']);
  }
  await release(page);
  await expect(waiting(pane, '잘라내기')).toHaveCount(0);
  expect(await cuts(page)).toEqual([]);
  if (!early) await otherList.press('Control+v');
  await expect.poll(() => pastes(page)).toEqual(['C:\\Other']);
  expect(await calls(page, 'prepare_transfer')).toEqual([]);
});

test('Ctrl+X pressed again after a copy elsewhere is the newest one', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  const other = await secondPane(page), otherList = other.getByRole('listbox');
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Control+x');
  await row(otherList, 0).click(); await otherList.press('Control+c');
  await settledTransfer(page, '복사 1개');
  await list.focus(); await page.keyboard.press('Control+x');
  await release(page);
  await expect.poll(() => cuts(page)).toEqual([['entry-1']]);
});

test('two panes that both wait to paste and then copy do not wait for each other', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  const other = await secondPane(page), otherList = other.getByRole('listbox');
  await earlier(page, list, 'Control+c');
  await row(otherList, 2).click();
  await startHeldRefresh(page, pane, list);
  await startHeldRefresh(page, other, otherList);
  await list.focus(); await page.keyboard.press('Control+v'); await page.keyboard.press('Control+x');
  await otherList.focus(); await page.keyboard.press('Control+v'); await page.keyboard.press('Control+c');
  await release(page);
  // Pane 1 pastes the earlier copy and cuts; pane 2 moves what was cut before its Ctrl+V, then copies.
  await expect.poll(() => pastes(page)).toEqual(['C:\\Temporary']);
  await expect.poll(async () => (await calls(page, 'prepare_transfer')).length).toBe(1);
  // The cut collects its items for a fallback copy as well.
  await expect.poll(() => copies(page)).toEqual([['entry-0'], ['entry-0'], ['entry-2']]);
  for (const each of [pane, other]) await expect(each.locator('footer').getByText('실행 대기 중', { exact: false })).toHaveCount(0);
});

test('Ctrl+V after Enter on a link to a folder does not paste into the folder that is left', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await earlier(page, list, 'Control+x');
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'); const previous = bridge.invoke;
    bridge.invoke = async (command: string, args: { identity?: unknown }) => {
      if (command !== 'activate_entry') {
        const value = await previous(command, args);
        for (const entry of value?.batch?.entries ?? []) if (entry.id === 'entry-1') entry.kind = 'link';
        return value;
      }
      await new Promise(resolve => setTimeout(resolve, 500));
      return { identity: args.identity, kind: 'folder', path: 'C:\\Linked' };
    };
  });
  await pane.getByRole('button', { name: '새로 고침', exact: true }).click();
  await expect(row(list, 1)).toContainText('링크');
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Enter'); await list.press('Control+v');
  await release(page);
  await expect(pane.getByRole('textbox', { name: '패널 1 주소', exact: true })).toHaveValue('C:\\Linked');
  await expect(page.getByRole('alert').filter({ hasText: '기다리던 작업(붙여넣기)을 실행하지 않았습니다' })).toBeVisible();
  await page.waitForTimeout(300);
  expect(await pasted(page)).toEqual([]);
});

test('after a cut that waited too long, the next paste does not move the earlier cut unasked', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await earlier(page, list, 'Control+x');
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Control+x');
  await expect(pane.getByRole('alert').filter({ hasText: UNSETTLED })).toBeVisible({ timeout: 6000 });
  await release(page);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await list.press('Control+v');
  await expect(page.getByRole('alert').filter({ hasText: '앞의 복사나 잘라내기가 실행되지 않아 붙여넣지 않았습니다' })).toBeVisible();
  expect(await pasted(page)).toEqual([]);
});

test('a copy made in another program after a cut that did not happen is pasted at once', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await earlier(page, list, 'Control+c');
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Control+x');
  const address = pane.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.fill('C:\\Elsewhere'); await address.press('Enter');
  await release(page);
  await expect(page.getByRole('alert').filter({ hasText: '기다리던 작업(잘라내기)을 실행하지 않았습니다' })).toBeVisible();
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await page.evaluate(() => { Reflect.set(window, 'p4ClipboardSequence', 90); Reflect.set(window, 'p4ClipboardMarker', null); Reflect.set(window, 'p4ClipboardFiles', true); Reflect.set(window, 'p4ClipboardIntent', 'copy'); });
  await list.focus(); await page.keyboard.press('Control+v');
  await expect.poll(async () => (await calls(page, 'capture_copy_clipboard')).length).toBe(1);
});

test('Ctrl+V pressed again after another copy pastes that copy', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  const other = await secondPane(page), otherList = other.getByRole('listbox');
  await earlier(page, otherList, 'Control+c');
  await startHeldRefresh(page, pane, list);
  await list.focus(); await page.keyboard.press('Control+v');
  await row(otherList, 2).click(); await otherList.press('Control+c');
  await expect.poll(() => copies(page)).toHaveLength(2);
  await settledTransfer(page, '복사 1개');
  await list.focus(); await page.keyboard.press('Control+v');
  await release(page);
  await expect.poll(() => pastes(page)).toEqual(['C:\\Temporary']);
});

test('a waiting paste survives a typed filter letter', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await startHeldRefresh(page, pane, list);
  await list.focus(); await page.keyboard.press('Control+v');
  await expect(waiting(pane, '붙여넣기')).toBeVisible();
  await page.keyboard.press('t');
  await expect(waiting(pane, '붙여넣기')).toBeVisible();
  await release(page);
  await expect.poll(() => pastes(page)).toHaveLength(1);
});

test('switching the project while Ctrl+X waits says that it was not run', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Control+x');
  await expect(waiting(pane, '잘라내기')).toBeVisible();
  await page.getByRole('tablist', { name: '프로젝트', exact: true }).getByRole('tab', { name: 'Beta', exact: true }).click();
  await release(page);
  await expect(page.getByRole('alert').filter({ hasText: '기다리던 작업(잘라내기)을 실행하지 않았습니다' })).toBeVisible();
  expect(await cuts(page)).toEqual([]);
});

test('a paste in the same pane after a cut that a later copy replaced pastes that copy', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  const otherList = (await secondPane(page)).getByRole('listbox');
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Control+x');
  await row(otherList, 0).click(); await otherList.press('Control+c');
  await settledTransfer(page, '복사 1개');
  await list.focus(); await page.keyboard.press('Control+v');
  await release(page);
  await expect.poll(() => pastes(page)).toEqual(['C:\\Temporary']);
  expect(await cuts(page)).toEqual([]);
});

test('Ctrl+V after Enter on a link is not run when the list was not read in time to open it', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await earlier(page, list, 'Control+x');
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'); const previous = bridge.invoke;
    bridge.invoke = async (command: string, args: unknown) => {
      const value = await previous(command, args);
      for (const entry of value?.batch?.entries ?? []) if (entry.id === 'entry-1') entry.kind = 'link';
      return value;
    };
  });
  await pane.getByRole('button', { name: '새로 고침', exact: true }).click();
  await expect(row(list, 1)).toContainText('링크');
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Enter');
  await page.waitForTimeout(1500);
  await list.press('Control+v');
  // Enter gives up after 3 seconds; Ctrl+V, pressed later, could still wait longer.
  await expect(pane.getByRole('alert').filter({ hasText: /앞의 항목을 열지 못해|목록 읽기가 끝나지 않아/ }).first()).toBeVisible();
  await release(page);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await page.waitForTimeout(500);
  expect(await callsOf(page, 'activate_entry')).toEqual([]);
  expect(await pasted(page)).toEqual([]);
});

test('Ctrl+V after Enter on a link that cannot be opened is not run', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await earlier(page, list, 'Control+x');
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'); const previous = bridge.invoke;
    bridge.invoke = async (command: string, args: unknown) => {
      const value = await previous(command, args);
      for (const entry of value?.batch?.entries ?? []) if (entry.id === 'entry-1') entry.kind = 'link';
      return value;
    };
    Reflect.set(window, 'activateFault', 'access_denied');
  });
  await pane.getByRole('button', { name: '새로 고침', exact: true }).click();
  await expect(row(list, 1)).toContainText('링크');
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Enter'); await list.press('Control+v');
  await release(page);
  await expect(pane.getByRole('alert').filter({ hasText: '앞의 항목을 열지 못해 뒤에 누른 작업은 실행하지 않았습니다' })).toBeVisible();
  await page.waitForTimeout(300);
  expect(await pasted(page)).toEqual([]);
});

test('pastes that wait in both panes for one copy both run', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  const otherList = (await secondPane(page)).getByRole('listbox');
  await row(list, 1).click();
  await startHeldRefresh(page, pane, list);
  await list.press('Control+c'); await list.press('Control+v');
  await otherList.focus(); await page.keyboard.press('Control+v');
  await release(page);
  await expect.poll(async () => (await pastes(page)).sort()).toEqual(['C:\\Other', 'C:\\Temporary']);
});

test('cuts that wait in both panes run in turn, and the later one is pasted', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  const other = await secondPane(page), otherList = other.getByRole('listbox');
  await row(list, 1).click(); await row(otherList, 2).click();
  await startHeldRefresh(page, pane, list);
  await startHeldRefresh(page, other, otherList);
  await list.focus(); await page.keyboard.press('Control+x');
  await otherList.focus(); await page.keyboard.press('Control+x');
  await release(page);
  await expect.poll(() => cuts(page)).toEqual([['entry-1'], ['entry-2']]);
  await settledTransfer(page, '잘라내기 1개');
  await list.focus(); await page.keyboard.press('Control+v');
  await expect.poll(() => transfers(page)).toEqual([await lastCut(page)]);
});

test('a paste after Ctrl+A and Ctrl+X in an empty folder does not move the earlier cut unasked', async ({ page }) => {
  const { pane, list } = await holdRefreshes(page);
  await earlier(page, list, 'Control+x');
  await startHeldRefresh(page, pane, list);
  await list.press('Control+a'); await list.press('Control+x');
  await releaseWith(page, []);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await expect(pane.locator('footer').getByText('실행 대기 중', { exact: false })).toHaveCount(0);
  await list.focus(); await page.keyboard.press('Control+v');
  await expect(page.getByRole('alert').filter({ hasText: '앞의 복사나 잘라내기가 실행되지 않아 붙여넣지 않았습니다' })).toBeVisible();
  expect(await pasted(page)).toEqual([]);
});
