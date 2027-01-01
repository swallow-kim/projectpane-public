import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';

const list = (page: Page) => page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
const status = (page: Page) => page.locator('.transfer-status');
const calls = (page: Page, command: string) => page.evaluate(command => (Reflect.get(window, 'p4Calls') as { command: string; args: unknown }[]).filter(call => call.command === command), command);
const set = (page: Page, name: string, value: unknown) => page.evaluate(([name, value]) => { Reflect.set(window, name as string, value); }, [name, value]);
test.beforeEach(async ({ page }) => {
  await installOperations(page); await page.goto('/');
  await expect(page.getByRole('button', { name: '패널 1 새 폴더', exact: true })).toBeEnabled();
  await list(page).getByRole('option').first().click();
  await list(page).press('Control+x');
  await expect(status(page)).toContainText('잘라내기 1개');
  const address = page.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.fill('C:\\Target'); await address.press('Enter');
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
});

test('pasting a cut moves at once and says where the result is', async ({ page }) => {
  await list(page).press('Control+v');
  await expect(status(page)).toContainText('이동 작업 1개 시작');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  expect((await calls(page, 'prepare_transfer'))[0]?.args).toMatchObject({ request: { destination: 'C:\\Target' } });
  expect(await calls(page, 'execute_operation')).toHaveLength(1);
  // The copy kept for a move that is not possible is not needed any more.
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'p4CopyCaptures').size)).toBe(0);
});

test('a taken name moves nothing, says so and keeps the cut', async ({ page }) => {
  await set(page, 'p4TransferError', 'destination_exists');
  await list(page).press('Control+v');
  await expect(page.getByRole('alert')).toContainText('같은 이름의 항목이 대상 폴더에 이미 있어 옮기지 않았습니다');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(status(page)).toContainText('잘라내기 1개');
  expect(await calls(page, 'execute_operation')).toHaveLength(0);
  await set(page, 'p4TransferError', null);
  await list(page).press('Control+v');
  await expect.poll(() => calls(page, 'execute_operation')).toHaveLength(1);
});

test('a second paste while the move starts does not move twice', async ({ page }) => {
  await set(page, 'p4HoldPrepare', true);
  await list(page).press('Control+v');
  await expect.poll(() => calls(page, 'prepare_transfer')).toHaveLength(1);
  await expect(status(page)).toContainText('이동 작업 시작');
  // Only a move on a server can have to wait, and be cancelled meanwhile.
  await expect(page.getByRole('button', { name: '항목 수집 취소', exact: true })).toHaveCount(0);
  await list(page).press('Control+v');
  await page.evaluate(() => Reflect.get(window, 'p4Release')());
  await expect.poll(() => calls(page, 'execute_operation')).toHaveLength(1);
  expect(await calls(page, 'prepare_transfer')).toHaveLength(1);
});

test('a refused start discards the prepared move and keeps the cut', async ({ page }) => {
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    let refused = false;
    bridge.invoke = async (command, args) => {
      if (command === 'execute_operation' && !refused) { refused = true; throw { code: 'busy' }; }
      return previous(command, args);
    };
  });
  await list(page).press('Control+v');
  await expect(page.getByRole('alert')).toContainText('다른 작업을 처리 중입니다');
  await expect.poll(() => calls(page, 'discard_operation')).toHaveLength(1);
  await expect(status(page)).toContainText('잘라내기 1개');
  await list(page).press('Control+v');
  await expect.poll(() => calls(page, 'execute_operation')).toHaveLength(1);
});

/** Drags the first item of pane 1 to pane 2, which shows C:\MoveTarget, with Shift held. */
async function shiftDrag(page: Page) {
  await page.getByRole('region', { name: '패널 2', exact: true }).locator('[role="tab"][data-source="real"]').click();
  const address = page.getByRole('textbox', { name: '패널 2 주소', exact: true });
  await address.fill('C:\\MoveTarget'); await address.press('Enter');
  await expect(page.getByRole('button', { name: '패널 2 새 폴더', exact: true })).toBeEnabled();
  const source = await list(page).getByRole('option').first().boundingBox();
  const target = await page.getByRole('listbox', { name: '패널 2 파일 목록', exact: true }).boundingBox();
  if (!source || !target) throw new Error('Visible drag endpoints required');
  await page.mouse.move(source.x + 30, source.y + source.height / 2);
  await page.mouse.down();
  await page.mouse.move(source.x + 60, source.y + source.height / 2, { steps: 3 });
  await page.keyboard.down('Shift');
  try { await page.mouse.move(target.x + 45, target.y + 45, { steps: 6 }); await page.mouse.up(); }
  finally { await page.keyboard.up('Shift'); await page.mouse.up(); }
}

