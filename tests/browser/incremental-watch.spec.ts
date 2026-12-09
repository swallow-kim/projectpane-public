import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { WATCH_BUSY_REFRESH_MS, WATCH_QUIET_MS, WATCH_SYNC_BUSY_MS } from '../../src/features/explorer/watch-refresh';

const ROW = 26;
const calls = (page: Page, command: string) => page.evaluate(name => (Reflect.get(window, 'p3Calls') as { command: string }[]).filter(call => call.command === name).length, command);
const oldName = (index: number) => index === 0 ? '한글.txt' : `파일-${index}.txt`;

// A pushed watch and a 600-row folder; `incremental` turns the setting on before the app starts.
async function open(page: Page, incremental: boolean) {
  await installOperations(page, 600);
  await page.addInitScript(on => {
    Reflect.set(window, 'p3Push', { watch: true, operations: true, copyJobs: true });
    Reflect.set(window, 'p3Watch', { changed: [], unavailable: [] });
    if (on) localStorage.setItem('projectpane.pref.incrementalWatch', 'true');
  }, incremental);
  await page.goto('/');
  const pane = page.getByRole('region', { name: '패널 1', exact: true });
  const list = pane.getByRole('listbox');
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await expect(list.getByRole('option').first()).toBeVisible();
  // The watch binding answers its first ask only after the folder was admitted.
  await expect.poll(() => page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string; args: { paths?: string[] } }[]).filter(call => call.command === 'poll_watch' && call.args.paths?.length).length)).toBeGreaterThanOrEqual(1);
  return { pane, list };
}
// Marks the listed folder as changed and sends the watch event.
const change = (page: Page) => page.evaluate(() => {
  const asks = (Reflect.get(window, 'p3Calls') as { command: string; args: { paths?: string[] } }[]).filter(call => call.command === 'poll_watch' && call.args.paths?.length);
  (Reflect.get(window, 'p3Watch') as { changed: string[] }).changed.push(asks[asks.length - 1].args.paths![0]);
  Reflect.get(window, 'p3Emit')('projectpane-watch', null);
});
// Selects the 310th row of a list scrolled to the 300th; returns what a later check compares.
async function scrollAndSelect(page: Page, list: ReturnType<Page['getByRole']>) {
  await list.evaluate((element, top) => { element.scrollTop = top; }, 300 * ROW);
  const row = list.getByRole('option', { name: oldName(310), exact: false }).first();
  await expect(row).toBeVisible();
  await row.click();
  await expect(row).toHaveAttribute('aria-selected', 'true');
  return list.evaluate(element => element.scrollTop);
}
// Every rendered row belongs to one revision: `expected` names the file at each 1-based place.
const expectOneRevision = async (list: ReturnType<Page['getByRole']>, expected: (at: number) => string) => {
  const rows = await list.getByRole('option').evaluateAll(items => items.map(item => ({ at: Number(item.getAttribute('aria-posinset')), text: item.textContent ?? '' })));
  expect(rows.length).toBeGreaterThan(5);
  for (const { at, text } of rows) expect(text).toContain(expected(at));
};
const afterInsert = (at: number) => at === 1 ? 'Aaa-new' : oldName(at - 2);
const afterRemove = (at: number) => oldName(at);
const original = (at: number) => oldName(at - 1);
const polls = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string; args: { paths?: string[] } }[]).filter(call => call.command === 'poll_watch' && call.args.paths?.length).length);
// Holds for the longest time a late read could still be due: `interval` (the busy interval in force) plus the quiet
// wait and a margin, counted from now, which is not earlier than the last read. The watch is poked every 250 ms
// meanwhile, so a pending change would be read inside the window. Real time, not the clock API, because the pane's
// timers and the mock's answers all run in the page's own clock.
const MARGIN_MS = 500;
async function watchQuiet(page: Page, interval: number) {
  const start = Date.now(), floor = interval + WATCH_QUIET_MS + MARGIN_MS;
  await expect.poll(async () => { await page.evaluate(() => Reflect.get(window, 'p3Emit')('projectpane-watch', null)); return Date.now() - start >= floor; }, { intervals: [250], timeout: floor + 10_000 }).toBe(true);
}

