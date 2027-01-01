import { expect, test, type Page } from '@playwright/test';
import { confirmDelete, confirmRecycle, deleteDialog, gotoRecycle, installRecycle, recycleButton, recycleCallCount, recycleCalls, recycleDialog } from './p4-recycle-fixture';
import { openJobs } from './v2-ui-fixture';

const list = (page: Page) => page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
async function selectFirst(page: Page) {
  await gotoRecycle(page);
  await list(page).getByRole('option').first().click();
  await expect(recycleButton(page)).toBeEnabled();
}
/** A delete job and an operation record the service already holds when the app starts. */
async function seedTrays(page: Page) {
  await page.addInitScript(() => {
    const counts = { changed: 2, skipped: 0, failed: 0, unknown: 0 };
    Reflect.get(window, 'p4Operations').set('operation-old', { id: 'operation-old', projectId: null, status: 'succeeded', counts: { ...counts, changed: 1 }, journalSaved: true });
    Reflect.get(window, 'p4CopyJobs').set('delete-old', { id: 'delete-old', projectId: null, status: 'succeeded', counts, rootsTotal: 2, rootsCompleted: 2, outcomeCount: 2, journalSaved: true, bytesCopied: 0, bytesFound: 0, scanComplete: true, kind: 'delete', entriesRemoved: 7 });
    Reflect.set(window, 'p4CopyOutcomes', [
      // So the core tells it: a deleted item has its own path as the destination.
      { source: 'C:\\Native\\removed.txt', destination: 'C:\\Native\\removed.txt', status: 'changed', hresult: 0 },
      { source: 'C:\\Native\\changed.txt', destination: 'C:\\Native\\changed.txt', status: 'skipped', hresult: 0x800703ee | 0 },
      { source: 'C:\\Native\\root-link.lnk', destination: 'C:\\Native\\root-link.lnk', status: 'failed', hresult: 0x80070032 | 0 },
    ]);
  });
}

test('shift+delete opens the permanent delete dialog with cancel focused', async ({ page }) => {
  await installRecycle(page);
  await selectFirst(page);
  await list(page).press('Shift+Delete');
  await expect(deleteDialog(page)).toBeVisible();
  await expect(deleteDialog(page).getByRole('heading')).toHaveText('영구 삭제');
  await expect(deleteDialog(page).getByRole('button', { name: '취소', exact: true })).toBeFocused();
  await expect(confirmDelete(page)).toBeEnabled();
  await expect(deleteDialog(page)).toContainText('되돌릴 수 없습니다');
  expect(await recycleCallCount(page, 'begin_delete_job')).toBe(0);
});

test('delete starts a recycle job and never calls the old path', async ({ page }) => {
  await installRecycle(page);
  await selectFirst(page);
  await list(page).press('Delete');
  await expect(confirmRecycle(page)).toBeEnabled();
  await confirmRecycle(page).click();
  await expect(recycleDialog(page)).toHaveCount(0);
  const started = await recycleCalls(page, 'begin_delete_job');
  expect(started).toEqual([{ request: { captureId: expect.any(String), mode: 'recycle', projectId: null } }]);
  expect(await recycleCallCount(page, 'prepare_operation')).toBe(0);
  expect(await recycleCallCount(page, 'execute_operation')).toBe(0);
  await expect.poll(() => recycleCallCount(page, 'discard_copy_capture')).toBe(1);
  const discarded = await recycleCalls(page, 'discard_copy_capture');
  expect(discarded).toEqual([{ request: { id: (started[0] as { request: { captureId: string } }).request.captureId } }]);
  await openJobs(page);
  await expect(page.getByRole('region', { name: '복사·삭제 작업', exact: true })).toBeVisible();
  expect(await recycleCallCount(page, 'discard_copy_capture')).toBe(1);
});

