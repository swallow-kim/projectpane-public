import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { selectFirstRow } from './first-row-fixture';
import { openMore } from './v2-ui-fixture';

const ready = async (page: Page) => { await selectFirstRow(page); await expect(page.getByRole('button', { name: '패널 1 이름 변경', exact: true })).toBeEnabled(); };
test.beforeEach(async ({ page }) => { await installOperations(page, 3); await page.goto('/'); await ready(page); });

const list = (page: Page) => page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
const fileMenu = (page: Page) => page.getByRole('menu', { name: '파일 작업 메뉴', exact: true });
// The visible labels, without the shortcut hints.
const labels = (page: Page) => fileMenu(page).locator(':scope > [role="menuitem"]').evaluateAll(items => items.map(item => item.querySelector('span')?.textContent));
const calls = (page: Page, command: string) => page.evaluate(command => (Reflect.get(window, 'p3Calls') as { command: string; args: unknown }[]).filter(call => call.command === command).map(call => call.args), command);
const exports = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p4Calls') as { command: string; args: unknown }[]).filter(call => call.command === 'export_to_explorer').map(call => call.args));

// Registers `verbs` for every file, for folders and for the empty space, all turned on in the
// settings, and records the static verb commands. None is registered for one file type only.
// With `hold` the reply waits for `window.answerPrograms`.
async function registerStaticVerbs(page: Page, verbs: readonly { id: string; label: string }[], hold = false) {
  await page.addInitScript(({ verbs, hold }) => {
    Reflect.set(window, 'holdPrograms', hold);
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    const calls: { command: string; args: unknown }[] = [];
    Reflect.set(window, 'verbCalls', calls);
    const programs = [...new Set(verbs.map(verb => `verb:${verb.id.split('|')[1]!.toLowerCase()}`))].map(id => ({ id, name: id, items: true, space: true }));
    localStorage.setItem('projectpane.pref.menuPrograms', JSON.stringify(Object.fromEntries(programs.map(program => [program.id, { items: true, space: true }]))));
    bridge.invoke = async (command, args) => {
      if (command === 'installed_menu_programs') {
        if (Reflect.get(window, 'holdPrograms')) await new Promise(resolve => Reflect.set(window, 'answerPrograms', resolve));
        return { programs, commands: verbs.map(verb => ({ ...verb, program: `verb:${verb.id.split('|')[1]!.toLowerCase()}` })) };
      }
      if (command !== 'list_static_verbs' && command !== 'run_static_verb') return previous(command, args);
      calls.push({ command, args: structuredClone(args) });
      return command === 'run_static_verb' ? null : [];
    };
  }, { verbs, hold });
  await page.reload();
  await ready(page);
}
const verbCalls = (page: Page, command: string) => page.evaluate(command => (Reflect.get(window, 'verbCalls') as { command: string; args: unknown }[]).filter(call => call.command === command).map(call => call.args), command);

test('right-click an unselected row selects it before rename', async ({ page }) => {
  const rows = list(page).getByRole('option');
  await rows.nth(1).click({ button: 'right' });
  await expect(rows.nth(1)).toHaveAttribute('aria-selected', 'true');
  await expect(rows.first()).toHaveAttribute('aria-selected', 'false');
  await page.getByRole('menuitem', { name: '이름 변경', exact: true }).click();
  await expect(page.getByRole('textbox', { name: '새 이름', exact: true })).toHaveValue('파일-1.txt');
});
test('right-click a selected row preserves multi-selection for internal copy', async ({ page }) => {
  const rows = list(page).getByRole('option');
  await rows.nth(1).click({ modifiers: ['Control'] });
  await rows.first().click({ button: 'right' });
  await expect(rows.first()).toHaveAttribute('aria-selected', 'true');
  await expect(rows.nth(1)).toHaveAttribute('aria-selected', 'true');
  await expect(page.getByRole('menuitem', { name: '이름 변경', exact: true })).toBeDisabled();
  await expect(page.getByRole('menuitem', { name: '연결 프로그램…', exact: true })).toHaveCount(0);
  await page.getByRole('menuitem', { name: '복사', exact: true }).click();
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'p4Calls').filter((call: { command: string }) => call.command === 'append_copy_capture').at(-1)?.args.request.selection.entryIds)).toEqual(['entry-0', 'entry-1']);
  await expect(page.getByRole('menu')).toHaveCount(0);
});
test('keyboard menu supports navigation, escape and focus restoration', async ({ page }) => {
  await list(page).focus(); await page.keyboard.press('Shift+F10');
  await expect(page.getByRole('menu')).toBeVisible();
  await expect(page.getByRole('menuitem', { name: '열기', exact: true })).toBeFocused();
  // Paste stays enabled without an app record: it can paste from Windows.
  for (const name of ['연결 프로그램…', '탐색기에서 선택 항목 보기', 'Windows 메뉴 보기', '복사', '잘라내기', '붙여넣기', '절대경로 복사', '상대경로 복사 (현재 폴더 기준)', '복사...', '이동...', '이름 변경']) {
    await page.keyboard.press('ArrowDown');
    await expect(page.getByRole('menuitem', { name, exact: true })).toBeFocused();
  }
  await page.keyboard.press('Escape'); await expect(list(page)).toBeFocused(); await expect(page.getByRole('menu')).toHaveCount(0);
});
test('outside click dismisses menu without stealing the destination focus', async ({ page }) => {
  await list(page).getByRole('option').first().click({ button: 'right' });
  const address = page.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.click(); await expect(page.getByRole('menu')).toHaveCount(0); await expect(address).toBeFocused();
});

test('the file menu shows its five groups in order with four separators', async ({ page }) => {
  await list(page).getByRole('option').first().click({ button: 'right' });
  await expect(fileMenu(page).getByRole('separator')).toHaveCount(4);
  expect(await labels(page)).toEqual(['열기', '연결 프로그램…', '탐색기에서 선택 항목 보기', 'Windows 메뉴 보기',
    '복사', '잘라내기', '붙여넣기', '절대경로 복사', '상대경로 복사 (현재 폴더 기준)',
    '복사...', '이동...', '이름 변경', '휴지통으로 이동', '영구 삭제', '압축하기…', '새 폴더', '새 파일', 'Windows 속성', '새로 고침']);
  // Not an executable: no "Run as administrator".
  await expect(page.getByRole('menuitem', { name: '관리자 권한으로 실행', exact: true })).toHaveCount(0);
});

