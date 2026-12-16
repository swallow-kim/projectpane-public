import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { selectFirstRow } from './first-row-fixture';
import { openMore } from './v2-ui-fixture';

type Call = { readonly identity?: unknown; readonly entryIds?: readonly string[]; readonly action?: string; readonly selection?: unknown };

const list = (page: Page) => page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
const fileMenu = (page: Page) => page.getByRole('menu', { name: '파일 작업 메뉴', exact: true });
const windowsMenu = (page: Page) => fileMenu(page).getByRole('menuitem', { name: 'Windows 메뉴 보기', exact: true });
// The arguments of each recorded call to `command`, in order.
const calls = (page: Page, command: string) => page.evaluate(command => (Reflect.get(window, 'p4Calls') as { command: string; args: Call }[])
  .filter(call => call.command === command).map(call => call.args), command);

async function setup(page: Page, prebuild?: boolean) {
  await installOperations(page, 3);
  if (prebuild !== undefined) await page.addInitScript(value => localStorage.setItem('projectpane.pref.shellMenuPrebuild', JSON.stringify(value)), prebuild);
  await page.goto('/');
  await expect(list(page).getByRole('option')).toHaveCount(3);
  await selectFirstRow(page); await expect(page.getByRole('button', { name: '패널 1 이름 변경', exact: true })).toBeEnabled();
}

const setting = (page: Page) => page.getByRole('dialog', { name: '설정', exact: true })
  .getByRole('checkbox', { name: '앱 메뉴를 열 때 Windows 메뉴를 미리 준비(우클릭마다 Windows 확장이 실행됩니다)', exact: true });

test('turned off in settings, opening the app menu prepares no Windows menu', async ({ page }) => {
  await setup(page);
  await openMore(page, 'settings');
  await setting(page).uncheck();
  await page.getByRole('dialog', { name: '설정', exact: true }).getByRole('button', { name: '닫기', exact: true }).click();
  await list(page).getByRole('option').nth(1).click({ button: 'right' });
  await windowsMenu(page).click();
  await expect.poll(() => calls(page, 'export_to_explorer')).toHaveLength(1);
  expect(await calls(page, 'prepare_shell_menu')).toEqual([]);
});

test('a choice to keep it off from before it was on by default stays', async ({ page }) => {
  await setup(page, false);
  await openMore(page, 'settings');
  await expect(setting(page)).not.toBeChecked();
});

test('by default, opening the app menu prepares the Windows menu once for the selection', async ({ page }) => {
  await setup(page);
  await openMore(page, 'settings');
  await expect(setting(page)).toBeChecked();
  const dialog = page.getByRole('dialog', { name: '설정', exact: true });
  await dialog.getByRole('button', { name: '닫기', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await list(page).getByRole('option').nth(1).click({ button: 'right' });
  await expect(fileMenu(page)).toBeVisible();
  await expect.poll(() => calls(page, 'prepare_shell_menu')).toHaveLength(1);
  const [prepared] = await calls(page, 'prepare_shell_menu');
  expect(prepared).toEqual({ identity: expect.objectContaining({ pane: 0 }), entryIds: ['entry-1'] });
  // The menu's Windows menu item then asks for the same listing and selection.
  await windowsMenu(page).click();
  await expect.poll(() => calls(page, 'export_to_explorer')).toHaveLength(1);
  expect((await calls(page, 'export_to_explorer'))[0]).toEqual({ action: 'context_menu', basePath: null, selection: { identity: prepared?.identity, entryIds: ['entry-1'] } });
  expect(await calls(page, 'prepare_shell_menu')).toHaveLength(1);
});

test('a Windows menu that could not be prepared shows nothing, and the Windows menu still opens', async ({ page }) => {
  await setup(page, true);
  await page.evaluate(() => Reflect.set(window, 'p4PrepareShellMenuError', 'invalid_path'));
  await list(page).getByRole('option').first().click({ button: 'right' });
  await expect.poll(() => calls(page, 'prepare_shell_menu')).toHaveLength(1);
  await windowsMenu(page).click();
  await expect(page.locator('.transfer-status')).toContainText('Windows 메뉴의 명령을 전달했습니다');
  await expect(page.getByRole('alert')).toHaveCount(0);
});

test('the empty-space menu and Shift+right-click prepare nothing', async ({ page }) => {
  await setup(page, true);
  // The empty space clears the selection: there is nothing to prepare.
  await list(page).dispatchEvent('contextmenu', { clientX: 200, clientY: 400 });
  await expect(fileMenu(page)).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(fileMenu(page)).toHaveCount(0);
  // Shift+right-click opens the Windows menu itself, without the app menu.
  await list(page).getByRole('option').first().click({ button: 'right', modifiers: ['Shift'] });
  await expect.poll(() => calls(page, 'export_to_explorer')).toHaveLength(1);
  expect(await calls(page, 'prepare_shell_menu')).toEqual([]);
});
