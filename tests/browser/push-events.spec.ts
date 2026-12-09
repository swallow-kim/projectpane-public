import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';

// The desktop service pushes these changes; the fixture stands in for it with p3Emit.
async function start(page: Page) {
  await installOperations(page);
  await page.addInitScript(() => Reflect.set(window, 'p3Push', { watch: false, operations: true, copyJobs: true }));
  await page.goto('/');
}
const reads = (page: Page, command: string) => page.evaluate(name => Reflect.get(window, 'p4Calls').filter((call: { command: string }) => call.command === name).length, command);

test('pushed operation state is read once per event, not on a timer while an operation runs', async ({ page }) => {
  await start(page);
  await page.getByRole('button', { name: '패널 1 새 폴더', exact: true }).click();
  const folder = page.getByRole('dialog', { name: '새 폴더', exact: true });
  await folder.getByRole('textbox').fill('queued');
  await folder.getByRole('button', { name: '대상 확인', exact: true }).click();
  await folder.getByRole('button', { name: '실행', exact: true }).click();
  await expect(folder).not.toBeVisible();
  const history = page.getByRole('region', { name: '파일 작업 기록' });
  await expect(history).toBeVisible();
  const before = await reads(page, 'get_operation_state');
  // Polling would read every 250 ms while the operation is unfinished.
  await page.waitForTimeout(1500);
  expect(await reads(page, 'get_operation_state')).toBe(before);
  await page.evaluate(() => { Reflect.get(window, 'p4Finish')(); Reflect.get(window, 'p3Emit')('projectpane-operation-state', null); });
  await expect(history).toContainText('완료');
  expect(await reads(page, 'get_operation_state')).toBe(before + 1);
});

test('pushed copy jobs are read once per event, not on a timer while a job runs', async ({ page }) => {
  await start(page);
  const list = page.locator('[data-pane="0"] [role="listbox"]');
  await expect(list).toHaveAttribute('aria-busy', 'false'); await list.press('Control+v');
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'p4CopyJobs').size)).toBe(1);
  await page.getByRole('region', { name: '복사·삭제 작업', exact: true }).getByRole('button', { name: /^복사·삭제 작업/ }).click();
  const dialog = page.getByRole('dialog', { name: '작업 진행과 결과', exact: true });
  await expect(dialog.getByRole('button', { name: '복사 취소', exact: true })).toBeEnabled();
  const before = await reads(page, 'list_copy_jobs');
  // Polling would read every 500 ms while the job runs.
  await page.waitForTimeout(1500);
  expect(await reads(page, 'list_copy_jobs')).toBe(before);
  await page.evaluate(() => {
    for (const job of Reflect.get(window, 'p4CopyJobs').values()) Object.assign(job, { status: 'succeeded', counts: { changed: 1, skipped: 0, failed: 0, unknown: 0 }, outcomeCount: 1, rootsCompleted: 1 });
    Reflect.get(window, 'p3Emit')('projectpane-copy-jobs', null);
  });
  await expect(dialog).toContainText('완료 1 · 건너뜀 0 · 실패 0');
  expect(await reads(page, 'list_copy_jobs')).toBe(before + 1);
});