test('the menu offers one copy, cut and paste', async ({ page }) => {
  await list(page).getByRole('option').first().click({ button: 'right' });
  await expect(fileMenu(page)).toBeVisible();
  for (const name of ['복사', '잘라내기', '붙여넣기']) await expect(fileMenu(page).getByRole('menuitem', { name, exact: true })).toBeEnabled();
  for (const name of ['복사 담기', '앱에 붙여넣기', 'Windows에 복사', 'Windows에서 붙여넣기']) await expect(fileMenu(page).getByRole('menuitem', { name, exact: true })).toHaveCount(0);
  const shortcuts = await fileMenu(page).locator(':scope > [role="menuitem"]').evaluateAll(items => Object.fromEntries(items.map(item => [item.querySelector('span')?.textContent, item.querySelector('kbd')?.textContent ?? null])));
  expect([shortcuts['복사'], shortcuts['잘라내기'], shortcuts['붙여넣기'], shortcuts['절대경로 복사']]).toEqual(['Ctrl+C', 'Ctrl+X', 'Ctrl+V', 'Ctrl+Shift+C']);
});

// Playwright's own dispatchEvent leaves the coordinates of a contextmenu event out.
const rightClickSpace = (page: Page, x: number, y: number) => list(page).evaluate((element, at) => { element.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: at.x, clientY: at.y })); }, { x, y });
const openEmptySpace = async (page: Page) => { await rightClickSpace(page, 200, 400); await expect(fileMenu(page)).toBeVisible(); };

test('the empty-space menu opens the folder and keeps paste, new folder and refresh', async ({ page }) => {
  await list(page).getByRole('option').first().click();
  await openEmptySpace(page);
  expect(await labels(page)).toEqual(['탐색기에서 해당 폴더 열기', 'Windows 메뉴 보기', '붙여넣기', '새 폴더', '새 파일', '새로 고침']);
  await expect(fileMenu(page).getByRole('separator')).toHaveCount(3);
  await expect(list(page).getByRole('option', { selected: true })).toHaveCount(0);
});

test('right-clicking the bottom row opens the empty-space menu', async ({ page }) => {
  const rows = list(page).getByRole('option');
  await openEmptySpace(page);
  const emptySpace = await labels(page);
  await page.keyboard.press('Escape');
  await rows.nth(1).click();
  await expect(rows.nth(1)).toHaveAttribute('aria-selected', 'true');
  await page.locator('[data-pane="0"] > footer').getByRole('status').first().click({ button: 'right' });
  await expect(fileMenu(page)).toBeVisible();
  expect(await labels(page)).toEqual(emptySpace);
  await expect(list(page).getByRole('option', { selected: true })).toHaveCount(0);
});

test('a disabled button of the bottom row opens the empty-space menu too', async ({ page }) => {
  await openEmptySpace(page);
  await page.keyboard.press('Escape');
  const rename = page.getByRole('button', { name: '패널 1 이름 변경', exact: true });
  await expect(rename).toBeDisabled();
  const box = (await rename.boundingBox())!;
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2, { button: 'right' });
  await expect(fileMenu(page)).toBeVisible();
});

test('a list that was not scrolled stays at the top when its pane gets shorter', async ({ page }) => {
  await installOperations(page, 20);
  await page.goto('/');
  await ready(page);
  await expect(list(page).getByRole('option').first()).toHaveAttribute('aria-setsize', '20');
  // Both heights hold the 20 rows of 26 px, but not the two empty rows below them.
  for (const height of [560, 530]) {
    await list(page).evaluate((element, height) => { element.style.flex = `0 0 ${height}px`; }, height);
    await expect(list(page)).toHaveJSProperty('clientHeight', height);
    await page.waitForTimeout(100);
    await expect(list(page)).toHaveJSProperty('scrollTop', 0);
  }
});

// Answers the folder commands, or fails them with `fault`, and records them.
const folderCommands = (page: Page, fault?: string, powershell7 = false) => page.evaluate(({ fault, powershell7 }) => {
  const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
  const previous = bridge.invoke;
  const calls: { command: string; args: unknown }[] = [];
  Reflect.set(window, 'verbCalls', calls);
  bridge.invoke = async (command, args) => {
    if (command === 'installed_menu_programs') return { programs: [...(powershell7 ? [{ id: 'powershell7', name: 'PowerShell 7', items: false, space: true }] : []), { id: 'powershell', name: 'Windows PowerShell', items: false, space: true }], commands: [] };
    if (command === 'list_static_verbs') return [];
    if (command !== 'open_folder_in' && command !== 'show_folder_menu') return previous(command, args);
    calls.push({ command, args: structuredClone(args) });
    if (fault) throw { code: fault };
    return command === 'show_folder_menu' ? true : null;
  };
}, { fault, powershell7 });

test('the empty-space menu opens the current folder in Explorer and PowerShell', async ({ page }) => {
  await folderCommands(page);
  for (const name of ['탐색기에서 해당 폴더 열기', 'Windows PowerShell 열기']) {
    await openEmptySpace(page);
    await fileMenu(page).getByRole('menuitem', { name, exact: true }).click();
    await expect(fileMenu(page)).toHaveCount(0);
  }
  await expect.poll(() => verbCalls(page, 'open_folder_in')).toHaveLength(2);
  expect(await verbCalls(page, 'open_folder_in')).toEqual([
    { identity: expect.objectContaining({ pane: 0 }), program: 'explorer' },
    { identity: expect.objectContaining({ pane: 0 }), program: 'powershell' },
  ]);
  await expect(page.getByRole('alert')).toHaveCount(0);
});

test('the empty-space menu offers PowerShell 7 instead of Windows PowerShell where it is installed', async ({ page }) => {
  await folderCommands(page, undefined, true);
  await openEmptySpace(page);
  const pwsh = fileMenu(page).getByRole('menuitem', { name: 'PowerShell 7 열기', exact: true });
  await expect(pwsh).toBeVisible();
  expect((await labels(page)).slice(0, 3)).toEqual(['탐색기에서 해당 폴더 열기', 'PowerShell 7 열기', 'Windows 메뉴 보기']);
  await page.waitForTimeout(500);
  await pwsh.click();
  await expect.poll(() => verbCalls(page, 'open_folder_in')).toEqual([{ identity: expect.objectContaining({ pane: 0 }), program: 'powershell7' }]);
});

