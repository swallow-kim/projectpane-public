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

// Answers list_static_verbs with the verbs registered for each entry id (or
// `background`), all turned on in the settings, and records both static verb commands.
async function registerStaticVerbs(page: Page, verbs: Record<string, readonly { id: string; label: string }[]>) {
  await page.addInitScript(verbs => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    const calls: { command: string; args: unknown }[] = [];
    Reflect.set(window, 'verbCalls', calls);
    const programs = [...new Set(Object.values(verbs).flat().map(verb => `verb:${verb.id.split('|')[1]!.toLowerCase()}`))].map(id => ({ id, name: id, items: true, space: true }));
    localStorage.setItem('projectpane.pref.menuPrograms', JSON.stringify(Object.fromEntries(programs.map(program => [program.id, { items: true, space: true }]))));
    bridge.invoke = async (command, args) => {
      if (command === 'installed_menu_programs') return programs;
      if (command !== 'list_static_verbs' && command !== 'run_static_verb') return previous(command, args);
      calls.push({ command, args: structuredClone(args) });
      if (command === 'run_static_verb') return null;
      return (verbs[(args as { entryId: string | null }).entryId ?? 'background'] ?? []).map(verb => ({ ...verb, program: `verb:${verb.id.split('|')[1]!.toLowerCase()}` }));
    };
  }, verbs);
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
  await expect(page.getByRole('dialog', { name: '이름 변경', exact: true })).toBeVisible();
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

const openEmptySpace = async (page: Page) => { await list(page).dispatchEvent('contextmenu', { clientX: 200, clientY: 400 }); await expect(fileMenu(page)).toBeVisible(); };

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
    if (command === 'installed_menu_programs') return [...(powershell7 ? [{ id: 'powershell7', name: 'PowerShell 7', items: false, space: true }] : []), { id: 'powershell', name: 'Windows PowerShell', items: false, space: true }];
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

test('the menu lists the commands Windows registers for the file, without a submenu', async ({ page }) => {
  await registerStaticVerbs(page, { 'entry-0': [{ id: 'file|code', label: 'Code로 열기' }, { id: 'file|scan', label: '검사' }] });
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
  // The answer is kept per extension: another text file does not ask again.
  await list(page).getByRole('option').nth(1).click({ button: 'right' });
  await expect(code).toBeVisible();
  expect(await verbCalls(page, 'list_static_verbs')).toHaveLength(1);
});

test('the empty-space menu lists the folder background commands', async ({ page }) => {
  await registerStaticVerbs(page, { background: [{ id: 'background|terminal', label: '터미널에서 열기' }] });
  await openEmptySpace(page);
  const terminal = fileMenu(page).getByRole('menuitem', { name: '터미널에서 열기', exact: true });
  await expect(terminal).toBeVisible();
  expect(await labels(page)).toEqual(['탐색기에서 해당 폴더 열기', 'Windows 메뉴 보기', '터미널에서 열기', '붙여넣기', '새 폴더', '새 파일', '새로 고침']);
  await terminal.click();
  await expect.poll(() => verbCalls(page, 'run_static_verb')).toHaveLength(1);
  expect((await verbCalls(page, 'run_static_verb'))[0]).toMatchObject({ entryId: null, verbId: 'background|terminal' });
});

test('a click aimed before late commands moved the items runs nothing', async ({ page }) => {
  await registerStaticVerbs(page, { background: [{ id: 'background|terminal', label: '터미널에서 열기' }] });
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    bridge.invoke = async (command, args) => {
      if (command === 'list_static_verbs') await new Promise(resolve => Reflect.set(window, 'answerVerbs', resolve));
      return previous(command, args);
    };
  });
  await openEmptySpace(page);
  const terminal = fileMenu(page).getByRole('menuitem', { name: '터미널에서 열기', exact: true });
  const paste = await fileMenu(page).getByRole('menuitem', { name: '붙여넣기', exact: true }).boundingBox();
  if (!paste) throw new Error('paste has no bounds');
  await page.waitForTimeout(300);
  await expect(terminal).toHaveCount(0);
  await page.mouse.move(paste.x + paste.width / 2, paste.y + paste.height / 2);
  await page.evaluate(() => Reflect.get(window, 'answerVerbs')());
  await terminal.waitFor();
  await page.mouse.click(paste.x + paste.width / 2, paste.y + paste.height / 2);
  await expect(fileMenu(page)).toBeVisible();
  expect(await verbCalls(page, 'run_static_verb')).toHaveLength(0);
  await page.waitForTimeout(500);
  await terminal.click();
  await expect.poll(() => verbCalls(page, 'run_static_verb')).toHaveLength(1);
});

