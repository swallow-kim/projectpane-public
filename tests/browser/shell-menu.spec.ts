import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { selectFirstRow } from './first-row-fixture';

const list = (page: Page) => page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
const calls = (page: Page, command: string) => page.evaluate(command => Reflect.get(window, 'p4Calls').filter((call: { command: string }) => call.command === command), command);

async function setup(page: Page, result: 'accepted' | 'cancelled' | 'failed' | `fault:${string}` = 'accepted', entries = 3) {
  await installOperations(page, entries);
  await page.addInitScript(result => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__');
    const previous = bridge.invoke;
    bridge.invoke = async (command: string, args: { action?: string }) => {
      const response = await previous(command, args);
      if (command === 'export_to_explorer' && args.action === 'context_menu') {
        await Reflect.get(window, 'shellMenuHold');
        if (result === 'failed') throw { code: 'io_error' };
        if (result.startsWith('fault:')) throw { code: result.slice('fault:'.length) };
        return result === 'accepted';
      }
      return response;
    };
  }, result);
  await page.goto('/');
  await selectFirstRow(page); await expect(page.getByRole('button', { name: '패널 1 이름 변경', exact: true })).toBeEnabled();
}

test('right click keeps the app menu; Shell integration is an explicit action with preserved multi-selection', async ({ page }) => {
  await setup(page);
  await list(page).getByRole('option').nth(1).click({ modifiers: ['Control'] });
  await list(page).getByRole('option').first().click({ button: 'right' });
  expect(await calls(page, 'export_to_explorer')).toHaveLength(0);
  await expect(page.getByRole('menuitem', { name: '이름 변경', exact: true })).toBeDisabled();
  const shell = page.getByRole('menuitem', { name: 'Windows 메뉴 보기', exact: true });
  await expect(shell).toHaveAttribute('title', /앱 작업 기록과 복구 기능은 적용되지 않습니다/);
  await shell.click();
  await expect(page.locator('.transfer-status')).toContainText('Windows 메뉴의 명령을 전달했습니다');
  expect((await calls(page, 'export_to_explorer'))[0].args).toMatchObject({ action: 'context_menu', selection: { entryIds: ['entry-0', 'entry-1'] } });
  expect(await calls(page, 'execute_operation')).toHaveLength(0);
});

test('Shell cancellation does not claim success, clear selection or replay the action', async ({ page }) => {
  await setup(page, 'cancelled');
  await list(page).getByRole('option').first().click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Windows 메뉴 보기', exact: true }).click();
  await expect(page.locator('.transfer-status')).toContainText('Windows 메뉴를 취소했습니다');
  await expect(list(page).getByRole('option').first()).toHaveAttribute('aria-selected', 'true');
  expect(await calls(page, 'export_to_explorer')).toHaveLength(1);
  expect(await calls(page, 'execute_operation')).toHaveLength(0);
});

test('a Shell error keeps the normal menu and explicit Explorer fallback available without retry', async ({ page }) => {
  await setup(page, 'failed');
  await list(page).getByRole('option').first().click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Windows 메뉴 보기', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('명령이 실행됐는지 확인');
  expect(await calls(page, 'export_to_explorer')).toHaveLength(1);
  await list(page).getByRole('option').first().click({ button: 'right' });
  await expect(page.getByRole('menuitem', { name: '열기', exact: true })).toBeEnabled();
  await page.getByRole('menuitem', { name: '탐색기에서 선택 항목 보기', exact: true }).click();
  await expect.poll(async () => calls(page, 'export_to_explorer')).toHaveLength(2);
  expect((await calls(page, 'export_to_explorer'))[1].args.action).toBe('reveal');
});

async function openWindowsMenu(page: Page) {
  await list(page).getByRole('option').first().click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Windows 메뉴 보기', exact: true }).click();
}

test('shell host exit shows the restart message, not the folder-listing text', async ({ page }) => {
  await page.addInitScript(() => {
    Reflect.set(window, 'shellMenuHold', new Promise<void>(resolve => Reflect.set(window, 'shellMenuRelease', resolve)));
  });
  await setup(page, 'fault:shell_host_exited');
  await openWindowsMenu(page);
  const preparing = page.getByText('Windows 메뉴 준비 중…', { exact: true });
  await expect(preparing).toBeVisible();
  await page.evaluate(() => Reflect.get(window, 'shellMenuRelease')());
  const alert = page.getByRole('alert');
  await expect(alert).toContainText('다시 열면 새로 시작합니다');
  await expect(alert).not.toContainText('명령이 실행됐는지 확인');
  await expect(alert).not.toContainText('폴더 조회 프로세스');
  await expect(preparing).toBeHidden();
});