test('a folder that does not open says so', async ({ page }) => {
  await folderCommands(page, 'access_denied');
  await openEmptySpace(page);
  await fileMenu(page).getByRole('menuitem', { name: 'Windows PowerShell 열기', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('이 폴더를 열 권한이 없거나');
});

test('the empty-space menu asks for the Windows menu of the folder, not of a selection', async ({ page }) => {
  await folderCommands(page);
  await openEmptySpace(page);
  await fileMenu(page).getByRole('menuitem', { name: 'Windows 메뉴 보기', exact: true }).click();
  await expect(page.locator('.transfer-status')).toContainText('Windows 메뉴의 명령을 전달했습니다');
  expect(await verbCalls(page, 'show_folder_menu')).toEqual([{ identity: expect.objectContaining({ pane: 0 }) }]);
  expect(await exports(page)).toHaveLength(0);
});

test('open with asks Windows for the open-with verb of the file', async ({ page }) => {
  await list(page).getByRole('option').nth(1).click({ button: 'right' });
  await page.getByRole('menuitem', { name: '연결 프로그램…', exact: true }).click();
  await expect.poll(() => calls(page, 'activate_entry')).toHaveLength(1);
  expect((await calls(page, 'activate_entry'))[0]).toMatchObject({ entryId: 'entry-1', verb: 'open_with' });
});

test('the menu lists the commands Windows registers for every file, without a submenu', async ({ page }) => {
  await registerStaticVerbs(page, [{ id: 'file|code', label: 'Code로 열기' }, { id: 'file|scan', label: '검사' }, { id: 'folder|scan', label: '폴더 검사' }]);
  await list(page).getByRole('option').first().click({ button: 'right' });
  const code = fileMenu(page).getByRole('menuitem', { name: 'Code로 열기', exact: true });
  await expect(code).toHaveAttribute('title', /Windows에 등록된 명령입니다\. 앱 작업 기록과 복구 기능은 적용되지 않습니다\./);
  expect((await labels(page)).slice(0, 7)).toEqual(['열기', '연결 프로그램…', '탐색기에서 선택 항목 보기', 'Windows 메뉴 보기', 'Code로 열기', '검사', '복사']);
  await expect(fileMenu(page).getByRole('separator')).toHaveCount(5);
  await expect(fileMenu(page).getByRole('menuitem', { name: '열기', exact: true })).toBeFocused();
  await code.click();
  await expect(page.getByRole('menu')).toHaveCount(0);
  await expect.poll(() => verbCalls(page, 'run_static_verb')).toHaveLength(1);
  expect((await verbCalls(page, 'run_static_verb'))[0]).toMatchObject({ entryId: 'entry-0', verbId: 'file|code' });
  // They were read with the installed programs: a menu does not ask for them.
  expect(await verbCalls(page, 'list_static_verbs')).toEqual([]);
});

test('the empty-space menu lists the folder background commands', async ({ page }) => {
  await registerStaticVerbs(page, [{ id: 'background|terminal', label: '터미널에서 열기' }]);
  await openEmptySpace(page);
  const terminal = fileMenu(page).getByRole('menuitem', { name: '터미널에서 열기', exact: true });
  await expect(terminal).toBeVisible();
  expect(await labels(page)).toEqual(['탐색기에서 해당 폴더 열기', 'Windows 메뉴 보기', '터미널에서 열기', '붙여넣기', '새 폴더', '새 파일', '새로 고침']);
  await terminal.click();
  await expect.poll(() => verbCalls(page, 'run_static_verb')).toHaveLength(1);
  expect((await verbCalls(page, 'run_static_verb'))[0]).toMatchObject({ entryId: null, verbId: 'background|terminal' });
});

test('a click aimed before late commands moved the items runs nothing', async ({ page }) => {
  // Only a menu opened before the installed programs were read gets them late.
  await registerStaticVerbs(page, [{ id: 'background|terminal', label: '터미널에서 열기' }], true);
  await openEmptySpace(page);
  const terminal = fileMenu(page).getByRole('menuitem', { name: '터미널에서 열기', exact: true });
  const paste = await fileMenu(page).getByRole('menuitem', { name: '붙여넣기', exact: true }).boundingBox();
  if (!paste) throw new Error('paste has no bounds');
  await page.waitForTimeout(300);
  await expect(terminal).toHaveCount(0);
  await page.mouse.move(paste.x + paste.width / 2, paste.y + paste.height / 2);
  await page.evaluate(() => Reflect.get(window, 'answerPrograms')());
  await terminal.waitFor();
  await page.mouse.click(paste.x + paste.width / 2, paste.y + paste.height / 2);
  await expect(fileMenu(page)).toBeVisible();
  expect(await verbCalls(page, 'run_static_verb')).toHaveLength(0);
  await page.waitForTimeout(500);
  await terminal.click();
  await expect.poll(() => verbCalls(page, 'run_static_verb')).toHaveLength(1);
});

test('commands that arrive after the menu opened at the bottom stay inside the window', async ({ page }) => {
  await registerStaticVerbs(page, Array.from({ length: 16 }, (_, index) => ({ id: `background|v${index}`, label: `${'긴 이름 '.repeat(index === 0 ? 40 : 1)}${index}` })), true);
  const size = page.viewportSize();
  if (!size) throw new Error('no viewport');
  await rightClickSpace(page, size.width - 20, size.height - 20);
  await expect(fileMenu(page).getByRole('menuitem')).toHaveCount(6);
  await page.evaluate(() => Reflect.get(window, 'answerPrograms')());
  await expect(fileMenu(page).getByRole('menuitem')).toHaveCount(22);
  const bounds = await fileMenu(page).boundingBox();
  if (!bounds) throw new Error('menu has no bounds');
  expect(bounds.y).toBeGreaterThanOrEqual(0);
  expect(bounds.y + bounds.height).toBeLessThanOrEqual(size.height);
  expect(bounds.x + bounds.width).toBeLessThanOrEqual(size.width);
});

test('settings make a plain right-click open the Windows menu without a reload', async ({ page }) => {
  await openMore(page, 'settings');
  const dialog = page.getByRole('dialog', { name: '설정', exact: true });
  await expect(dialog.getByRole('radio', { name: 'ProjectPane', exact: true })).toBeChecked();
  await dialog.getByRole('radio', { name: 'Windows', exact: true }).check();
  await dialog.getByRole('button', { name: '닫기', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await list(page).getByRole('option').nth(1).click({ button: 'right' });
  await expect.poll(() => exports(page)).toHaveLength(1);
  expect((await exports(page))[0]).toMatchObject({ action: 'context_menu', selection: { entryIds: ['entry-1'] } });
  await expect(fileMenu(page)).toHaveCount(0);
  // Shift+right-click now opens the app menu.
  await list(page).getByRole('option').nth(2).click({ button: 'right', modifiers: ['Shift'] });
  await expect(fileMenu(page)).toBeVisible();
  expect(await exports(page)).toHaveLength(1);
});

// Answers installed_menu_programs with `programs`, or fails it while `window.programsFail` is set,
// registers Git Bash for the empty space, and records the commands that open a program; they fail with `window.openFault`.
async function installPrograms(page: Page, programs: readonly { id: string; name: string; items: boolean; space: boolean }[]) {
  await page.addInitScript(programs => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    Reflect.set(window, 'programReads', 0);
    const calls: { command: string; args: unknown }[] = [];
    Reflect.set(window, 'verbCalls', calls);
    bridge.invoke = async (command, args) => {
      if (command === 'list_static_verbs') return [];
      if (command === 'open_folder_in' || command === 'open_items_in') {
        calls.push({ command, args: structuredClone(args) });
        if (Reflect.get(window, 'openFault')) throw { code: Reflect.get(window, 'openFault') };
        return null;
      }
      if (command !== 'installed_menu_programs') return previous(command, args);
      Reflect.set(window, 'programReads', (Reflect.get(window, 'programReads') as number) + 1);
      if (Reflect.get(window, 'programsFail')) throw { code: 'io_error' };
      return { programs, commands: [{ id: 'background|git_shell', label: 'Open Git Bash here', program: 'verb:git_shell' }] };
    };
  }, programs);
  await page.reload();
  await ready(page);
}
const PROGRAMS = [
  { id: 'powershell7', name: 'PowerShell 7', items: false, space: true },
  { id: 'powershell', name: 'Windows PowerShell', items: false, space: true },
  { id: 'vscode', name: 'VS Code', items: true, space: true },
  { id: 'visual_studio', name: 'Visual Studio', items: true, space: true },
  { id: 'verb:git_shell', name: 'Open Git Bash here', items: true, space: true },
  { id: 'verb-type', name: 'Commands for one file type', items: true, space: false },
];

test('settings list the installed programs and keep a choice', async ({ page }) => {
  await installPrograms(page, PROGRAMS);
  const dialog = page.getByRole('dialog', { name: '설정', exact: true });
  const table = dialog.getByRole('table', { name: '우클릭 메뉴에 표시할 프로그램', exact: true });
  const box = (name: string) => table.getByRole('checkbox', { name, exact: true });
  await openMore(page, 'settings');
  await expect(table.getByRole('rowheader')).toHaveText(['PowerShell 7', 'Windows PowerShell', 'VS Code', 'Visual Studio', 'Open Git Bash here', '파일 형식별 명령']);
  await expect(table.getByRole('checkbox')).toHaveCount(9);
  for (const name of ['PowerShell 7, 빈 공간', 'VS Code, 빈 공간', 'VS Code, 파일·폴더', 'Visual Studio, 빈 공간', 'Visual Studio, 파일·폴더']) await expect(box(name)).toBeChecked();
  for (const name of ['Windows PowerShell, 빈 공간', 'Open Git Bash here, 빈 공간', 'Open Git Bash here, 파일·폴더', '파일 형식별 명령, 파일·폴더']) await expect(box(name)).not.toBeChecked();
  await box('VS Code, 파일·폴더').uncheck();
  await box('Open Git Bash here, 빈 공간').check();
  await page.reload();
  await ready(page);
  await openMore(page, 'settings');
  await expect(box('VS Code, 파일·폴더')).not.toBeChecked();
  await expect(box('VS Code, 빈 공간')).toBeChecked();
  await expect(box('Open Git Bash here, 빈 공간')).toBeChecked();
  await expect(box('Open Git Bash here, 파일·폴더')).not.toBeChecked();
});

test('the menus open the folder and the selection in the installed programs', async ({ page }) => {
  await installPrograms(page, PROGRAMS);
  await openEmptySpace(page);
  const vscode = fileMenu(page).getByRole('menuitem', { name: 'VS Code로 열기', exact: true });
  await vscode.waitFor();
  expect(await labels(page)).toEqual(['탐색기에서 해당 폴더 열기', 'PowerShell 7 열기', 'VS Code로 열기', 'Visual Studio로 열기', 'Windows 메뉴 보기', '붙여넣기', '새 폴더', '새 파일', '새로 고침']);
  await page.waitForTimeout(500);
  await vscode.click();
  await expect.poll(() => verbCalls(page, 'open_folder_in')).toEqual([{ identity: expect.objectContaining({ pane: 0 }), program: 'vscode' }]);
  const rows = list(page).getByRole('option');
  await rows.first().click();
  await rows.nth(1).click({ modifiers: ['Control'] });
  await rows.first().click({ button: 'right' });
  await vscode.click();
  await expect.poll(() => verbCalls(page, 'open_items_in')).toEqual([{ identity: expect.objectContaining({ pane: 0 }), entryIds: ['entry-0', 'entry-1'], program: 'vscode' }]);
  expect(await page.evaluate(() => Reflect.get(window, 'programReads'))).toBe(1);
  await expect(page.getByRole('alert')).toHaveCount(0);
});

test('a registered command joins the menu once it is turned on in the settings', async ({ page }) => {
  await installPrograms(page, PROGRAMS);
  const gitBash = fileMenu(page).getByRole('menuitem', { name: 'Open Git Bash here', exact: true });
  await openEmptySpace(page);
  await fileMenu(page).getByRole('menuitem', { name: 'VS Code로 열기', exact: true }).waitFor();
  await expect(gitBash).toHaveCount(0);
  await page.keyboard.press('Escape');
  await openMore(page, 'settings');
  const dialog = page.getByRole('dialog', { name: '설정', exact: true });
  await dialog.getByRole('checkbox', { name: 'Open Git Bash here, 빈 공간', exact: true }).check();
  await dialog.getByRole('checkbox', { name: 'VS Code, 빈 공간', exact: true }).uncheck();
  await dialog.getByRole('button', { name: '닫기', exact: true }).click();
  await openEmptySpace(page);
  await expect(gitBash).toBeVisible();
  await expect(fileMenu(page).getByRole('menuitem', { name: 'VS Code로 열기', exact: true })).toHaveCount(0);
});

test('a command registered while the app runs joins the menu after the settings were opened', async ({ page }) => {
  await installPrograms(page, PROGRAMS.filter(program => program.id !== 'verb:git_shell'));
  await page.evaluate(git => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    bridge.invoke = async (command, args) => {
      const answer = await previous(command, args);
      if (command !== 'installed_menu_programs' || !Reflect.get(window, 'gitInstalled')) return answer;
      const { programs, commands } = answer as { programs: unknown[]; commands: unknown[] };
      return { programs: [...programs, git], commands };
    };
  }, PROGRAMS.find(program => program.id === 'verb:git_shell')!);
  await openEmptySpace(page);
  await fileMenu(page).getByRole('menuitem', { name: 'VS Code로 열기', exact: true }).waitFor();
  await page.keyboard.press('Escape');
  await page.evaluate(() => Reflect.set(window, 'gitInstalled', true));
  await openMore(page, 'settings');
  const dialog = page.getByRole('dialog', { name: '설정', exact: true });
  await dialog.getByRole('checkbox', { name: 'Open Git Bash here, 빈 공간', exact: true }).check();
  await dialog.getByRole('button', { name: '닫기', exact: true }).click();
  await openEmptySpace(page);
  await expect(fileMenu(page).getByRole('menuitem', { name: 'Open Git Bash here', exact: true })).toBeVisible();
});

test('the first menu has its programs and commands from the start', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('projectpane.pref.menuPrograms', JSON.stringify({ 'verb:git_shell': { space: true } })));
  await installPrograms(page, PROGRAMS);
  // Read once the app is up, before anyone opens a menu.
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'programReads'))).toBe(1);
  await openEmptySpace(page);
  const first = await labels(page);
  expect(first).toEqual(expect.arrayContaining(['PowerShell 7 열기', 'VS Code로 열기', 'Open Git Bash here']));
  await page.waitForTimeout(300);
  expect(await labels(page)).toEqual(first);
  expect(await page.evaluate(() => Reflect.get(window, 'programReads'))).toBe(1);
});

