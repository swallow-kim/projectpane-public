import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';

// Every clipboard command is mocked. These tests never read or change the host clipboard.
const list = (page: Page) => page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
const status = (page: Page) => page.locator('.transfer-status');
const calls = (page: Page, command: string) => page.evaluate(command => (Reflect.get(window, 'p4Calls') as { command: string; args: unknown }[]).filter(call => call.command === command), command);
const set = (page: Page, name: string, value: unknown) => page.evaluate(([name, value]) => { Reflect.set(window, name as string, value); }, [name, value]);
const release = (page: Page) => page.evaluate(() => Reflect.get(window, 'p4Release')());
/** Opens a project and a folder in it that has files: the fixture's projects start in a missing folder. */
async function openProject(page: Page, name: 'Alpha' | 'Beta') {
  const tab = page.getByRole('tablist', { name: '프로젝트', exact: true }).getByRole('tab', { name, exact: true });
  await tab.click(); await expect(tab).toHaveAttribute('aria-selected', 'true');
  const address = page.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.fill(`C:\\${name}\\files`); await address.press('Enter');
  await expect(list(page).getByRole('option').first()).toBeVisible();
  await expect(page.getByRole('button', { name: '패널 1 새 폴더', exact: true })).toBeEnabled();
}
async function start(page: Page, entries = 1) {
  await installOperations(page, entries); await page.goto('/');
  await openProject(page, 'Alpha');
  await list(page).getByRole('option').first().click();
  await expect(page.getByRole('region', { name: '패널 1', exact: true }).getByRole('button', { name: '복사', exact: true })).toBeEnabled();
}

test('a cut in one project moves the items when pasted in another', async ({ page }) => {
  await start(page);
  await list(page).press('Control+x');
  await expect(status(page)).toContainText('잘라내기 1개');
  await openProject(page, 'Beta');
  await expect(status(page)).toContainText('잘라내기 1개');
  await list(page).press('Control+v');
  await expect.poll(() => calls(page, 'execute_operation')).toHaveLength(1);
  expect((await calls(page, 'prepare_transfer'))[0]?.args).toMatchObject({ request: { projectId: 'beta', destination: 'C:\\Beta\\files' } });
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(status(page)).not.toContainText('잘라내기 1개');
});

test('a cut can come back to its own project and Escape cancels it in any project', async ({ page }) => {
  await start(page);
  await list(page).press('Control+x');
  await expect(status(page)).toContainText('잘라내기 1개');
  await openProject(page, 'Beta'); await openProject(page, 'Alpha');
  await expect(status(page)).toContainText('잘라내기 1개');
  await openProject(page, 'Beta');
  await list(page).press('Escape');
  await expect(status(page)).toContainText('잘라내기를 취소했습니다');
  await list(page).press('Control+v');
  await expect(page.getByRole('alert')).toContainText('다시 잘라내세요');
  await expect(page.getByRole('alert')).not.toContainText('프로젝트를 바꾸');
  expect(await calls(page, 'prepare_transfer')).toHaveLength(0);
});

test('a copy Windows did not take pastes in another project instead of what Windows holds', async ({ page }) => {
  await start(page);
  await set(page, 'p4PublishError', 'io_error');
  await list(page).press('Control+c');
  await expect(status(page)).toContainText('앱 안에서만 Ctrl+V');
  await openProject(page, 'Beta');
  await list(page).press('Control+v');
  await expect.poll(() => calls(page, 'begin_copy_job')).toHaveLength(1);
  expect(await calls(page, 'capture_copy_clipboard')).toHaveLength(0);
});

test('a cut still being collected is kept when the project changes', async ({ page }) => {
  await start(page);
  await set(page, 'p4HoldCapture', true);
  await list(page).press('Control+x');
  await expect.poll(() => calls(page, 'capture_transfer')).toHaveLength(1);
  await openProject(page, 'Beta');
  await release(page);
  await expect(status(page)).toContainText('잘라내기 1개');
  expect(await calls(page, 'mark_cut_clipboard')).toHaveLength(1);
  await list(page).press('Control+v');
  await expect.poll(() => calls(page, 'execute_operation')).toHaveLength(1);
  expect(await calls(page, 'capture_copy_clipboard')).toHaveLength(0);
});

test('a copy still being collected is kept when the project changes', async ({ page }) => {
  await start(page);
  await set(page, 'p4HoldCopyCapture', true);
  await list(page).press('Control+c');
  await expect.poll(() => calls(page, 'seal_copy_capture')).toHaveLength(1);
  await openProject(page, 'Beta');
  await release(page);
  await expect(status(page)).toContainText('복사 1개');
  expect(await calls(page, 'publish_copy_capture')).toHaveLength(1);
});

test('a cut that the switch interrupts says so instead of disappearing', async ({ page }) => {
  await start(page);
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    bridge.invoke = async (command, args) => {
      const result = await previous(command, args);
      if (command === 'capture_transfer') throw { code: 'stale_request' };
      return result;
    };
    Reflect.set(window, 'p4HoldCapture', true);
  });
  await list(page).press('Control+x');
  await expect.poll(() => calls(page, 'capture_transfer')).toHaveLength(1);
  await openProject(page, 'Beta');
  await release(page);
  await expect(page.getByRole('alert')).toContainText('선택한 항목이 바뀌었습니다');
  expect(await calls(page, 'mark_cut_clipboard')).toHaveLength(0);
});

