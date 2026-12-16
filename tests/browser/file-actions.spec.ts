import { expandOperations } from './compact-ui-fixture';
import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { selectFirstRow } from './first-row-fixture';
import { openTransferDialog } from './v2-ui-fixture';

test.beforeEach(async ({ page }) => {
  await installOperations(page); await page.goto('/');
  await expect(page.getByRole('button', { name: '패널 1 새 폴더', exact: true })).toBeEnabled();
});

test('new folder previews exact paths before submit and displays completion results', async ({ page }, info) => {
  await page.getByRole('button', { name: '패널 1 새 폴더', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '새 폴더', exact: true });
  await dialog.getByRole('textbox', { name: '새 이름', exact: true }).fill('새 한글 폴더');
  await dialog.getByRole('button', { name: '대상 확인', exact: true }).click();
  await expect(dialog).toContainText('C:\\Temporary\\새 한글 폴더');
  expect(await page.evaluate(() => Reflect.get(window, 'p4Operations').size)).toBe(0);
  await page.screenshot({ path: info.outputPath('file-action-preview.png') });
  await dialog.getByRole('button', { name: '실행', exact: true }).click();
  await expect(dialog).not.toBeVisible();
  const tray = page.getByRole('region', { name: '파일 작업 기록' });
  await expandOperations(page);
  await expect(tray).toContainText('대기 중');
  await page.evaluate(() => Reflect.get(window, 'p4Finish')());
  await expect(tray).toContainText('완료');
  await tray.getByRole('button', { name: '결과 보기' }).click();
  const report = page.getByRole('dialog', { name: '파일 작업 결과' });
  await expect(report).toContainText('변경 1');
  await expect(report).toContainText('새 한글 폴더');
});

const prepared = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p4Calls') as { command: string; args: { request: { action: unknown } } }[]).filter(call => call.command === 'prepare_operation').map(call => call.args.request.action));

test('new file offers a text name, keeps the extension while typing and runs in one step', async ({ page }) => {
  await page.getByRole('button', { name: '패널 1 새 파일', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '새 파일', exact: true });
  const name = dialog.getByRole('textbox', { name: '파일 이름', exact: true });
  await expect(name).toHaveValue('새 텍스트 문서.txt');
  await expect(name).toBeFocused();
  await page.keyboard.type('memo');
  await expect(name).toHaveValue('memo.txt');
  await page.keyboard.press('Enter');
  await expect(dialog).toHaveCount(0);
  expect(await prepared(page)).toEqual([{ kind: 'new_file', parent: 'C:\\Temporary', name: 'memo.txt' }]);
  expect(await page.evaluate(() => Reflect.get(window, 'p4Operations').size)).toBe(1);
});

test('new file from the empty-space menu takes any extension and refuses an invalid or taken name', async ({ page }) => {
  await page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true }).dispatchEvent('contextmenu', { clientX: 200, clientY: 400 });
  await page.getByRole('menuitem', { name: '새 파일', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '새 파일', exact: true });
  const name = dialog.getByRole('textbox', { name: '파일 이름', exact: true });
  const create = dialog.getByRole('button', { name: '만들기', exact: true });
  await name.fill('a:b.txt');
  await expect(create).toBeDisabled();
  await expect(dialog.getByRole('alert')).toContainText('Windows에서 사용할 수 있는 파일명');
  await page.evaluate(() => Reflect.set(window, 'p4PrepareError', 'destination_exists'));
  await name.fill('Makefile');
  await create.click();
  await expect(dialog.getByRole('alert')).toContainText('같은 이름의 항목이 이미 있습니다');
  await page.evaluate(() => Reflect.set(window, 'p4PrepareError', null));
  await create.click();
  await expect(dialog).toHaveCount(0);
  expect((await prepared(page)).at(-1)).toEqual({ kind: 'new_file', parent: 'C:\\Temporary', name: 'Makefile' });
});