test('Visual Studio refusing several folders says why', async ({ page }) => {
  await installPrograms(page, PROGRAMS);
  await page.evaluate(() => Reflect.set(window, 'openFault', 'invalid_request'));
  await list(page).getByRole('option').first().click({ button: 'right' });
  await fileMenu(page).getByRole('menuitem', { name: 'Visual Studio로 열기', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('Visual Studio는 폴더를 하나씩만 열 수 있습니다.');
});

test('a program that is gone says so and the programs are read again', async ({ page }) => {
  await installPrograms(page, PROGRAMS);
  await page.evaluate(() => Reflect.set(window, 'openFault', 'not_found'));
  const vscode = fileMenu(page).getByRole('menuitem', { name: 'VS Code로 열기', exact: true });
  await list(page).getByRole('option').first().click({ button: 'right' });
  await vscode.click();
  await expect(page.getByRole('alert')).toContainText('항목이나 실행할 프로그램을 찾을 수 없습니다.');
  await list(page).getByRole('option').first().click({ button: 'right' });
  await expect(vscode).toBeVisible();
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'programReads'))).toBe(2);
  await page.waitForTimeout(500);
  await page.keyboard.press('Escape');
  await openEmptySpace(page);
  await vscode.click();
  await expect(page.getByRole('alert')).toContainText('폴더나 실행할 프로그램을 찾을 수 없습니다.');
  await openEmptySpace(page);
  await expect(vscode).toBeVisible();
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'programReads'))).toBe(3);
});

