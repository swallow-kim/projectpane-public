import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';

// Every clipboard command is mocked. These tests never read or change the host clipboard.
const list = (page: Page) => page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
const calls = (page: Page, command: string) => page.evaluate(command => (Reflect.get(window, 'p4Calls') as { command: string; args: unknown }[]).filter(call => call.command === command), command);
test.beforeEach(async ({ page }) => {
  await installOperations(page); await page.goto('/');
  await expect(page.getByRole('button', { name: '패널 1 새 폴더', exact: true })).toBeEnabled();
  await list(page).getByRole('option').first().click();
  await expect(list(page).getByRole('option').first()).toHaveAttribute('aria-selected', 'true');
  await expect(page.getByRole('region', { name: '패널 1', exact: true }).getByRole('button', { name: '복사', exact: true })).toBeEnabled();
});

test('copy writes the app record and Windows, and paste uses the record while the clipboard is unchanged', async ({ page }) => {
  await list(page).press('Control+c');
  await expect(page.locator('.transfer-status')).toContainText('복사 1개 · Ctrl+V로 붙여넣기');
  expect(await calls(page, 'publish_copy_capture')).toHaveLength(1);
  await list(page).press('Control+v');
  await expect.poll(async () => calls(page, 'begin_copy_job')).toHaveLength(1);
  expect(await calls(page, 'capture_copy_clipboard')).toHaveLength(0);
});
test('paste reads Windows after another program changed the clipboard', async ({ page }) => {
  await list(page).press('Control+c');
  await expect.poll(async () => calls(page, 'publish_copy_capture')).toHaveLength(1);
  await page.evaluate(() => { Reflect.set(window, 'p4ClipboardSequence', 99); Reflect.set(window, 'p4ClipboardMarker', null); });
  await list(page).press('Control+v');
  await expect.poll(async () => calls(page, 'capture_copy_clipboard')).toHaveLength(1);
  await expect(page.locator('.transfer-status')).not.toContainText('복사 1개');
});
/** What was asked of the core, without what is asked again and again while jobs go on. */
const asked = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p4Calls') as { command: string; args: unknown }[])
  .filter(({ command }) => !['list_copy_jobs', 'get_operation_state'].includes(command)).map(({ command, args }) => [command, args]));