test('shift+delete confirms into a permanent job', async ({ page }) => {
  await installRecycle(page);
  await selectFirst(page);
  await list(page).press('Shift+Delete');
  await confirmDelete(page).click();
  await expect(deleteDialog(page)).toHaveCount(0);
  expect(await recycleCalls(page, 'begin_delete_job')).toEqual([{ request: { captureId: expect.any(String), mode: 'permanent', projectId: null } }]);
  await expect.poll(() => recycleCallCount(page, 'discard_copy_capture')).toBe(1);
  await openJobs(page);
  await expect(page.getByRole('region', { name: '복사·삭제 작업', exact: true })).toBeVisible();
  expect(await recycleCallCount(page, 'discard_copy_capture')).toBe(1);
});

test('a selection above 1,024 items can be deleted', async ({ page }) => {
  await installRecycle(page, { count: 1500 });
  await selectFirst(page);
  await list(page).press('Control+a');
  await expect(page.getByRole('region', { name: '패널 1', exact: true }).getByText('1,500개 선택')).toBeVisible();
  await expect(recycleButton(page)).toBeEnabled();
  await list(page).press('Shift+Delete');
  await expect(confirmDelete(page)).toBeEnabled();
  await expect(page.getByText('최대 1,024개', { exact: false })).toHaveCount(0);
  expect(await recycleCallCount(page, 'append_copy_capture')).toBe(12);
  await expect(deleteDialog(page)).toContainText('1,500');
  await expect(deleteDialog(page)).toContainText('외 1,484개');
});

test('escape discards the staged selection', async ({ page }) => {
  await installRecycle(page);
  await selectFirst(page);
  await list(page).press('Shift+Delete');
  await expect(confirmDelete(page)).toBeEnabled();
  await page.keyboard.press('Escape');
  await expect(deleteDialog(page)).toHaveCount(0);
  await expect.poll(() => recycleCallCount(page, 'discard_copy_capture')).toBe(1);
  expect(await recycleCallCount(page, 'begin_delete_job')).toBe(0);
  await list(page).press('Shift+Delete');
  await expect(confirmDelete(page)).toBeEnabled();
  await page.keyboard.press('Escape');
  await expect(deleteDialog(page)).toHaveCount(0);
  await expect.poll(() => recycleCallCount(page, 'discard_copy_capture')).toBe(2);
  expect(await recycleCallCount(page, 'begin_copy_capture')).toBe(2);
});

test('shift+delete does nothing while typing in the filter', async ({ page }) => {
  await installRecycle(page);
  await selectFirst(page);
  const filter = page.getByRole('searchbox', { name: '패널 1 이름 필터', exact: true });
  await filter.click();
  await filter.press('Shift+Delete');
  await filter.press('Delete');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  expect(await recycleCallCount(page, 'begin_copy_capture')).toBe(0);
});

test('recycle is refused with guidance on a drive without a recycle bin', async ({ page }) => {
  await installRecycle(page);
  await page.addInitScript(() => { window.recycle.fixedLocal = false; });
  await selectFirst(page);
  await list(page).press('Delete');
  await expect(recycleDialog(page).getByRole('alert')).toContainText('이 드라이브에서는 휴지통을 쓸 수 없습니다. 영구 삭제하려면 Shift+Delete를 누르세요.');
  await expect(confirmRecycle(page)).toBeDisabled();
  await confirmRecycle(page).dispatchEvent('click');
  expect(await recycleCallCount(page, 'begin_delete_job')).toBe(0);
});

test('a busy job is explained', async ({ page }) => {
  await installRecycle(page);
  await page.addInitScript(() => { window.recycle.startError = 'busy'; });
  await selectFirst(page);
  await list(page).press('Shift+Delete');
  await confirmDelete(page).click();
  await expect(deleteDialog(page).getByRole('alert')).toHaveText('다른 복사·삭제 작업이 진행 중입니다. 끝난 뒤 다시 시도하세요.');
  await expect(deleteDialog(page)).toBeVisible();
  await expect(confirmDelete(page)).toBeEnabled();
  expect(await recycleCallCount(page, 'discard_copy_capture')).toBe(0);
  await deleteDialog(page).getByRole('button', { name: '취소', exact: true }).click();
  await expect(deleteDialog(page)).toHaveCount(0);
  await expect.poll(() => recycleCallCount(page, 'discard_copy_capture')).toBe(1);
  expect(await recycleCallCount(page, 'begin_delete_job')).toBe(1);
});