type ExtensionItem = { readonly label: string; readonly command: number | null; readonly disabled: boolean; readonly children: readonly ExtensionItem[] };
const command = (label: string, number: number, disabled = false): ExtensionItem => ({ label, command: number, disabled, children: [] });
const submenu = (label: string, children: readonly ExtensionItem[]): ExtensionItem => ({ label, command: null, disabled: false, children });
const ZIP = { program: 'ext:alzip', class: '{4EB37360-49E8-11D3-95B5-004033382980}' };
const SPACE = 'space';
// Installs ALZip, turned on for both menus unless `on` is false, and answers list_extension_items
// with the items of the first entry id (or `space`). A listing waits while `window.holdExtensions`
// is set and leaves its release in `window.heldExtensions`; `window.extensionFaults` holds the codes
// the next calls fail with.
async function installExtension(page: Page, items: Record<string, readonly ExtensionItem[]>, on = true) {
  await page.addInitScript(({ items, on, zip }) => {
    if (on && !localStorage.getItem('projectpane.pref.menuPrograms')) localStorage.setItem('projectpane.pref.menuPrograms', JSON.stringify({ [zip.program]: { items: true, space: true } }));
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    const held: (() => void)[] = [];
    const faults: string[] = [];
    Reflect.set(window, 'heldExtensions', held);
    Reflect.set(window, 'extensionFaults', faults);
    bridge.invoke = async (command, args) => {
      if (command !== 'list_extension_items' && command !== 'run_extension_item') return previous(command, args);
      (Reflect.get(window, 'verbCalls') as unknown[]).push({ command, args: structuredClone(args) });
      if (command === 'list_extension_items' && Reflect.get(window, 'holdExtensions')) await new Promise<void>(resolve => held.push(resolve));
      const fault = faults.shift();
      if (fault) throw { code: fault };
      if (command === 'run_extension_item') return true;
      const found = items[(args as { entryIds: string[] }).entryIds[0] ?? 'space'] ?? [];
      return found.length ? [{ ...zip, items: found }] : [];
    };
  }, { items, on, zip: ZIP });
  await installPrograms(page, [...PROGRAMS, { id: ZIP.program, name: 'ALZip', items: true, space: true }]);
}
const menuNamed = (page: Page, name: string) => page.getByRole('menu', { name, exact: true });
const itemNamed = (page: Page, name: string) => page.getByRole('menuitem', { name, exact: true });
const MORE = '프로그램 더 보기';
const openMorePrograms = async (page: Page) => { await itemNamed(page, MORE).click(); await expect(menuNamed(page, MORE)).toBeVisible(); };

