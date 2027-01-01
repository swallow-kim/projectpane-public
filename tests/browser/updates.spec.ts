import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { updateButton } from './v2-ui-fixture';

async function updates(page: Page, installed = true, ephemeral = false, failed = false, slow = false, readOnly = false) {
  await installProjects(page, ephemeral, readOnly);
  await page.addInitScript(({ installed, failed, slow }) => {
    const api = Reflect.get(window, '__TAURI_INTERNALS__');
    const original = api.invoke;
    const calls: string[] = [];
    const state = { currentVersion: '1.3.0', installed, phase: 'idle', version: null as string | null,
      notes: null as string | null, error: null as string | null, received: 0, total: null, lastCheck: null, previousInstall: null };
    Object.assign(window, { updateCalls: calls, updateState: state });
    let finishDownload: (() => void) | undefined;
    api.invoke = async (command: string, args: Record<string, unknown>) => {
      if (!['update_status', 'check_update', 'download_update', 'cancel_update_download', 'install_update', 'open_update_page'].includes(command)) return original(command, args);
      calls.push(command);
      if (command === 'check_update') Object.assign(state, { phase: 'available', version: '1.3.1', notes: '<script>synthetic-not-executed</script> 새 버전' });
      if (command === 'download_update') {
        if (slow) {
          state.phase = 'downloading';
          await new Promise<void>(resolve => { finishDownload = resolve; });
        } else Object.assign(state, { phase: failed ? 'error' : 'ready', error: failed ? 'download_or_signature' : null });
      }
      if (command === 'cancel_update_download') { state.phase = 'available'; finishDownload?.(); }
      if (command === 'install_update') state.phase = 'preparing';
      return structuredClone(state);
    };
  }, { installed, failed, slow });
  await page.goto('/');
  await updateButton(page).click();
  await expect(page.getByRole('dialog', { name: 'ProjectPane 업데이트' })).toBeVisible();
}
test('manual check, separate download/install choices, escaped notes and no unsolicited install', async ({ page }) => {
  await updates(page);
  const dialog = page.getByRole('dialog', { name: 'ProjectPane 업데이트' });
  await dialog.getByRole('button', { name: '업데이트 확인', exact: true }).click();
  await expect(dialog).toContainText('<script>synthetic-not-executed</script>');
  expect(await page.evaluate(() => Reflect.get(window, 'updateCalls').includes('install_update'))).toBe(false);
  await dialog.getByRole('button', { name: '다운로드', exact: true }).click();
  await expect(dialog).toContainText('서명 확인 완료');
  expect(await page.evaluate(() => Reflect.get(window, 'updateCalls').includes('install_update'))).toBe(false);
  await dialog.getByRole('button', { name: '설치 후 다시 시작' }).click();
  await expect(dialog).toContainText('설정 저장을 확인');
  await expect(dialog.getByRole('button', { name: '닫기', exact: true })).toBeDisabled();
});
for (const { state, stay } of [{ state: 'results_unsaved', stay: '창 유지' }, { state: 'servers_unclear', stay: '결과 보기' }]) {
  test(`an update does not close the app over what somebody has to look at (${state})`, async ({ page }) => {
    await updates(page);
    const dialog = page.getByRole('dialog', { name: 'ProjectPane 업데이트' });
    for (const name of ['업데이트 확인', '다운로드', '설치 후 다시 시작']) await dialog.getByRole('button', { name, exact: true }).click();
    await expect(dialog).toContainText('설정 저장을 확인');
    await page.evaluate(state => Reflect.get(window, 'p3OperationClose')(state), state);
    await expect(page.getByRole('dialog', { name: '파일 작업을 마친 뒤 닫기' }).getByRole('button')).toHaveText([stay]);
  });
}
test('an update does not close the app over what was not uploaded to a server', async ({ page }) => {
  await updates(page);
  const dialog = page.getByRole('dialog', { name: 'ProjectPane 업데이트' });
  for (const name of ['업데이트 확인', '다운로드', '설치 후 다시 시작']) await dialog.getByRole('button', { name, exact: true }).click();
  await expect(dialog).toContainText('설정 저장을 확인');
  await page.evaluate(() => Reflect.get(window, 'p3OperationClose')('edits_unsent'));
  // The list is there again after the update.
  await expect(page.getByRole('dialog', { name: '서버에 올리지 않은 변경이 있습니다' }).getByRole('button')).toHaveText(['올리고 종료', '그대로 두고 종료', '편집 목록 보기']);
});
test('the update button checks at once, and opening it again keeps a version already found', async ({ page }) => {
  await updates(page);
  const dialog = page.getByRole('dialog', { name: 'ProjectPane 업데이트' });
  const checks = () => page.evaluate(() => Reflect.get(window, 'updateCalls').filter((call: string) => call === 'check_update').length);
  await expect(dialog).toContainText('새 버전 1.3.1');
  expect(await checks()).toBe(1);
  await page.keyboard.press('Escape');
  await updateButton(page).click();
  await expect(dialog).toContainText('새 버전 1.3.1');
  expect(await checks()).toBe(1);
});
test('portable never offers an installer action', async ({ page }) => {
  await updates(page, false);
  const dialog = page.getByRole('dialog', { name: 'ProjectPane 업데이트' });
  await dialog.getByRole('button', { name: '업데이트 확인', exact: true }).click();
  await expect(dialog).toContainText('앱 내 설치를 지원하지 않습니다');
  await expect(dialog.getByRole('button', { name: '다운로드', exact: true })).toHaveCount(0);
  await expect(dialog.getByRole('button', { name: '설치 후 다시 시작' })).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(dialog).not.toBeVisible();
  // Focus returns to the update button, which now says so and carries the dot.
  await expect(updateButton(page)).toBeFocused();
  await expect(updateButton(page)).toHaveAccessibleName('새 업데이트');
  await expect(updateButton(page).locator('.attention-dot')).toBeVisible();
});
test('failed signature keeps installation unavailable', async ({ page }) => {
  await updates(page, true, false, true);
  const dialog = page.getByRole('dialog', { name: 'ProjectPane 업데이트' });
  await dialog.getByRole('button', { name: '업데이트 확인', exact: true }).click();
  await dialog.getByRole('button', { name: '다운로드', exact: true }).click();
  await expect(dialog.getByRole('alert')).toContainText('설치를 시작하지 않았습니다');
  await expect(dialog.getByRole('button', { name: '설치 후 다시 시작' })).toHaveCount(0);
});
test('without a saved project the update installs and says tabs are not restored', async ({ page }) => {
  await updates(page, true, true);
  const dialog = page.getByRole('dialog', { name: 'ProjectPane 업데이트' });
  await dialog.getByRole('button', { name: '업데이트 확인', exact: true }).click();
  await dialog.getByRole('button', { name: '다운로드', exact: true }).click();
  await expect(dialog).toContainText('열린 탭이 복원되지 않습니다');
  await dialog.getByRole('button', { name: '설치 후 다시 시작' }).click();
  await expect(dialog).toContainText('설정 저장을 확인');
  expect(await page.evaluate(() => Reflect.get(window, 'updateCalls').includes('install_update'))).toBe(true);
});
test('read-only projects keep installation unavailable and say why', async ({ page }) => {
  await updates(page, true, false, false, false, true);
  const dialog = page.getByRole('dialog', { name: 'ProjectPane 업데이트' });
  await dialog.getByRole('button', { name: '업데이트 확인', exact: true }).click();
  await dialog.getByRole('button', { name: '다운로드', exact: true }).click();
  await expect(dialog.getByRole('button', { name: '설치 후 다시 시작' })).toBeDisabled();
  await expect(dialog).toContainText('읽기 전용 상태라');
});

test('cancelling a pending download returns to available without invoking install', async ({ page }) => {
  await updates(page, true, false, false, true);
  const dialog = page.getByRole('dialog', { name: 'ProjectPane 업데이트' });
  await dialog.getByRole('button', { name: '업데이트 확인', exact: true }).click();
  await dialog.getByRole('button', { name: '다운로드', exact: true }).click();
  await dialog.getByRole('button', { name: '다운로드 취소' }).click();
  await expect(dialog.getByRole('button', { name: '다운로드', exact: true })).toBeEnabled();
  await expect(dialog.getByRole('button', { name: '설치 후 다시 시작' })).toHaveCount(0);
  expect(await page.evaluate(() => Reflect.get(window, 'updateCalls').includes('install_update'))).toBe(false);
});