test('selection is bound to opaque entries and cancelling pending copy preparation never submits', async ({ page }) => {
  const rename = page.getByRole('button', { name: '패널 1 이름 변경', exact: true });
  await selectFirstRow(page);
  await page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true }).getByRole('option').first().click({ modifiers: ['Control'] });
  await expect(rename).toBeDisabled();
  await page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true }).getByRole('option').first().click();
  await expect(rename).toBeEnabled();
  await openTransferDialog(page, 'copy');
  const dialog = page.getByRole('dialog', { name: '파일 복사', exact: true });
  await dialog.getByRole('textbox', { name: '대상 폴더 절대 경로', exact: true }).fill('D:\\대상');
  await page.evaluate(() => Reflect.set(window, 'p4HoldCopyCapture', true));
  await dialog.getByRole('button', { name: '복사', exact: true }).click();
  await expect(dialog).toContainText('대상 확인 중');
  const call = await page.evaluate(() => Reflect.get(window, 'p4Calls').find((item: { command: string }) => item.command === 'append_copy_capture'));
  expect(call.args.request.selection.entryIds).toEqual(['entry-0']);
  expect(call.args.request.selection.identity.tabId).toBeTruthy();
  await dialog.getByRole('button', { name: '취소', exact: true }).click();
  await page.evaluate(() => Reflect.get(window, 'p4Release')());
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'p4Calls').filter((item: { command: string }) => item.command === 'discard_copy_capture').length)).toBe(1);
  expect(await page.evaluate(() => Reflect.get(window, 'p4CopyJobs').size)).toBe(0);
});

test('composition Enter cannot prepare or execute a file change', async ({ page }) => {
  await page.getByRole('button', { name: '패널 1 새 폴더', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '새 폴더', exact: true });
  const input = dialog.getByRole('textbox');
  await input.dispatchEvent('compositionstart');
  await input.fill('조합 이름');
  await input.press('Enter');
  await input.dispatchEvent('compositionend');
  await input.press('Enter');
  expect(await page.evaluate(() => Reflect.get(window, 'p4Calls').filter((item: { command: string }) => item.command === 'prepare_operation').length)).toBe(0);
  await dialog.getByRole('button', { name: '대상 확인' }).click();
  await expect(dialog).toContainText('C:\\Temporary\\조합 이름');
  expect(await page.evaluate(() => Reflect.get(window, 'p4Operations').size)).toBe(0);
});

test('dismissed preparation discards its eventual result without executing', async ({ page }) => {
  await page.evaluate(() => Reflect.set(window, 'p4HoldPrepare', true));
  await page.getByRole('button', { name: '패널 1 새 폴더', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '새 폴더', exact: true });
  await dialog.getByRole('textbox').fill('abandoned');
  await dialog.getByRole('button', { name: '대상 확인' }).click();
  await expect(dialog).toContainText('대상 확인 중');
  await dialog.getByRole('button', { name: '취소' }).click();
  await page.evaluate(() => Reflect.get(window, 'p4Release')());
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'p4Calls').filter((item: { command: string }) => item.command === 'discard_operation').length)).toBe(1);
  expect(await page.evaluate(() => Reflect.get(window, 'p4Operations').size)).toBe(0);
});

test('a lost submit response retains the immutable ID for an idempotent retry', async ({ page }) => {
  await page.evaluate(() => Reflect.set(window, 'p4LoseReply', true));
  await page.getByRole('button', { name: '패널 1 새 폴더', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '새 폴더', exact: true });
  await dialog.getByRole('textbox').fill('retained');
  await dialog.getByRole('button', { name: '대상 확인' }).click();
  await dialog.getByRole('button', { name: '실행', exact: true }).click();
  await expect(dialog.getByRole('alert')).toBeVisible();
  await dialog.getByRole('button', { name: '실행', exact: true }).click();
  await expect(dialog).not.toBeVisible();
  const ids = await page.evaluate(() => Reflect.get(window, 'p4Calls').filter((item: { command: string }) => item.command === 'execute_operation').map((item: { args: { request: { id: string } } }) => item.args.request.id));
  expect(ids).toEqual(['operation-1', 'operation-1']);
  expect(await page.evaluate(() => Reflect.get(window, 'p4Operations').size)).toBe(1);
});