test('an unresponsive extension closes the menu with its own message', async ({ page }) => {
  await setup(page, 'fault:shell_host_unresponsive');
  await openWindowsMenu(page);
  const alert = page.getByRole('alert');
  await expect(alert).toContainText('응답하지 않아 Windows 메뉴를 닫았습니다');
  await expect(alert).not.toContainText('명령이 실행됐는지 확인');
});

test('repeated host exits point to the app menu', async ({ page }) => {
  await setup(page, 'fault:shell_host_exits_repeatedly');
  await openWindowsMenu(page);
  const alert = page.getByRole('alert');
  await expect(alert).toContainText('앱 메뉴를 사용하세요');
  await expect(alert).not.toContainText('명령이 실행됐는지 확인');
});

test('an interrupted command still asks to check whether it ran', async ({ page }) => {
  await setup(page, 'fault:shell_command_interrupted');
  await openWindowsMenu(page);
  const alert = page.getByRole('alert');
  await expect(alert).toContainText('명령이 실행됐는지 확인');
  await expect(alert).toContainText('Windows 확장이 종료되었습니다');
});

const appMenu = (page: Page) => page.getByRole('menu', { name: '파일 작업 메뉴', exact: true });

test('shift right click opens the Windows menu directly', async ({ page }) => {
  await setup(page);
  await list(page).getByRole('option').first().click();
  await list(page).getByRole('option').first().click({ button: 'right', modifiers: ['Shift'] });
  await expect.poll(async () => calls(page, 'export_to_explorer')).toHaveLength(1);
  expect((await calls(page, 'export_to_explorer'))[0].args).toMatchObject({ action: 'context_menu', selection: { entryIds: ['entry-0'] } });
  await expect(appMenu(page)).toHaveCount(0);
});

test('shift right click on an unselected row sends that row', async ({ page }) => {
  await setup(page);
  await list(page).getByRole('option').first().click();
  await list(page).getByRole('option').nth(2).click({ button: 'right', modifiers: ['Shift'] });
  await expect.poll(async () => calls(page, 'export_to_explorer')).toHaveLength(1);
  expect((await calls(page, 'export_to_explorer'))[0].args).toMatchObject({ action: 'context_menu', selection: { entryIds: ['entry-2'] } });
  await expect(appMenu(page)).toHaveCount(0);
});

test('the preparing notice shows until the native call settles', async ({ page }) => {
  await page.addInitScript(() => {
    Reflect.set(window, 'shellMenuHold', new Promise<void>(resolve => Reflect.set(window, 'shellMenuRelease', resolve)));
  });
  await setup(page);
  await list(page).getByRole('option').first().click({ button: 'right', modifiers: ['Shift'] });
  const notice = page.getByText('Windows 메뉴 준비 중…', { exact: true });
  await expect(notice).toBeVisible();
  await page.evaluate(() => Reflect.get(window, 'shellMenuRelease')());
  await expect(notice).toBeHidden();
});

test('shift right click on empty space keeps the app menu', async ({ page }) => {
  await setup(page);
  const bounds = await list(page).boundingBox();
  if (!bounds) throw new Error('list has no bounds');
  await list(page).click({ button: 'right', modifiers: ['Shift'], position: { x: bounds.width / 2, y: bounds.height - 8 } });
  await expect(appMenu(page)).toBeVisible();
  expect(await calls(page, 'export_to_explorer')).toHaveLength(0);
});

test('shift right click falls back to the app menu when the action is unavailable', async ({ page }) => {
  await setup(page, 'accepted', 129);
  await list(page).getByRole('option').first().click();
  await list(page).press('Control+a');
  await expect(page.locator('.selection-status').first()).toContainText('129');
  await list(page).getByRole('option').first().click({ button: 'right', modifiers: ['Shift'] });
  await expect(appMenu(page)).toBeVisible();
  expect(await calls(page, 'export_to_explorer')).toHaveLength(0);
});

test('ctrl shift F10 opens the Windows menu', async ({ page }) => {
  await setup(page);
  await list(page).getByRole('option').first().click();
  await list(page).press('Control+Shift+F10');
  await expect.poll(async () => calls(page, 'export_to_explorer')).toHaveLength(1);
  expect((await calls(page, 'export_to_explorer'))[0].args).toMatchObject({ action: 'context_menu', selection: { entryIds: ['entry-0'] } });
  await expect(appMenu(page)).toHaveCount(0);
});
