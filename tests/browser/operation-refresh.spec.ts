import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { selectFirstRow } from './first-row-fixture';
import { openTransferDialog } from './v2-ui-fixture';

test('completion refresh waits until the open file action releases its listing snapshot', async ({ page }) => {
  await installOperations(page); await page.goto('/');
  await selectFirstRow(page);
  await page.getByRole('button', { name: '패널 1 새 폴더', exact: true }).click();
  const folder = page.getByRole('dialog', { name: '새 폴더', exact: true });
  await folder.getByRole('textbox').fill('queued');
  await folder.getByRole('button', { name: '대상 확인', exact: true }).click();
  await folder.getByRole('button', { name: '실행', exact: true }).click();
  await expect(folder).not.toBeVisible();
  await openTransferDialog(page, 'copy');
  const copy = page.getByRole('dialog', { name: '파일 복사', exact: true });
  await expect(copy.getByRole('textbox')).toBeVisible();
  const listingStarts = () => page.evaluate(() => Reflect.get(window, 'p3Calls').filter((call: { command: string }) => call.command === 'start_listing').length);
  const before = await listingStarts();
  expect(before).toBeGreaterThan(0);
  await page.evaluate(() => Reflect.get(window, 'p4Finish')());
  await expect(page.getByRole('region', { name: '파일 작업 기록' })).toContainText('완료');
  await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  expect(await listingStarts()).toBe(before);
  await copy.getByRole('button', { name: '취소', exact: true }).click();
  await expect.poll(listingStarts).toBe(before + 1);
});

const listingStarts = (page: Page) => page.evaluate(() => Reflect.get(window, 'p3Calls').filter((call: { command: string }) => call.command === 'start_listing').length);
const polls = (page: Page) => page.evaluate(() => Reflect.get(window, 'p3Calls').filter((call: { command: string; args: { paths?: string[] } }) => call.command === 'poll_watch' && call.args.paths?.length).length);

test('after an operation a watched pane is read only when the watch reports a change', async ({ page }) => {
  await installOperations(page);
  await page.addInitScript(() => Reflect.set(window, 'p3Watch', { changed: [], unavailable: [] }));
  await page.goto('/');
  await expect(page.getByRole('button', { name: '패널 1 새 폴더', exact: true })).toBeEnabled();
  await expect.poll(() => polls(page)).toBeGreaterThanOrEqual(2);
  await page.getByRole('button', { name: '패널 1 새 폴더', exact: true }).click();
  const folder = page.getByRole('dialog', { name: '새 폴더', exact: true });
  await folder.getByRole('textbox').fill('queued');
  await folder.getByRole('button', { name: '대상 확인', exact: true }).click();
  await folder.getByRole('button', { name: '실행', exact: true }).click();
  await expect(folder).not.toBeVisible();
  const before = await listingStarts(page);
  await page.evaluate(() => Reflect.get(window, 'p4Finish')());
  await expect(page.getByRole('region', { name: '파일 작업 기록' })).toContainText('완료');
  await page.waitForTimeout(1200);
  expect(await listingStarts(page)).toBe(before);
  const path = await page.evaluate(() => Reflect.get(window, 'p3Calls').findLast((call: { command: string; args: { paths?: string[] } }) => call.command === 'poll_watch' && call.args.paths?.length).args.paths[0]);
  await page.evaluate((value: string) => (Reflect.get(window, 'p3Watch') as { changed: string[] }).changed.push(value), path);
  await expect.poll(() => listingStarts(page)).toBe(before + 1);
  await page.waitForTimeout(800);
  expect(await listingStarts(page)).toBe(before + 1);
});