const moveDialog = (page: Page) => page.getByRole('dialog', { name: '파일 이동', exact: true });
test('a Shift drag asks first and leaves an earlier cut as it is', async ({ page }) => {
  await shiftDrag(page);
  await expect(moveDialog(page).getByRole('button', { name: '실행', exact: true })).toBeFocused();
  expect(await calls(page, 'execute_operation')).toHaveLength(0);
  await page.keyboard.press('Enter');
  await expect.poll(() => calls(page, 'execute_operation')).toHaveLength(1);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(status(page)).toContainText('잘라내기 1개');
  await list(page).press('Control+v');
  await expect.poll(() => calls(page, 'execute_operation')).toHaveLength(2);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(status(page)).not.toContainText('잘라내기 1개');
});

test('Escape on a Shift drag moves nothing and keeps an earlier cut', async ({ page }) => {
  await shiftDrag(page);
  await expect(moveDialog(page).getByRole('button', { name: '실행', exact: true })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect.poll(() => calls(page, 'discard_operation')).toHaveLength(1);
  expect(await calls(page, 'execute_operation')).toHaveLength(0);
  await expect(status(page)).toContainText('잘라내기 1개');
});

test('an Enter held since before the check was done does not run the move', async ({ page }) => {
  await set(page, 'p4HoldPrepare', true);
  await shiftDrag(page);
  await expect(moveDialog(page)).toContainText('대상 확인 중');
  await page.keyboard.down('Enter');
  await page.evaluate(() => Reflect.get(window, 'p4Release')());
  await expect(moveDialog(page).getByRole('button', { name: '실행', exact: true })).toBeFocused();
  // Pressed again without a release is what the keyboard repeats.
  for (let repeat = 0; repeat < 3; repeat++) await page.keyboard.down('Enter');
  await page.waitForTimeout(200);
  expect(await calls(page, 'execute_operation')).toHaveLength(0);
  await page.keyboard.up('Enter');
  await page.keyboard.press('Enter');
  await expect.poll(() => calls(page, 'execute_operation')).toHaveLength(1);
});

test('a Shift drag onto a taken name moves nothing and says so', async ({ page }) => {
  await set(page, 'p4PrepareError', 'destination_exists');
  await shiftDrag(page);
  await expect(moveDialog(page).getByRole('alert')).toContainText('옮기지 않았습니다');
  await expect(moveDialog(page).getByRole('textbox', { name: '대상 폴더 절대 경로', exact: true })).toHaveValue('C:\\MoveTarget');
  expect(await calls(page, 'execute_operation')).toHaveLength(0);
});

test('a Shift drag that cannot move asks to copy instead', async ({ page }) => {
  await set(page, 'p4PrepareError', 'unsupported_provider');
  await shiftDrag(page);
  const dialog = page.getByRole('dialog', { name: '파일 복사', exact: true });
  await expect(dialog.getByRole('alert')).toContainText('원본은 그대로 남습니다');
  await expect(dialog.getByRole('textbox', { name: '대상 폴더 절대 경로', exact: true })).toHaveValue('C:\\MoveTarget');
  expect(await calls(page, 'begin_copy_job')).toHaveLength(0);
  await dialog.getByRole('button', { name: '복사', exact: true }).click();
  await expect.poll(() => calls(page, 'begin_copy_job')).toHaveLength(1);
  expect(await calls(page, 'execute_operation')).toHaveLength(0);
});

test('a new cut that fails does not leave the earlier one on screen, which cannot be moved any more', async ({ page }) => {
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    bridge.invoke = async (command, args) => {
      const result = await previous(command, args);
      if (command === 'capture_transfer') throw { code: 'stale_request' };
      return result;
    };
  });
  await list(page).getByRole('option').first().click();
  await list(page).press('Control+x');
  await expect(page.getByRole('alert')).toContainText('선택한 항목이 바뀌었습니다');
  await expect(status(page)).not.toContainText('잘라내기');
  await list(page).press('Control+v');
  await expect(page.getByRole('alert')).toContainText('다시 잘라내세요');
  expect(await calls(page, 'prepare_transfer')).toHaveLength(0);
});
