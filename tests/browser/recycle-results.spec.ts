import { expandOperations } from './compact-ui-fixture';
import { expect, test } from '@playwright/test';
import type { OperationReport, OperationSnapshot } from '../../src/shared/operations';
import { confirmRecycle, installRecycle, openRecycle, recycleButton, recycleCallCount, recycleCalls, recycleDialog } from './p4-recycle-fixture';

/** A recycle finished by 1.6.x, which recorded it as a file operation. */
async function seedOldRecycle(page: import('@playwright/test').Page) {
  await page.addInitScript(() => {
    const counts = { changed: 1, skipped: 0, failed: 0, unknown: 0 };
    const operations: Map<string, OperationSnapshot> = Reflect.get(window, 'p4Operations');
    const reports: Map<string, OperationReport> = Reflect.get(window, 'p4Reports');
    operations.set('operation-old', { id: 'operation-old', projectId: null, status: 'succeeded', counts, journalSaved: true });
    reports.set('operation-old', { counts, evidence: { performSucceeded: true, aborted: false, outcomesComplete: true, cancellationConfirmed: false },
      items: [{ source: 'C:\\Native\\entry-0-검증.txt', destination: 'C:\\$Recycle.Bin\\owned-browser-fixture', status: 'changed', hresult: 0 }] });
  });
}

test('explicit confirmation starts one delete job, an old recycle record keeps its result, and reload never replays', async ({ page }, info) => {
  await installRecycle(page);
  await seedOldRecycle(page);
  await openRecycle(page);
  await expect(recycleDialog(page)).toContainText('C:\\Native\\entry-0-검증.txt');
  await expect(recycleDialog(page).locator('form, input')).toHaveCount(0);
  expect(await recycleCallCount(page, 'begin_delete_job')).toBe(0);
  await confirmRecycle(page).click();
  await expect(recycleDialog(page)).not.toBeVisible();
  expect(await recycleCalls(page, 'begin_delete_job')).toEqual([{ request: { captureId: expect.any(String), mode: 'recycle', projectId: null } }]);
  const tray = page.getByRole('region', { name: '파일 작업 기록' });
  await expandOperations(page);
  await expect(tray).toContainText('완료');
  await tray.getByRole('button', { name: '결과 보기' }).click();
  const report = page.getByRole('dialog', { name: '파일 작업 결과' });
  await expect(report).toContainText('변경 1');
  await expect(report).toContainText('C:\\Native\\entry-0-검증.txt');
  await expect(report).toContainText('C:\\$Recycle.Bin\\owned-browser-fixture');
  await page.screenshot({ path: info.outputPath('recycle-result.png') });
  const journal = await page.evaluate(() => {
    const operations: Map<string, OperationSnapshot> = Reflect.get(window, 'p4Operations');
    const reports: Map<string, OperationReport> = Reflect.get(window, 'p4Reports');
    return { operations: [...operations], reports: [...reports] };
  });
  await page.addInitScript(journal => {
    for (const [id, value] of journal.operations) Reflect.get(window, 'p4Operations').set(id, value);
    for (const [id, value] of journal.reports) Reflect.get(window, 'p4Reports').set(id, value);
  }, journal);
  await page.reload();
  await expandOperations(page);
  await expect(tray).toContainText('완료');
  await tray.getByRole('button', { name: '결과 보기' }).click();
  await expect(report).toContainText('C:\\Native\\entry-0-검증.txt');
  expect(await recycleCallCount(page, 'prepare_operation')).toBe(0);
  expect(await recycleCallCount(page, 'execute_operation')).toBe(0);
  expect(await recycleCallCount(page, 'begin_copy_capture')).toBe(0);
  expect(await recycleCallCount(page, 'begin_delete_job')).toBe(0);
  await page.screenshot({ path: info.outputPath('recycle-reloaded-result.png') });
});

test('a lost start reply is never retried and releases the staged selection once', async ({ page }) => {
  await installRecycle(page);
  await openRecycle(page);
  await page.evaluate(() => { window.recycle.loseReply = true; });
  await confirmRecycle(page).click();
  await expect(recycleDialog(page).getByRole('alert')).toContainText('자동으로 다시 실행하지 않습니다');
  await expect(confirmRecycle(page)).toBeDisabled();
  await confirmRecycle(page).dispatchEvent('click');
  expect(await recycleCalls(page, 'begin_delete_job')).toEqual([{ request: { captureId: expect.any(String), mode: 'recycle', projectId: null } }]);
  expect(await page.evaluate(() => Reflect.get(window, 'p4CopyJobs').size)).toBe(1);
  expect(await recycleCallCount(page, 'begin_copy_capture')).toBe(1);
  await expect.poll(() => recycleCallCount(page, 'discard_copy_capture')).toBe(1);
  await recycleDialog(page).getByRole('button', { name: '취소', exact: true }).click();
  await expect(recycleDialog(page)).not.toBeVisible();
  expect(await recycleCallCount(page, 'discard_copy_capture')).toBe(1);
});

test('full history does not block recycle; a service limit refuses without cleanup or start', async ({ page }, info) => {
  await installRecycle(page);
  await page.goto('/');
  await page.evaluate(() => {
    const operations: Map<string, OperationSnapshot> = Reflect.get(window, 'p4Operations');
    for (let i = 0; i < 256; i++) operations.set(`history-${i}`, { id: `history-${i}`, projectId: null, status: 'cancelled', counts: { changed: 0, skipped: 0, failed: 0, unknown: 0 }, journalSaved: true });
  });
  const tray = page.getByRole('region', { name: '파일 작업 기록' });
  await expandOperations(page);
  await expect(tray.getByRole('status')).toContainText('기록 한도에 도달했습니다');
  await tray.getByRole('dialog', { name: '파일 작업 상태와 결과', exact: true }).getByRole('button', { name: '닫기', exact: true }).click();
  await page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true }).getByRole('option').first().click();
  await recycleButton(page).click();
  await expect(confirmRecycle(page)).toBeEnabled();
  await recycleDialog(page).getByRole('button', { name: '취소', exact: true }).click();
  await expect(recycleDialog(page)).toHaveCount(0);
  await page.evaluate(() => { window.recycle.stageError = 'resource_limit'; });
  await recycleButton(page).click();
  await expect(recycleDialog(page).getByRole('alert')).toHaveText('대기 중인 선택이나 작업이 너무 많습니다. 다른 복사·삭제 창을 닫거나 진행 중인 작업이 끝난 뒤 다시 시도하세요.');
  await expect(confirmRecycle(page)).toBeDisabled();
  expect(await recycleCallCount(page, 'begin_delete_job')).toBe(0);
  expect(await recycleCallCount(page, 'forget_operation')).toBe(0);
  await page.screenshot({ path: info.outputPath('recycle-capacity.png') });
});