test('the two trays keep different names', async ({ page }) => {
  await installRecycle(page);
  await seedTrays(page);
  await gotoRecycle(page);
  await openJobs(page);
  await expect(page.getByRole('button', { name: /파일 작업 \d+개/ })).toHaveCount(1);
  await expect(page.getByRole('button', { name: /^복사·삭제 작업/ })).toHaveCount(1);
});

test('the tray labels a delete job and hides destinations', async ({ page }) => {
  await installRecycle(page);
  await seedTrays(page);
  await gotoRecycle(page);
  await openJobs(page);
  await page.getByRole('region', { name: '복사·삭제 작업', exact: true }).getByRole('button', { name: /^복사·삭제 작업/ }).click();
  const dialog = page.getByRole('dialog', { name: '작업 진행과 결과', exact: true });
  await expect(dialog).toContainText('영구 삭제');
  await expect(dialog).toContainText('지운 항목 7개');
  await expect(dialog).toContainText('삭제를 취소해도 이미 지운 항목은 되돌릴 수 없습니다.');
  await dialog.getByRole('button', { name: '삭제 결과 보기', exact: true }).click();
  const results = dialog.getByRole('region', { name: '결과 페이지' }).getByRole('listitem');
  await expect(results).toHaveCount(3);
  await expect(results.first()).toContainText('삭제함: C:\\Native\\removed.txt');
  await expect(results.nth(1)).toContainText('선택한 뒤 다른 항목으로 바뀌어 건드리지 않았습니다.');
  await expect(results.nth(2)).toContainText('이 대상은 지원하지 않습니다. 링크, 드라이브 루트, 휴지통 안의 항목은 영구 삭제할 수 없습니다.');
  await expect(results.nth(2)).not.toContainText('휴지통으로 보낼');
  await expect(dialog.getByRole('region', { name: '결과 페이지' })).not.toContainText('→');
});

test('the tray counts roots sent to the Recycle Bin and entries removed, and no count after an interruption', async ({ page }) => {
  await installRecycle(page);
  await page.addInitScript(() => {
    const job = { projectId: null, outcomeCount: 3, journalSaved: true, bytesCopied: 0, bytesFound: 0, scanComplete: true, rootsTotal: 3 };
    const jobs = Reflect.get(window, 'p4CopyJobs');
    jobs.set('recycle-refused', { ...job, id: 'recycle-refused', status: 'failed', counts: { changed: 1, skipped: 0, failed: 2, unknown: 0 }, rootsCompleted: 3, kind: 'recycle' });
    jobs.set('delete-large', { ...job, id: 'delete-large', status: 'succeeded', counts: { changed: 3, skipped: 0, failed: 0, unknown: 0 }, rootsCompleted: 3, kind: 'delete', entriesRemoved: 5000 });
    jobs.set('delete-interrupted', { ...job, id: 'delete-interrupted', status: 'interrupted_unknown', counts: { changed: 1, skipped: 0, failed: 0, unknown: 2 }, rootsCompleted: 1, kind: 'delete' });
  });
  await gotoRecycle(page);
  await openJobs(page);
  await page.getByRole('region', { name: '복사·삭제 작업', exact: true }).getByRole('button', { name: /^복사·삭제 작업/ }).click();
  const rows = page.getByRole('dialog', { name: '작업 진행과 결과', exact: true }).getByRole('listitem');
  await expect(rows).toHaveCount(3);
  const recycled = rows.filter({ hasText: '휴지통으로 이동 · 일부 완료 · 실패' });
  await expect(recycled).toContainText('휴지통으로 보낸 항목 1개');
  await expect(recycled).not.toContainText('지운 항목');
  await expect(rows.filter({ hasText: '영구 삭제 · 완료' })).toContainText('지운 항목 5,000개');
  const interrupted = rows.filter({ hasText: '영구 삭제 · 결과 확인 필요' });
  await expect(interrupted).toContainText('처리 기록: 완료 1');
  await expect(interrupted).not.toContainText('지운 항목');
});

