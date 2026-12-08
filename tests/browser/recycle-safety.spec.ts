import { expect, test } from '@playwright/test';
import { confirmRecycle, installRecycle, openRecycle, recycleButton, recycleCallCount, recycleDialog } from './p4-recycle-fixture';

test('pending staging cancellation discards the eventual capture', async ({ page }, info) => {
  await installRecycle(page);
  await page.goto('/');
  await page.evaluate(() => { window.recycle.holdStage = true; });
  await page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true }).getByRole('option').first().click();
  await recycleButton(page).click();
  await expect(confirmRecycle(page)).toBeDisabled();
  await expect(recycleDialog(page).getByRole('button', { name: '취소', exact: true })).toBeFocused();
  await page.screenshot({ path: info.outputPath('recycle-pending.png') });
  await recycleDialog(page).getByRole('button', { name: '취소', exact: true }).click();
  await page.evaluate(() => window.recycle.release());
  await expect.poll(() => recycleCallCount(page, 'discard_copy_capture')).toBe(1);
  expect(await recycleCallCount(page, 'begin_delete_job')).toBe(0);
});

// The delete flow's own guidance: its limits are open selections and jobs, its results live in the job tray.
const refusals = {
  invalid_request: '선택한 항목을 삭제할 수 없습니다. 링크나 드라이브 루트가 들어 있거나 목록이 바뀌었을 수 있습니다. 목록을 새로 고친 뒤 다시 선택하세요.',
  stale_request: '삭제를 시작하지 못했습니다. 위쪽의 복사·삭제 작업에서 상태를 확인하세요.',
  resource_limit: '대기 중인 선택이나 작업이 너무 많습니다. 다른 복사·삭제 창을 닫거나 진행 중인 작업이 끝난 뒤 다시 시도하세요.',
  access_denied: '삭제를 시작하지 못했습니다. 위쪽의 복사·삭제 작업에서 상태를 확인하세요.',
};
for (const [code, text] of Object.entries(refusals)) {
  test(`native staging refusal ${code} cannot be submitted`, async ({ page }, info) => {
    await installRecycle(page);
    await page.goto('/');
    await page.evaluate(code => { window.recycle.stageError = code; }, code);
    await page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true }).getByRole('option').first().click();
    await recycleButton(page).click();
    await expect(recycleDialog(page).getByRole('alert')).toHaveText(text);
    await expect(confirmRecycle(page)).toBeDisabled();
    await page.screenshot({ path: info.outputPath(`recycle-refusal-${code}.png`) });
    await page.keyboard.press('Enter');
    expect(await recycleCallCount(page, 'begin_delete_job')).toBe(0);
  });
}

for (const mismatch of ['kind', 'project', 'destination', 'count'] as const) {
  test(`treats a delete job reply with mismatched ${mismatch} as uncertain and releases the capture once`, async ({ page }) => {
    await installRecycle(page);
    await openRecycle(page);
    await page.evaluate(mismatch => { window.recycle.mismatch = mismatch; }, mismatch);
    await confirmRecycle(page).click();
    await expect(recycleDialog(page).getByRole('alert')).toContainText('자동으로 다시 실행하지 않습니다');
    await expect(confirmRecycle(page)).toBeDisabled();
    await expect.poll(() => recycleCallCount(page, 'discard_copy_capture')).toBe(1);
    expect(await recycleCallCount(page, 'begin_delete_job')).toBe(1);
  });
}

test('stale source at confirmation shows refusal without recording success', async ({ page }) => {
  await installRecycle(page);
  await openRecycle(page);
  await expect(confirmRecycle(page)).toBeEnabled();
  await page.evaluate(() => { window.recycle.startError = 'stale_request'; });
  await confirmRecycle(page).click();
  await expect(recycleDialog(page).getByRole('alert')).toHaveText('삭제를 시작하지 못했습니다. 위쪽의 복사·삭제 작업에서 상태를 확인하세요.');
  expect(await page.evaluate(() => Reflect.get(window, 'p4Operations').size)).toBe(0);
  expect(await page.evaluate(() => Reflect.get(window, 'p4CopyJobs').size)).toBe(0);
});

test('holding the opening Enter cannot confirm when the staged summary arrives', async ({ page }) => {
  await installRecycle(page);
  await page.goto('/');
  await page.evaluate(() => { window.recycle.holdStage = true; });
  await page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true }).getByRole('option').first().click();
  await expect(recycleButton(page)).toBeEnabled();
  await recycleButton(page).focus();
  await expect(recycleButton(page)).toBeFocused();
  await page.keyboard.down('Enter');
  await expect(recycleDialog(page)).toBeVisible();
  await page.evaluate(() => window.recycle.release());
  await expect(confirmRecycle(page)).toBeEnabled();
  await expect(recycleDialog(page).getByRole('button', { name: '취소', exact: true })).toBeFocused();
  await page.keyboard.down('Enter');
  await page.keyboard.up('Enter');
  await expect(recycleDialog(page)).toBeVisible();
  expect(await recycleCallCount(page, 'begin_delete_job')).toBe(0);
});

test('composition, 229, repeated keys and Enter on the source list never submit', async ({ page }) => {
  await installRecycle(page);
  await openRecycle(page);
  await expect(confirmRecycle(page)).toBeEnabled();
  const confirm = confirmRecycle(page);
  await confirm.focus();
  await confirm.dispatchEvent('compositionstart');
  await page.keyboard.press('Enter');
  await confirm.dispatchEvent('click');
  await confirm.dispatchEvent('compositionend');
  await page.keyboard.press('Enter');
  for (const props of [{ isComposing: true }, { keyCode: 229 }, { repeat: true }]) {
    expect(await confirm.evaluate((button, props) => button.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true, ...props })), props)).toBe(false);
  }
  await recycleDialog(page).getByRole('definition').click();
  await recycleDialog(page).locator('.operation-paths').focus();
  await page.keyboard.press('Enter');
  await page.keyboard.press('Delete');
  await page.keyboard.press('Shift+Delete');
  expect(await recycleCallCount(page, 'begin_delete_job')).toBe(0);
});

test('rapid confirmation submits once and blocks cancellation while pending', async ({ page }, info) => {
  await installRecycle(page);
  await openRecycle(page);
  await expect(confirmRecycle(page)).toBeEnabled();
  await page.evaluate(() => { window.recycle.holdStart = true; });
  await confirmRecycle(page).evaluate(button => {
    if (!(button instanceof HTMLButtonElement)) throw new Error('Expected confirm button');
    button.click(); button.click();
  });
  await expect(confirmRecycle(page)).toBeDisabled();
  await expect(recycleDialog(page).getByRole('button', { name: '취소', exact: true })).toBeDisabled();
  await page.keyboard.press('Escape');
  await expect(recycleDialog(page)).toBeVisible();
  expect(await recycleCallCount(page, 'begin_delete_job')).toBe(1);
  await page.screenshot({ path: info.outputPath('recycle-submitting.png') });
  await page.evaluate(() => window.recycle.release());
  await expect(recycleDialog(page)).not.toBeVisible();
});
