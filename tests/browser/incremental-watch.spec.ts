import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';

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
// Waits until the watch binding has answered two more asks, so a read that a change would still cause has started.
async function watchQuiet(page: Page) {
  const before = await polls(page);
  for (let step = 0; step < 2; step++) { await page.evaluate(() => Reflect.get(window, 'p3Emit')('projectpane-watch', null)); await expect.poll(() => polls(page)).toBeGreaterThan(before + step); }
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
  await watchQuiet(page);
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
  await watchQuiet(page);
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
  await watchQuiet(page);
  expect(await calls(page, 'start_listing')).toBe(starts + 1);
  expect(await calls(page, 'sync_listing')).toBe(1);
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
  await watchQuiet(page);
  expect(await calls(page, 'sync_listing')).toBe(0);
  expect(await calls(page, 'start_listing')).toBe(starts + 1);
});