// The list of files is only read once. A program that makes it late would have to do so twice, and a number would be out of date then.
for (const intent of ['copy', 'move'] as const) test(`a paste on this PC reads the files of another program once and takes those that are there (${intent})`, async ({ page }) => {
  await page.evaluate(intent => { Reflect.set(window, 'p4ClipboardIntent', intent); Reflect.set(window, 'p4ClipboardReplaced', true); }, intent);
  const before = (await asked(page)).length;
  await list(page).press('Control+v');
  const reading = [['clipboard_state', {}], ['capture_copy_clipboard', { acceptCut: intent === 'move', sequence: null }]];
  if (intent === 'move') {
    await expect(page.getByRole('dialog')).toContainText('다른 프로그램에서 잘라낸 항목입니다');
    await expect.poll(async () => (await asked(page)).slice(before)).toEqual([...reading, ['describe_copy_capture', { request: { id: 'capture-1' } }]]);
    return;
  }
  await expect(page.locator('.transfer-status')).toContainText('복사 작업 1개 시작.');
  await expect.poll(async () => (await asked(page)).slice(before)).toEqual([...reading,
    ['begin_copy_job', { request: { captureId: 'capture-1', destination: 'C:\\Temporary', projectId: null, conflictPolicy: 'fail' }, newNames: { scope: 'own_folder', language: 'ko' } }],
    ['discard_copy_capture', { request: { id: 'capture-1' } }]]);
});
test('files that cannot be read from the clipboard any more are not pasted, in the words of before', async ({ page }) => {
  await page.evaluate(() => Reflect.set(window, 'p4RejectExternal', true));
  await list(page).press('Control+v');
  await expect(page.getByRole('alert')).toHaveText('Windows 클립보드가 바뀌어 붙여넣지 않았습니다. 다시 시도하세요.');
});
test('a cut puts only a marker on Windows and pastes as a move inside the app', async ({ page }) => {
  await list(page).press('Control+x');
  await expect(page.locator('.transfer-status')).toContainText('ProjectPane 안에서 Ctrl+V');
  expect(await calls(page, 'mark_cut_clipboard')).toHaveLength(1);
  expect(await calls(page, 'publish_copy_capture')).toHaveLength(0);
  await list(page).press('Control+v');
  await expect.poll(async () => calls(page, 'execute_operation')).toHaveLength(1);
  expect(await calls(page, 'begin_copy_job')).toHaveLength(0);
  await expect(page.getByRole('dialog')).toHaveCount(0);
});
test('changed Windows clipboard cancels a pending cut before showing a move', async ({ page }) => {
  await list(page).press('Control+x');
  await expect.poll(async () => calls(page, 'mark_cut_clipboard')).toHaveLength(1);
  // Another program puts files on the clipboard.
  await page.evaluate(() => { Reflect.set(window, 'p4ClipboardSequence', 99); Reflect.set(window, 'p4ClipboardMarker', null); Reflect.set(window, 'p4ClipboardFiles', true); });
  await list(page).press('Control+v');
  await expect(page.getByRole('alert')).toContainText('앱 잘라내기를 취소했습니다');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await list(page).press('Control+v');
  await expect.poll(async () => calls(page, 'capture_copy_clipboard')).toHaveLength(1);
});
test('a clipboard change during source capture cannot leave a usable record', async ({ page }) => {
  await page.evaluate(() => Reflect.set(window, 'p4HoldCapture', true));
  await list(page).press('Control+x');
  await expect.poll(async () => calls(page, 'capture_transfer')).toHaveLength(1);
  await page.evaluate(() => { Reflect.set(window, 'p4ClipboardSequence', 2); Reflect.get(window, 'p4Release')(); });
  await expect(page.getByRole('alert')).toContainText('선택 항목을 모으는 동안 Windows 클립보드가 바뀌어 취소했습니다');
  expect(await calls(page, 'mark_cut_clipboard')).toHaveLength(0);
});
test('Windows write failure keeps an app-only copy with a warning', async ({ page }) => {
  await page.evaluate(() => Reflect.set(window, 'p4PublishError', 'resource_limit'));
  await list(page).press('Control+c');
  await expect(page.getByRole('alert')).toContainText('Windows 클립보드에 올리지 못했습니다');
  await expect(page.getByRole('alert')).toContainText('선택을 줄이거나 같은 폴더의 항목만 골라 다시 복사하세요');
  await expect(page.getByRole('alert')).not.toContainText('다른 프로그램');
  await expect(page.locator('.transfer-status')).toContainText('앱 안에서만 Ctrl+V');
  await list(page).press('Control+v');
  await expect.poll(async () => calls(page, 'begin_copy_job')).toHaveLength(1);
  expect(await calls(page, 'capture_copy_clipboard')).toHaveLength(0);
});
test('copy works while the clipboard content cannot be parsed', async ({ page }) => {
  await page.evaluate(() => Reflect.set(window, 'p4ClipboardUnreadable', true));
  await list(page).press('Control+c');
  await expect(page.locator('.transfer-status')).toContainText('복사 1개 · Ctrl+V로 붙여넣기');
  expect(await calls(page, 'publish_copy_capture')).toHaveLength(1);
  expect(await calls(page, 'clipboard_state')).toHaveLength(0);
  expect((await calls(page, 'clipboard_sequence')).length).toBeGreaterThan(0);
});
test('a cut works while the clipboard content cannot be parsed', async ({ page }) => {
  await page.evaluate(() => Reflect.set(window, 'p4ClipboardUnreadable', true));
  await list(page).press('Control+x');
  await expect(page.locator('.transfer-status')).toContainText('ProjectPane 안에서 Ctrl+V');
  expect(await calls(page, 'mark_cut_clipboard')).toHaveLength(1);
  expect(await calls(page, 'clipboard_state')).toHaveLength(0);
});
test('a Windows write failure blames another program only for a busy or denied clipboard', async ({ page }) => {
  await page.evaluate(() => Reflect.set(window, 'p4PublishError', 'io_error'));
  await list(page).press('Control+c');
  await expect(page.getByRole('alert')).toContainText('Windows 클립보드에 올리지 못했습니다');
  await expect(page.getByRole('alert')).toContainText('다른 프로그램이 클립보드를 쓰는 중일 수 있습니다');
});
test('a copy is cancelled when the clipboard cannot be read before or after collecting', async ({ page }) => {
  await page.evaluate(() => { Reflect.set(window, 'p4SequenceUnreadable', true); Reflect.set(window, 'p4ClipboardUnreadable', true); Reflect.set(window, 'p4PublishError', 'resource_limit'); });
  await list(page).press('Control+c');
  await expect(page.getByRole('alert')).toContainText('Windows 클립보드를 읽을 수 없어 복사·잘라내기를 취소했습니다');
  expect(await calls(page, 'publish_copy_capture')).toHaveLength(0);
  await expect(page.locator('.transfer-status')).not.toContainText('복사 1개');
  await list(page).press('Control+v');
  await expect(page.getByRole('alert')).toContainText('Windows 클립보드를 읽을 수 없어 붙여넣지 않았습니다');
  expect(await calls(page, 'capture_copy_clipboard')).toHaveLength(0);
  expect(await calls(page, 'begin_copy_job')).toHaveLength(0);
});
test('a copy whose first clipboard read failed uses the read after collecting as its baseline', async ({ page }) => {
  await page.evaluate(() => { Reflect.set(window, 'p4SequenceUnreadable', true); Reflect.set(window, 'p4PublishError', 'resource_limit'); Reflect.set(window, 'p4HoldCopyCapture', true); });
  await list(page).press('Control+c');
  await expect.poll(async () => calls(page, 'seal_copy_capture')).toHaveLength(1);
  await page.evaluate(() => { Reflect.set(window, 'p4SequenceUnreadable', false); Reflect.get(window, 'p4Release')(); });
  await expect(page.getByRole('alert')).toContainText('Windows 클립보드에 올리지 못했습니다');
  await expect(page.locator('.transfer-status')).toContainText('앱 안에서만 Ctrl+V');
  // The clipboard is unchanged since the second read, so the app record is pasted.
  await list(page).press('Control+v');
  await expect.poll(async () => calls(page, 'begin_copy_job')).toHaveLength(1);
  expect(await calls(page, 'capture_copy_clipboard')).toHaveLength(0);
});
test('an unreadable clipboard never pastes from the app record', async ({ page }) => {
  await list(page).press('Control+c');
  await expect.poll(async () => calls(page, 'publish_copy_capture')).toHaveLength(1);
  await page.evaluate(() => Reflect.set(window, 'p4ClipboardUnreadable', true));
  await list(page).press('Control+v');
  await expect(page.getByRole('alert')).toContainText('Windows 클립보드를 읽을 수 없어 붙여넣지 않았습니다');
  expect(await calls(page, 'begin_copy_job')).toHaveLength(0);
  // A failed read keeps the record: once the clipboard reads again, it pastes from the record.
  await page.evaluate(() => Reflect.set(window, 'p4ClipboardUnreadable', false));
  await list(page).press('Control+v');
  await expect.poll(async () => calls(page, 'begin_copy_job')).toHaveLength(1);
  expect(await calls(page, 'capture_copy_clipboard')).toHaveLength(0);
});
test('the toolbar paste button pastes from Windows without an app record', async ({ page }) => {
  const paste = page.getByRole('region', { name: '패널 1', exact: true }).getByRole('button', { name: '붙여넣기', exact: true });
  await expect(paste).toBeEnabled();
  await expect(paste).toHaveAttribute('title', '붙여넣기 (Ctrl+V)');
  await paste.click();
  await expect.poll(async () => calls(page, 'capture_copy_clipboard')).toHaveLength(1);
});
test('an external cut pastes only after confirming a copy', async ({ page }) => {
  await page.evaluate(() => Reflect.set(window, 'p4ClipboardIntent', 'move'));
  await list(page).press('Control+v');
  await expect(page.getByRole('dialog')).toContainText('다른 프로그램에서 잘라낸 항목입니다');
  expect((await calls(page, 'capture_copy_clipboard'))[0]?.args).toMatchObject({ acceptCut: true });
  expect(await calls(page, 'begin_copy_job')).toHaveLength(0);
  await page.getByRole('dialog').getByRole('button', { name: '복사', exact: true }).click();
  await expect.poll(async () => calls(page, 'begin_copy_job')).toHaveLength(1);
  expect(await calls(page, 'capture_transfer')).toHaveLength(0);
});
test('Escape after a copy says the items stay on the Windows clipboard', async ({ page }) => {
  await list(page).press('Control+c');
  await expect.poll(async () => calls(page, 'publish_copy_capture')).toHaveLength(1);
  await list(page).press('Escape');
  await expect(page.locator('.transfer-status')).toContainText('앱의 복사 기록을 비웠습니다. Windows 클립보드에는 그대로 남아 있습니다.');
});
test('Escape after an app-only copy does not mention the Windows clipboard', async ({ page }) => {
  await page.evaluate(() => Reflect.set(window, 'p4PublishError', 'io_error'));
  await list(page).press('Control+c');
  await expect(page.locator('.transfer-status')).toContainText('앱 안에서만 Ctrl+V');
  await list(page).press('Escape');
  await expect(page.locator('.transfer-status')).toContainText('앱의 복사 기록을 비웠습니다');
  await expect(page.locator('.transfer-status')).not.toContainText('그대로 남아 있습니다');
});
test('a cleared cut leaves a marker that pastes nothing', async ({ page }) => {
  await list(page).press('Control+x');
  await expect.poll(async () => calls(page, 'mark_cut_clipboard')).toHaveLength(1);
  await list(page).press('Escape');
  await expect(page.locator('.transfer-status')).toContainText('잘라내기를 취소했습니다');
  await list(page).press('Control+v');
  await expect(page.getByRole('alert')).toContainText('다시 잘라내세요');
  expect(await calls(page, 'capture_copy_clipboard')).toHaveLength(0);
});
test('cut over the move limit falls back to copy without touching the Windows clipboard', async ({ page }) => {
  await page.evaluate(() => Reflect.set(window, 'p4CaptureTransferError', 'payload_limit'));
  await list(page).press('Control+x');
  await expect(page.getByRole('dialog')).toContainText('복사로 전환했습니다');
  expect(await calls(page, 'mark_cut_clipboard')).toHaveLength(0);
  expect(await calls(page, 'publish_copy_capture')).toHaveLength(0);
});
test('Ctrl+Shift+V pastes like Ctrl+V and explains once', async ({ page }) => {
  await list(page).press('Control+c');
  await expect.poll(async () => calls(page, 'publish_copy_capture')).toHaveLength(1);
  await list(page).press('Control+Shift+v');
  await expect.poll(async () => calls(page, 'begin_copy_job')).toHaveLength(1);
  await expect(page.locator('.transfer-status')).toContainText('Ctrl+Shift+V는 이제 Ctrl+V와 같습니다');
  await list(page).press('Control+Shift+v');
  await expect.poll(async () => calls(page, 'begin_copy_job')).toHaveLength(2);
  await expect(page.locator('.transfer-status')).not.toContainText('Ctrl+Shift+V는 이제');
});