test('a cut that became a copy during a switch asks on paste, not in the project just opened', async ({ page }) => {
  await start(page, 1025);
  await list(page).press('Control+a');
  await expect(page.locator('[data-pane="0"] .selection-status')).toContainText('1,025');
  await set(page, 'p4HoldCopyCapture', true);
  await list(page).press('Control+x');
  await expect.poll(() => calls(page, 'seal_copy_capture')).toHaveLength(1);
  await openProject(page, 'Beta');
  await release(page);
  await expect(status(page)).toContainText('복사 1,025개');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await list(page).press('Control+v');
  const dialog = page.getByRole('dialog', { name: '파일 복사', exact: true });
  await expect(dialog.getByRole('alert')).toContainText('원본은 그대로 남습니다');
  await expect(dialog.getByRole('textbox', { name: '대상 폴더 절대 경로', exact: true })).toHaveValue('C:\\Beta\\files');
  expect(await calls(page, 'begin_copy_job')).toHaveLength(0);
});

/** `command` waits, then fails with `code` when the next project starts to load, before the project on screen changes. */
async function failWhileLoading(page: Page, command: string, code: string) {
  await page.evaluate(([held, code]) => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    let fail: ((reason: unknown) => void) | null = null;
    bridge.invoke = async (command, args) => {
      if (command === 'start_listing' && fail) {
        fail({ code }); fail = null;
        await new Promise(resolve => setTimeout(resolve, 100));
      }
      if (command === held) return new Promise((_, reject) => { fail = reject; Reflect.set(window, 'commandWaits', true); });
      return previous(command, args);
    };
  }, [command, code]);
}
async function switchWhileWaiting(page: Page) {
  await page.waitForFunction(() => Reflect.get(window, 'commandWaits') === true);
  const tab = page.getByRole('tablist', { name: '프로젝트', exact: true }).getByRole('tab', { name: 'Beta', exact: true });
  await tab.click(); await expect(tab).toHaveAttribute('aria-selected', 'true');
}
/** Drags the first item of panel 1 to panel 2, which copies it. */
async function dragToPanel2(page: Page) {
  const source = await list(page).getByRole('option').first().boundingBox();
  const target = await page.getByRole('listbox', { name: '패널 2 파일 목록', exact: true }).boundingBox();
  if (!source || !target) throw new Error('Visible drag endpoints required');
  await page.mouse.move(source.x + 30, source.y + source.height / 2);
  await page.mouse.down();
  await page.mouse.move(source.x + 60, source.y + source.height / 2, { steps: 3 });
  await page.mouse.move(target.x + 45, target.y + 45, { steps: 6 });
  await page.mouse.up();
}
async function showPanel2(page: Page) {
  await page.getByRole('button', { name: '2패널', exact: true }).click();
  const address = page.getByRole('textbox', { name: '패널 2 주소', exact: true });
  await address.fill('C:\\MoveTarget'); await address.press('Enter');
  await expect(page.getByRole('button', { name: '패널 2 새 폴더', exact: true })).toBeEnabled();
}

// The next project's listing takes the place of the one the items are collected from: `cancelled` when it
// interrupts a read, `stale_request` between two reads.
for (const code of ['stale_request', 'cancelled']) test(`a cut that fails with ${code} while the next project is still loading says so in that project`, async ({ page }) => {
  await start(page);
  await failWhileLoading(page, 'capture_transfer', code);
  await list(page).press('Control+x');
  await switchWhileWaiting(page);
  await expect(page.getByRole('alert').filter({ hasText: '다시 선택하세요' })).toBeVisible();
  // It is told once: the next switch clears it like any other message.
  await openProject(page, 'Alpha');
  await expect(page.getByRole('alert').filter({ hasText: '다시 선택하세요' })).toHaveCount(0);
});

test('a dragged copy that fails while the next project is still loading says so in that project', async ({ page }) => {
  await start(page); await showPanel2(page);
  await failWhileLoading(page, 'begin_copy_capture', 'cancelled');
  await dragToPanel2(page);
  await switchWhileWaiting(page);
  await expect(page.getByRole('alert').filter({ hasText: '다시 선택하세요' })).toBeVisible();
});

test('a pasted cut that cannot move says why when the next project is already loading', async ({ page }) => {
  await start(page);
  await list(page).press('Control+x');
  await expect(status(page)).toContainText('잘라내기 1개');
  await expect(page.getByRole('region', { name: '패널 1', exact: true }).getByRole('button', { name: '복사', exact: true })).toBeEnabled();
  await failWhileLoading(page, 'prepare_transfer', 'unsupported_provider');
  await list(page).press('Control+v');
  await switchWhileWaiting(page);
  // A question about the project before would be closed by the switch without a word.
  await expect(page.getByRole('alert').filter({ hasText: '이 저장소는 안전한 복사에 필요한' })).toBeVisible();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(status(page)).toContainText('잘라내기 1개');
});