test('the menu keeps its length while the programs answer', async ({ page }) => {
  await installExtension(page, { 'entry-0': [command('알집으로 압축', 1), command('알집으로 풀기', 2)] });
  await page.evaluate(() => Reflect.set(window, 'holdExtensions', true));
  await list(page).getByRole('option').first().click({ button: 'right' });
  await expect.poll(() => verbCalls(page, 'list_extension_items')).toHaveLength(1);
  const [before, items] = [await fileMenu(page).boundingBox(), await labels(page)];
  expect(items.filter(label => label === MORE)).toHaveLength(1);
  // The submenu opens at once and has the keyboard while it waits.
  await openMorePrograms(page);
  await expect(menuNamed(page, MORE).getByRole('menuitem')).toHaveText(['불러오는 중…']);
  await expect(menuNamed(page, MORE)).toBeFocused();
  await page.evaluate(() => (Reflect.get(window, 'heldExtensions') as (() => void)[])[0]!());
  await expect(menuNamed(page, MORE).getByRole('menuitem')).toHaveText(['알집으로 압축', '알집으로 풀기']);
  await expect(itemNamed(page, '알집으로 압축')).toBeFocused();
  expect([await fileMenu(page).boundingBox(), await labels(page)]).toEqual([before, items]);
  await page.keyboard.press('ArrowLeft');
  await expect(menuNamed(page, MORE)).toHaveCount(0);
  await expect(itemNamed(page, MORE)).toBeFocused();
});

test('the submenu draws a line between two programs', async ({ page }) => {
  await installExtension(page, { 'entry-0': [command('알집으로 압축', 1), command('알집으로 풀기', 2)] });
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    bridge.invoke = async (command, args) => command !== 'list_extension_items' ? previous(command, args)
      : [{ program: 'ext:alpdf', class: '{4EB37360-49E8-11D3-95B5-004033382981}', items: [{ label: '알PDF로 편집', command: 1, disabled: false, children: [] }] }, ...await previous(command, args) as unknown[]];
  });
  await list(page).getByRole('option').first().click({ button: 'right' });
  await openMorePrograms(page);
  await expect(menuNamed(page, MORE).getByRole('menuitem')).toHaveText(['알PDF로 편집', '알집으로 압축', '알집으로 풀기']);
  expect(await menuNamed(page, MORE).locator(':scope > *').evaluateAll(parts => parts.map(part => part.getAttribute('role')))).toEqual(['menuitem', 'separator', 'menuitem', 'menuitem']);
});

test('Escape closes a submenu that still waits', async ({ page }) => {
  await installExtension(page, { 'entry-0': [command('알집으로 압축', 1)] });
  await page.evaluate(() => Reflect.set(window, 'holdExtensions', true));
  await list(page).getByRole('option').first().click({ button: 'right' });
  await itemNamed(page, MORE).focus();
  await page.keyboard.press('ArrowRight');
  await expect(menuNamed(page, MORE)).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(menuNamed(page, MORE)).toHaveCount(0);
  await expect(itemNamed(page, MORE)).toBeFocused();
});

test('a program without items for the selection, or that fails, says so in the submenu', async ({ page }) => {
  await installExtension(page, { 'entry-1': [command('알집으로 압축', 1)] });
  await list(page).getByRole('option').first().click({ button: 'right' });
  await openMorePrograms(page);
  await expect(menuNamed(page, MORE).getByRole('menuitem')).toHaveText(['표시할 항목이 없습니다']);
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await expect(page.getByRole('menu')).toHaveCount(0);
  await page.evaluate(() => (Reflect.get(window, 'extensionFaults') as string[]).push('io_error'));
  await list(page).getByRole('option').nth(1).click({ button: 'right' });
  await openMorePrograms(page);
  await expect(menuNamed(page, MORE).getByRole('menuitem')).toHaveText(['항목을 불러오지 못했습니다']);
});

test('a link has nothing in the submenu, which keeps the keyboard', async ({ page }) => {
  await installExtension(page, { 'entry-0': [command('알집으로 압축', 1)] });
  await page.evaluate(() => (Reflect.get(window, 'extensionFaults') as string[]).push('invalid_path'));
  await list(page).getByRole('option').first().click({ button: 'right' });
  await openMorePrograms(page);
  await expect(menuNamed(page, MORE).getByRole('menuitem')).toHaveText(['표시할 항목이 없습니다']);
  await expect(menuNamed(page, MORE)).toBeFocused();
});

test('the commands for one file type are in the submenu and asked for once per type', async ({ page }) => {
  await installExtension(page, {}, false);
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    bridge.invoke = async (command, args) => {
      if (command === 'run_static_verb' || command === 'list_static_verbs') (Reflect.get(window, 'verbCalls') as unknown[]).push({ command, args: structuredClone(args) });
      if (command === 'run_static_verb') return null;
      return command === 'list_static_verbs' ? [{ id: 'file|convert', label: '변환', program: 'verb-type' }, { id: 'file|scan', label: '검사', program: 'verb:scan' }] : previous(command, args);
    };
  });
  await openMore(page, 'settings');
  const dialog = page.getByRole('dialog', { name: '설정', exact: true });
  await dialog.getByRole('checkbox', { name: '파일 형식별 명령, 파일·폴더', exact: true }).check();
  await dialog.getByRole('button', { name: '닫기', exact: true }).click();
  await list(page).getByRole('option').first().click({ button: 'right' });
  await openMorePrograms(page);
  // The command every file has belongs to a program of its own, which is off.
  await expect(menuNamed(page, MORE).getByRole('menuitem')).toHaveText(['변환']);
  await page.waitForTimeout(450);
  await itemNamed(page, '변환').click();
  await expect.poll(() => verbCalls(page, 'run_static_verb')).toEqual([{ identity: expect.objectContaining({ pane: 0 }), entryId: 'entry-0', verbId: 'file|convert' }]);
  await list(page).getByRole('option').nth(1).click({ button: 'right' });
  await openMorePrograms(page);
  await expect(itemNamed(page, '변환')).toBeVisible();
  expect(await verbCalls(page, 'list_static_verbs')).toHaveLength(1);
  // There is no such submenu where nothing in it is turned on.
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await openEmptySpace(page);
  await expect(itemNamed(page, MORE)).toHaveCount(0);
});