// An applied sync: one sync_listing, no further start_listing, the selected file stays selected and focused.
for (const [label, hook, size, place, expected] of [
  ['inserts above the viewport', { insertAt: 0, name: 'Aaa-new' }, '601', '312', afterInsert],
  ['removes a row above the selection', { removeAt: 0 }, '599', '310', afterRemove],
] as const) test(`a sync that ${label} keeps selection, focus and the scroll position`, async ({ page }) => {
  const { list } = await open(page, true);
  expect(await page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string; args: { trackChanges?: boolean } }[]).find(call => call.command === 'start_listing')?.args.trackChanges)).toBe(true);
  const scrolled = await scrollAndSelect(page, list);
  const top = Number(await list.getByRole('option').first().getAttribute('aria-posinset'));
  expect(top).toBeGreaterThanOrEqual(281);
  expect(top).toBeLessThanOrEqual(301);
  const starts = await calls(page, 'start_listing');
  await page.evaluate(value => Reflect.set(window, 'p3Sync', value), hook);
  await change(page);
  await expect.poll(() => calls(page, 'sync_listing')).toBe(1);
  await expect(list.getByRole('option').first()).toHaveAttribute('aria-setsize', size);
  const selected = list.locator('[role="option"][aria-selected="true"]');
  await expect(selected).toHaveCount(1);
  await expect(selected).toContainText(oldName(310));
  await expect(selected).toHaveAttribute('aria-posinset', place);
  await expect(list.locator('.file-row[data-focused=true]')).toContainText(oldName(310));
  await expect(list).toHaveAttribute('aria-busy', 'false');
  expect(Math.abs(await list.evaluate(element => element.scrollTop) - scrolled)).toBeLessThanOrEqual(ROW);
  await expectOneRevision(list, expected);
  await watchQuiet(page, WATCH_SYNC_BUSY_MS);
  expect(await calls(page, 'start_listing')).toBe(starts);
  expect(await calls(page, 'sync_listing')).toBe(1);
});

test('two changes in a row are each applied by their own sync', async ({ page }) => {
  const { list } = await open(page, true);
  await scrollAndSelect(page, list);
  const starts = await calls(page, 'start_listing');
  await page.evaluate(() => Reflect.set(window, 'p3Sync', { insertAt: 0, name: 'Aaa-new' }));
  await change(page);
  await expect.poll(() => calls(page, 'sync_listing')).toBe(1);
  await expect(list.getByRole('option').first()).toHaveAttribute('aria-setsize', '601');
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await page.evaluate(() => Reflect.set(window, 'p3Sync', { removeAt: 0 }));
  await change(page);
  await expect.poll(() => calls(page, 'sync_listing')).toBe(2);
  await expect(list.getByRole('option').first()).toHaveAttribute('aria-setsize', '600');
  await expect(list).toHaveAttribute('aria-busy', 'false');
  const selected = list.locator('[role="option"][aria-selected="true"]');
  await expect(selected).toContainText(oldName(310));
  await expect(selected).toHaveAttribute('aria-posinset', '311');
  // The inserted row was removed again: the folder is back to its first revision's rows.
  await expectOneRevision(list, original);
  await watchQuiet(page, WATCH_SYNC_BUSY_MS);
  expect(await calls(page, 'start_listing')).toBe(starts);
  expect(await calls(page, 'sync_listing')).toBe(2);
});