test('the tray words a delete failure in delete terms and adds nothing to a cancelled job', async ({ page }) => {
  await installRecycle(page);
  await page.addInitScript(() => {
    const job = { projectId: null, outcomeCount: 0, journalSaved: true, bytesCopied: 0, bytesFound: 0, scanComplete: true, rootsTotal: 1, rootsCompleted: 0, counts: { changed: 0, skipped: 0, failed: 0, unknown: 0 } };
    const jobs = Reflect.get(window, 'p4CopyJobs');
    jobs.set('delete-failed', { ...job, id: 'delete-failed', status: 'failed', failure: { code: 'not_found' }, kind: 'delete' });
    jobs.set('recycle-cancelled', { ...job, id: 'recycle-cancelled', status: 'cancelled', failure: { code: 'cancelled' }, kind: 'recycle' });
    jobs.set('copy-cancelled', { ...job, id: 'copy-cancelled', status: 'cancelled', failure: { code: 'cancelled' } });
  });
  await gotoRecycle(page);
  await openJobs(page);
  await page.getByRole('region', { name: '복사·삭제 작업', exact: true }).getByRole('button', { name: /^복사·삭제 작업/ }).click();
  const dialog = page.getByRole('dialog', { name: '작업 진행과 결과', exact: true });
  await expect(dialog.getByRole('heading', { name: '작업 진행과 결과', exact: true })).toBeVisible();
  const rows = dialog.getByRole('listitem');
  await expect(rows).toHaveCount(3);
  const failed = rows.filter({ hasText: '영구 삭제 · 실패' });
  await expect(failed).toContainText('삭제를 시작하지 못했습니다.');
  await expect(failed).not.toContainText('원본이나 대상 폴더');
  const cancelled = rows.filter({ hasText: '취소됨' });
  await expect(cancelled).toHaveCount(2);
  for (const row of [cancelled.first(), cancelled.last()]) {
    await expect(row).not.toContainText('작업을 처리하지 못했습니다');
    await expect(row).not.toContainText('삭제를 시작하지 못했습니다');
  }
});

test('the tray explains an incomplete delete record without copy wording', async ({ page }) => {
  await installRecycle(page);
  await seedTrays(page);
  await page.addInitScript(() => Reflect.set(window, 'p4CopyPageFault', 'invalid_state'));
  await gotoRecycle(page);
  await openJobs(page);
  await page.getByRole('region', { name: '복사·삭제 작업', exact: true }).getByRole('button', { name: /^복사·삭제 작업/ }).click();
  const dialog = page.getByRole('dialog', { name: '작업 진행과 결과', exact: true });
  await dialog.getByRole('button', { name: '삭제 결과 보기', exact: true }).click();
  const page_ = dialog.getByRole('region', { name: '결과 페이지' });
  await expect(page_.getByRole('alert')).toHaveText('기록이 끝나지 않았습니다. 원본 폴더에 남은 항목을 확인하세요. 삭제는 자동으로 다시 시작하지 않습니다.');
  await expect(page_.getByRole('alert')).not.toContainText('복사');
});

test('a failing capture summary explains that the delete did not start', async ({ page }) => {
  await installRecycle(page);
  await page.addInitScript(() => { window.recycle.describeError = 'io_error'; });
  await selectFirst(page);
  await list(page).press('Shift+Delete');
  await expect(deleteDialog(page).getByRole('alert')).toHaveText('삭제를 시작하지 못했습니다. 위쪽의 복사·삭제 작업에서 상태를 확인하세요.');
  await expect(confirmDelete(page)).toBeDisabled();
  expect(await recycleCallCount(page, 'describe_copy_capture')).toBe(1);
  expect(await recycleCallCount(page, 'discard_copy_capture')).toBe(0);
  await deleteDialog(page).getByRole('button', { name: '취소', exact: true }).click();
  await expect.poll(() => recycleCallCount(page, 'discard_copy_capture')).toBe(1);
  expect(await recycleCallCount(page, 'begin_delete_job')).toBe(0);
});