test("an extension's submenu opens inside the app menu", async ({ page }) => {
  await installExtension(page, { 'entry-0': [command('알집으로 압축', 1), submenu('다른 형식', [command('7z로 압축', 2), submenu('더 보기', [command('tar로 압축', 3)])])] });
  await list(page).getByRole('option').first().click({ button: 'right' });
  const formats = itemNamed(page, '다른 형식');
  await openMorePrograms(page);
  await expect(formats).toHaveAttribute('aria-haspopup', 'menu');
  await expect(formats).toHaveAttribute('aria-expanded', 'false');
  await page.waitForTimeout(450);
  await formats.click();
  await expect(menuNamed(page, '다른 형식')).toBeVisible();
  await expect(formats).toHaveAttribute('aria-expanded', 'true');
  await expect(itemNamed(page, '7z로 압축')).toBeFocused();
  // Right of its item while there is room.
  const [parent, child] = [await formats.boundingBox(), await menuNamed(page, '다른 형식').boundingBox()];
  expect(child!.x).toBeGreaterThanOrEqual(parent!.x + parent!.width - 1);
  // The keyboard goes one level in and out.
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowRight');
  await expect(itemNamed(page, 'tar로 압축')).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(menuNamed(page, '더 보기')).toHaveCount(0);
  await expect(itemNamed(page, '더 보기')).toBeFocused();
  await page.keyboard.press('ArrowLeft');
  await expect(menuNamed(page, '다른 형식')).toHaveCount(0);
  await expect(formats).toBeFocused();
  await page.keyboard.press('ArrowRight');
  await expect(itemNamed(page, '7z로 압축')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('menu')).toHaveCount(0);
  await expect.poll(() => verbCalls(page, 'run_extension_item')).toEqual([{ identity: expect.objectContaining({ pane: 0 }), entryIds: ['entry-0'], ...ZIP, command: 2, label: '7z로 압축' }]);
  await expect(page.locator('.transfer-status')).toContainText('프로그램에 명령을 전달했습니다');
  await expect(page.getByRole('alert')).toHaveCount(0);
});

test("submenus open to the left at the window's right edge, one after the other", async ({ page }) => {
  await installExtension(page, { [SPACE]: [submenu('다른 형식', [command('7z로 압축', 2)])] });
  const size = page.viewportSize()!;
  await rightClickSpace(page, size.width - 10, 300);
  const formats = itemNamed(page, '다른 형식');
  await openMorePrograms(page);
  await formats.waitFor();
  await page.waitForTimeout(450);
  await formats.click();
  await expect(itemNamed(page, '7z로 압축')).toBeFocused();
  const boxes = [await itemNamed(page, MORE).boundingBox(), await menuNamed(page, MORE).boundingBox(), await formats.boundingBox(), await menuNamed(page, '다른 형식').boundingBox()];
  expect(boxes[1]!.x + boxes[1]!.width).toBeLessThanOrEqual(boxes[0]!.x + 1);
  expect(boxes[3]!.x + boxes[3]!.width).toBeLessThanOrEqual(boxes[2]!.x + 1);
  await itemNamed(page, '7z로 압축').click();
  await expect.poll(() => verbCalls(page, 'run_extension_item')).toEqual([{ identity: expect.objectContaining({ pane: 0 }), entryIds: [], ...ZIP, command: 2, label: '7z로 압축' }]);
});

test('two selected files show the extension items', async ({ page }) => {
  await installExtension(page, { 'entry-1': [command('두 파일 비교', 4)] });
  const rows = list(page).getByRole('option');
  await rows.nth(1).click();
  await rows.first().click({ modifiers: ['Control'] });
  await rows.first().click({ button: 'right' });
  await openMorePrograms(page);
  await itemNamed(page, '두 파일 비교').waitFor();
  expect(await verbCalls(page, 'list_extension_items')).toEqual([{ identity: expect.objectContaining({ pane: 0 }), entryIds: ['entry-1', 'entry-0'], programs: [ZIP.program] }]);
  await page.waitForTimeout(450);
  await itemNamed(page, '두 파일 비교').click();
  await expect.poll(async () => (await verbCalls(page, 'run_extension_item') as { entryIds: string[] }[]).map(call => call.entryIds)).toEqual([['entry-1', 'entry-0']]);
});

test('no extension is asked when none is turned on', async ({ page }) => {
  await installExtension(page, { 'entry-0': [command('알집으로 압축', 1)], [SPACE]: [command('새 압축 파일', 5)] }, false);
  await list(page).getByRole('option').first().click({ button: 'right' });
  await itemNamed(page, 'VS Code로 열기').waitFor();
  await page.waitForTimeout(300);
  await page.keyboard.press('Escape');
  await openEmptySpace(page);
  await page.waitForTimeout(300);
  expect(await verbCalls(page, 'list_extension_items')).toEqual([]);
});

test('items of a closed menu do not join the next one', async ({ page }) => {
  await installExtension(page, { 'entry-0': [command('첫 파일 압축', 1)], 'entry-1': [command('둘째 파일 압축', 1)] });
  await page.evaluate(() => Reflect.set(window, 'holdExtensions', true));
  const rows = list(page).getByRole('option');
  await rows.first().click({ button: 'right' });
  await expect.poll(() => verbCalls(page, 'list_extension_items')).toHaveLength(1);
  await page.keyboard.press('Escape');
  await rows.nth(1).click({ button: 'right' });
  await expect.poll(() => verbCalls(page, 'list_extension_items')).toHaveLength(2);
  await openMorePrograms(page);
  await page.evaluate(() => (Reflect.get(window, 'heldExtensions') as (() => void)[])[0]!());
  await page.waitForTimeout(300);
  await expect(itemNamed(page, '첫 파일 압축')).toHaveCount(0);
  await page.evaluate(() => (Reflect.get(window, 'heldExtensions') as (() => void)[])[1]!());
  await expect(itemNamed(page, '둘째 파일 압축')).toBeVisible();
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  // The next menu starts without the items of the one before.
  await rows.first().click({ button: 'right' });
  await expect.poll(() => verbCalls(page, 'list_extension_items')).toHaveLength(3);
  await openMorePrograms(page);
  await expect(itemNamed(page, '둘째 파일 압축')).toHaveCount(0);
});