test('a sync with a full reason falls back to one full read and keeps the selection', async ({ page }) => {
  const { list } = await open(page, true);
  await scrollAndSelect(page, list);
  const starts = await calls(page, 'start_listing');
  await page.evaluate(() => Reflect.set(window, 'p3Sync', { fullReason: 'overflow', insertAt: 0, name: 'Aaa-new' }));
  await change(page);
  await expect.poll(() => calls(page, 'start_listing')).toBe(starts + 1);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  const selected = list.locator('[role="option"][aria-selected="true"]');
  await expect(selected).toContainText(oldName(310));
  await expect(selected).toHaveAttribute('aria-setsize', '601');
  await expectOneRevision(list, afterInsert);
  // No second read follows.
  await expect.poll(() => calls(page, 'sync_listing')).toBe(1);
  await watchQuiet(page, WATCH_BUSY_REFRESH_MS);
  expect(await calls(page, 'start_listing')).toBe(starts + 1);
  expect(await calls(page, 'sync_listing')).toBe(1);
});

test('a listing the backend does not track is read in full once, then the next change is applied by a sync', async ({ page }) => {
  const { list } = await open(page, true);
  await scrollAndSelect(page, list);
  const starts = await calls(page, 'start_listing');
  await page.evaluate(() => { Reflect.set(window, 'p3NotTrackedOnce', true); Reflect.set(window, 'p3Sync', { insertAt: 0, name: 'Aaa-new' }); });
  await change(page);
  await expect.poll(() => calls(page, 'start_listing')).toBe(starts + 1);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  expect(await calls(page, 'sync_listing')).toBe(1);
  await expectOneRevision(list, afterInsert);
  // After a full answer the next read is due one long busy interval later.
  await page.evaluate(() => Reflect.set(window, 'p3Sync', { removeAt: 0 }));
  await change(page);
  await expect.poll(() => calls(page, 'sync_listing'), { timeout: 15_000 }).toBe(2);
  await expect(list.getByRole('option').first()).toHaveAttribute('aria-setsize', '600');
  await expect(list.locator('[role="option"][aria-selected="true"]')).toContainText(oldName(310));
  expect(await calls(page, 'start_listing')).toBe(starts + 1);
});

test('with the setting off a watch change reads the folder in full and never syncs', async ({ page }) => {
  const { list } = await open(page, false);
  expect(await page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string; args: object }[]).find(call => call.command === 'start_listing')?.args)).not.toHaveProperty('trackChanges');
  await scrollAndSelect(page, list);
  const starts = await calls(page, 'start_listing');
  await page.evaluate(() => Reflect.set(window, 'p3Sync', { insertAt: 0, name: 'Aaa-new' }));
  await change(page);
  await expect.poll(() => calls(page, 'start_listing')).toBe(starts + 1);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await expect(list.locator('[role="option"][aria-selected="true"]')).toContainText(oldName(310));
  await expectOneRevision(list, afterInsert);
  await watchQuiet(page, WATCH_BUSY_REFRESH_MS);
  expect(await calls(page, 'sync_listing')).toBe(0);
  expect(await calls(page, 'start_listing')).toBe(starts + 1);
});

test('turning the setting on does not re-read an open folder; its first change is read in full once, then synced', async ({ page }) => {
  const { list } = await open(page, false);
  const starts = await calls(page, 'start_listing');
  await page.getByRole('button', { name: '설정', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '설정', exact: true });
  await dialog.getByRole('checkbox', { name: /바뀐 항목만 반영/ }).check();
  await dialog.getByRole('button', { name: '닫기', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await watchQuiet(page, WATCH_SYNC_BUSY_MS);
  expect(await calls(page, 'start_listing')).toBe(starts);
  expect(await calls(page, 'sync_listing')).toBe(0);
  // The open list was read without tracking, so the backend answers 'not tracked' to the first sync.
  await page.evaluate(() => { Reflect.set(window, 'p3NotTrackedOnce', true); Reflect.set(window, 'p3Sync', { insertAt: 0, name: 'Aaa-new' }); });
  await change(page);
  await expect.poll(() => calls(page, 'start_listing')).toBe(starts + 1);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  expect(await page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string; args: { trackChanges?: boolean } }[]).filter(call => call.command === 'start_listing').at(-1)?.args.trackChanges)).toBe(true);
  expect(await calls(page, 'sync_listing')).toBe(1);
  await expectOneRevision(list, afterInsert);
});
