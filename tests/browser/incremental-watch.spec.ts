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
// Every rendered row belongs to the new revision: the inserted file first, the old rows one place later.
const expectOneRevision = async (list: ReturnType<Page['getByRole']>, inserted: string) => {
  const rows = await list.getByRole('option').evaluateAll(items => items.map(item => ({ at: Number(item.getAttribute('aria-posinset')), text: item.textContent ?? '' })));
  expect(rows.length).toBeGreaterThan(5);
  for (const { at, text } of rows) expect(text).toContain(at === 1 ? inserted : oldName(at - 2));
};

test('a sync that inserts above the viewport keeps selection, focus and the scroll position', async ({ page }) => {
  const { list } = await open(page, true);
  expect(await page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string; args: { trackChanges?: boolean } }[]).find(call => call.command === 'start_listing')?.args.trackChanges)).toBe(true);
  const scrolled = await scrollAndSelect(page, list);
  const top = await list.getByRole('option').first().getAttribute('aria-posinset');
  const starts = await calls(page, 'start_listing');
  await page.evaluate(() => Reflect.set(window, 'p3Sync', { insertAt: 0, name: 'Aaa-new' }));
  await change(page);
  await expect.poll(() => calls(page, 'sync_listing')).toBe(1);
  // The inserted row is the first of 601; the selected file is the same one, one place later.
  await expect(list.getByRole('option').first()).toHaveAttribute('aria-setsize', '601');
  const selected = list.locator('[role="option"][aria-selected="true"]');
  await expect(selected).toHaveCount(1);
  await expect(selected).toContainText(oldName(310));
  await expect(selected).toHaveAttribute('aria-posinset', '312');
  await expect(list.locator('.file-row[data-focused=true]')).toContainText(oldName(310));
  expect(Number(top)).toBeGreaterThan(250);
  await expect(list).toHaveAttribute('aria-busy', 'false');
  expect(Math.abs(await list.evaluate(element => element.scrollTop) - scrolled)).toBeLessThanOrEqual(ROW);
  await expectOneRevision(list, 'Aaa-new');
  expect(await calls(page, 'start_listing')).toBe(starts);
  expect(await calls(page, 'sync_listing')).toBe(1);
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
  await expectOneRevision(list, 'Aaa-new');
  // No second read follows.
  await expect.poll(() => calls(page, 'sync_listing')).toBe(1);
  await page.waitForTimeout(1500);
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
  await expectOneRevision(list, 'Aaa-new');
  await page.waitForTimeout(1500);
  expect(await calls(page, 'sync_listing')).toBe(0);
  expect(await calls(page, 'start_listing')).toBe(starts + 1);
});