test('extension items are asked for again while the pane is busy', async ({ page }) => {
  await installExtension(page, { 'entry-0': [command('알집으로 압축', 1)] });
  await page.evaluate(() => (Reflect.get(window, 'extensionFaults') as string[]).push('busy'));
  await list(page).getByRole('option').first().click({ button: 'right' });
  await openMorePrograms(page);
  await expect(itemNamed(page, '알집으로 압축')).toBeVisible();
  expect(await verbCalls(page, 'list_extension_items')).toHaveLength(2);
});

test('a program removed since the list was read is looked up again for the next menu', async ({ page }) => {
  await installExtension(page, { 'entry-0': [command('알집으로 압축', 1)] });
  const reads = () => page.evaluate(() => Reflect.get(window, 'programReads'));
  await page.evaluate(() => (Reflect.get(window, 'extensionFaults') as string[]).push('invalid_request'));
  await list(page).getByRole('option').first().click({ button: 'right' });
  await itemNamed(page, 'VS Code로 열기').waitFor();
  await expect.poll(reads).toBe(2);
  // The open menu keeps its other items.
  await expect(itemNamed(page, 'VS Code로 열기')).toBeVisible();
  await expect(page.getByRole('alert')).toHaveCount(0);
});

test('an extension item that changed meanwhile runs nothing and says so', async ({ page }) => {
  await installExtension(page, { 'entry-0': [command('알집으로 압축', 1)] });
  await list(page).getByRole('option').first().click({ button: 'right' });
  await openMorePrograms(page);
  await itemNamed(page, '알집으로 압축').waitFor();
  await page.waitForTimeout(450);
  await page.evaluate(() => (Reflect.get(window, 'extensionFaults') as string[]).push('invalid_request'));
  await itemNamed(page, '알집으로 압축').click();
  await expect(page.getByText('프로그램의 메뉴가 바뀌어 아무것도 실행하지 않았습니다. 메뉴를 다시 여세요.', { exact: false })).toBeVisible();
});

test('the Windows menu is prepared after the extension items were read', async ({ page }) => {
  await installExtension(page, { 'entry-0': [command('알집으로 압축', 1)] });
  const prepared = () => page.evaluate(() => (Reflect.get(window, 'p4Calls') as { command: string }[]).filter(call => call.command === 'prepare_shell_menu').length);
  await page.evaluate(() => Reflect.set(window, 'holdExtensions', true));
  await list(page).getByRole('option').first().click({ button: 'right' });
  await expect.poll(() => verbCalls(page, 'list_extension_items')).toHaveLength(1);
  await page.waitForTimeout(300);
  expect(await prepared()).toBe(0);
  await page.evaluate(() => (Reflect.get(window, 'heldExtensions') as (() => void)[])[0]!());
  await expect.poll(prepared).toBe(1);
});

test('the Windows menu is not prepared for a menu that closed while its extensions were read', async ({ page }) => {
  await installExtension(page, { 'entry-0': [command('알집으로 압축', 1)] });
  const prepared = () => page.evaluate(() => (Reflect.get(window, 'p4Calls') as { command: string }[]).filter(call => call.command === 'prepare_shell_menu').length);
  await page.evaluate(() => Reflect.set(window, 'holdExtensions', true));
  await list(page).getByRole('option').first().click({ button: 'right' });
  await expect.poll(() => verbCalls(page, 'list_extension_items')).toHaveLength(1);
  await page.keyboard.press('Escape');
  await expect(fileMenu(page)).toHaveCount(0);
  // The pane hears that its menu closed right after the menu is gone.
  await page.waitForTimeout(100);
  await page.evaluate(() => (Reflect.get(window, 'heldExtensions') as (() => void)[])[0]!());
  await page.waitForTimeout(300);
  expect(await prepared()).toBe(0);
});

test('settings say what turning on a program that builds its own menu means', async ({ page }) => {
  await installExtension(page, {}, false);
  await openMore(page, 'settings');
  const dialog = page.getByRole('dialog', { name: '설정', exact: true });
  await expect(dialog.getByRole('checkbox', { name: 'ALZip, 파일·폴더', exact: true })).not.toBeChecked();
  await expect(dialog.getByText('알집처럼 메뉴를 직접 만드는 프로그램을 켜면 우클릭할 때마다 그 프로그램의 코드가 실행됩니다.', { exact: false })).toBeVisible();
});

test('settings say when the installed programs could not be read and try again', async ({ page }) => {
  await installPrograms(page, PROGRAMS);
  await page.evaluate(() => Reflect.set(window, 'programsFail', true));
  await openMore(page, 'settings');
  const dialog = page.getByRole('dialog', { name: '설정', exact: true });
  await expect(dialog.getByRole('alert')).toHaveText('설치된 프로그램을 읽지 못했습니다.');
  await page.evaluate(() => Reflect.set(window, 'programsFail', false));
  await dialog.getByRole('button', { name: '다시 시도', exact: true }).click();
  await expect(dialog.getByRole('checkbox', { name: 'VS Code, 빈 공간', exact: true })).toBeChecked();
  await expect(dialog.getByRole('alert')).toHaveCount(0);
});

test('settings turn the diagnostics readout on without a reload', async ({ page }) => {
  const readout = page.locator('[data-pane="0"] .listing-first-batch');
  await expect(readout).not.toHaveClass(/shown/);
  await openMore(page, 'settings');
  const dialog = page.getByRole('dialog', { name: '설정', exact: true });
  await dialog.getByRole('checkbox', { name: '상태 표시줄에 탐색 시간 표시 (진단)', exact: true }).check();
  await dialog.getByRole('button', { name: '닫기', exact: true }).click();
  await expect(readout).toHaveClass(/shown/);
  await expect(readout).toContainText('이동');
});