test('commands that arrive after the menu opened at the bottom stay inside the window', async ({ page }) => {
  await registerStaticVerbs(page, { background: Array.from({ length: 16 }, (_, index) => ({ id: `background|v${index}`, label: `${'긴 이름 '.repeat(index === 0 ? 40 : 1)}${index}` })) });
  const size = page.viewportSize();
  if (!size) throw new Error('no viewport');
  await list(page).dispatchEvent('contextmenu', { clientX: size.width - 20, clientY: size.height - 20 });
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
      if (command === 'list_static_verbs') return (args as { entryId: string | null }).entryId === null ? [{ id: 'background|git_shell', label: 'Open Git Bash here', program: 'verb:git_shell' }] : [];
      if (command === 'open_folder_in' || command === 'open_items_in') {
        calls.push({ command, args: structuredClone(args) });
        if (Reflect.get(window, 'openFault')) throw { code: Reflect.get(window, 'openFault') };
        return null;
      }
      if (command !== 'installed_menu_programs') return previous(command, args);
      Reflect.set(window, 'programReads', (Reflect.get(window, 'programReads') as number) + 1);
      if (Reflect.get(window, 'programsFail')) throw { code: 'io_error' };
      return programs;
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
      if (command === 'list_static_verbs' && !Reflect.get(window, 'gitInstalled')) return [];
      return command === 'installed_menu_programs' && Reflect.get(window, 'gitInstalled') ? [...answer as unknown[], git] : answer;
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

test('the programs and the registered commands join the open menu together', async ({ page }) => {
  await installPrograms(page, PROGRAMS);
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    bridge.invoke = async (command, args) => {
      if (command === 'list_static_verbs') await new Promise(resolve => Reflect.set(window, 'answerVerbs', resolve));
      return previous(command, args);
    };
  });
  await openEmptySpace(page);
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'programReads'))).toBe(1);
  await page.waitForTimeout(300);
  await expect(fileMenu(page).getByRole('menuitem', { name: 'VS Code로 열기', exact: true })).toHaveCount(0);
  await page.evaluate(() => Reflect.get(window, 'answerVerbs')());
  await expect(fileMenu(page).getByRole('menuitem', { name: 'VS Code로 열기', exact: true })).toBeVisible();
});

test('Visual Studio refusing several folders says why', async ({ page }) => {
  await installPrograms(page, PROGRAMS);
  await page.evaluate(() => Reflect.set(window, 'openFault', 'invalid_request'));
  await list(page).getByRole('option').first().click({ button: 'right' });
  await fileMenu(page).getByRole('menuitem', { name: 'Visual Studio로 열기', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('Visual Studio는 폴더를 하나씩만 열 수 있습니다.');
});

test('a program that is gone says so and the next menu reads the programs again', async ({ page }) => {
  await installPrograms(page, PROGRAMS);
  await page.evaluate(() => Reflect.set(window, 'openFault', 'not_found'));
  const vscode = fileMenu(page).getByRole('menuitem', { name: 'VS Code로 열기', exact: true });
  await list(page).getByRole('option').first().click({ button: 'right' });
  await vscode.click();
  await expect(page.getByRole('alert')).toContainText('항목이나 실행할 프로그램을 찾을 수 없습니다.');
  await list(page).getByRole('option').first().click({ button: 'right' });
  await expect(vscode).toBeVisible();
  expect(await page.evaluate(() => Reflect.get(window, 'programReads'))).toBe(2);
  await page.waitForTimeout(500);
  await page.keyboard.press('Escape');
  await openEmptySpace(page);
  await vscode.click();
  await expect(page.getByRole('alert')).toContainText('폴더나 실행할 프로그램을 찾을 수 없습니다.');
  await openEmptySpace(page);
  await expect(vscode).toBeVisible();
  expect(await page.evaluate(() => Reflect.get(window, 'programReads'))).toBe(3);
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
