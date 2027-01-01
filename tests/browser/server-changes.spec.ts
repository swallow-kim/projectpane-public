import { expect, test, type Page } from '@playwright/test';
import type { SavedServer } from '../../src/shared/remote-ipc';
import { installOperations } from './p4-operation-fixture';
import { answerNext, callsOf, changeFolder, endPlanning, goOn, holdAnswers, holdPlanning, holdReadings, installRemote, nothingComes, nothingRefused, pickedFolder, remoteFault, remoteFile, remoteFolder, remoteReads, takenNames, type RemoteWorld } from './remote-fixture';

// An entry of the list leads to another server once its address, port, user or login is changed, and to none once it is
// removed. What the window has kept goes by its name alone. The core is a mock: nothing here connects to anything.
const SRV = 'sftp://test-server/srv', SITE = `${SRV}/site`, WWW = 'sftp://test-server/www', OTHER = 'sftp://other-server/srv', FILES = 'C:\\Files';
const saved = (name: string): SavedServer => ({ name, host: `${name}.example.com`, port: 22, user: 'deploy', startPath: '', auth: { kind: 'auto' } });
const WORLD: RemoteWorld = {
  list: ['test-server', 'other-server'].map(name => ({ name, saved: saved(name), state: 'connected' })),
  folders: { [SRV]: [remoteFolder('site'), remoteFile('notes.txt')], [SITE]: [remoteFile('index.html')], [WWW]: [], [OTHER]: [remoteFile('there.txt')] },
};
const GONE = 'test-server 서버의 설정이 바뀌었거나 목록에서 제거되어, 그 서버에서 복사하거나 잘라낸 항목을 붙여넣지 않았습니다. 다시 복사하거나 잘라내세요.';

const list = (page: Page, pane = 1) => page.getByRole('listbox', { name: `패널 ${pane} 파일 목록`, exact: true });
const row = (page: Page, name: string, pane = 1) => list(page, pane).getByRole('option').filter({ has: page.getByTitle(name, { exact: true }) });
const told = (page: Page) => page.locator('.transfer-status');
const dialog = (page: Page) => page.getByRole('dialog');
const paste = (page: Page) => list(page, 2).press('Control+v');

async function go(page: Page, path: string, pane = 1) {
  const address = page.getByRole('textbox', { name: `패널 ${pane} 주소`, exact: true });
  await address.fill(path);
  await address.press('Enter');
  await expect(address).toHaveValue(path);
  await expect(list(page, pane)).toHaveAttribute('aria-busy', 'false');
}
/** Pane 1 shows the folder `first`, pane 2 the folder `second`. */
async function start(page: Page, first: string, second: string) {
  await installOperations(page);
  await page.addInitScript(() => {
    const api = Reflect.get(window, '__TAURI_INTERNALS__'), invoke = api.invoke;
    api.invoke = async (command: string, args: unknown) => command === 'list_places' ? [{ path: 'C:\\', name: 'C:', kind: 'fixed', target: null }] : command === 'place_details' ? null : invoke(command, args);
  });
  await installRemote(page, WORLD);
  await page.goto('/');
  await page.getByRole('region', { name: '패널 2', exact: true }).locator('[role="tab"][data-source="real"]').click();
  await go(page, first);
  await go(page, second, 2);
}
async function take(page: Page, name: string, key: 'c' | 'x') {
  await row(page, name).click();
  await list(page).press(`Control+${key}`);
  await expect(told(page)).toContainText(key === 'c' ? '복사 1개' : '잘라내기 1개');
}
/** Chooses something in the menu of the server in "This PC", which the pane goes to for that. */
async function choose(page: Page, name: string, pane = 2) {
  await go(page, 'C:\\', pane);
  await list(page, pane).press('Alt+ArrowUp');
  await page.getByRole('listbox', { name: `패널 ${pane} 내 PC`, exact: true }).getByRole('option', { name: /^test-server/ }).click({ button: 'right' });
  await page.getByRole('menuitem', { name, exact: true }).click();
}
async function save(page: Page, field: string, value: string) {
  await dialog(page).getByLabel(field, { exact: true }).fill(value);
  await dialog(page).getByRole('button', { name: '저장', exact: true }).click();
  await expect(dialog(page)).toHaveCount(0);
}
async function change(page: Page, field: string, value: string, pane?: number) {
  await choose(page, '서버 정보…', pane);
  await save(page, field, value);
}
/** Somebody closes the dialog before the change is stored, which happens with `answerNext`. */
async function changeLater(page: Page) {
  await holdAnswers(page, 'save_server');
  await choose(page, '서버 정보…');
  await dialog(page).getByLabel('주소', { exact: true }).fill('new.example.com');
  await dialog(page).getByRole('button', { name: '저장', exact: true }).click();
  await page.keyboard.press('Escape');
  await expect(dialog(page)).toHaveCount(0);
}
async function remove(page: Page) {
  await choose(page, '목록에서 제거…');
  await dialog(page).getByRole('button', { name: '제거', exact: true }).click();
}

test.afterEach(nothingRefused);

for (const [field, value] of [['주소', 'new.example.com'], ['포트', '2222'], ['사용자', 'admin']] as const) test(`items cut before the server became another one are not moved there (${field})`, async ({ page }) => {
  await start(page, SRV, WWW);
  await take(page, 'notes.txt', 'x');
  await change(page, field, value);
  await expect(told(page)).not.toContainText('잘라내기 1개');
  await go(page, WWW, 2);
  await paste(page);
  await expect(page.getByRole('alert')).toContainText(GONE);
  expect(await callsOf(page, 'remote_move')).toEqual([]);
  // What is cut there now is moved there.
  await take(page, 'notes.txt', 'x');
  await paste(page);
  await expect.poll(() => callsOf(page, 'remote_move')).toHaveLength(1);
});

test('items copied before the server was removed are not downloaded from another one of its name', async ({ page }) => {
  await start(page, SRV, FILES);
  await take(page, 'notes.txt', 'c');
  await remove(page);
  await expect(dialog(page)).toHaveCount(0);
  await expect(told(page)).not.toContainText('복사 1개');
  await go(page, FILES, 2);
  await paste(page);
  await expect(page.getByRole('alert').filter({ hasText: GONE })).toBeVisible();
  expect(await callsOf(page, 'plan_transfer')).toEqual([]);
});

test('a server that is gone although its removal has failed counts as removed', async ({ page }) => {
  await start(page, SRV, FILES);
  await take(page, 'notes.txt', 'c');
  await remoteFault(page, 'remove_server', 'io_error');
  await remove(page);
  await expect(dialog(page).getByRole('alert')).toBeVisible();
  await expect(told(page)).toContainText('복사 1개');
  // Only its stored password could not be removed.
  await page.evaluate(() => { const { rows } = Reflect.get(window, 'remote'); rows.splice(rows.findIndex((row: { name: string }) => row.name === 'test-server'), 1); });
  await dialog(page).getByRole('button', { name: '제거', exact: true }).click();
  await expect(told(page)).not.toContainText('복사 1개');
  await expect(list(page).getByRole('option')).toHaveCount(0);
});

test('what was copied on another server, or put on the clipboard since then, is pasted all the same', async ({ page }) => {
  await start(page, OTHER, FILES);
  await take(page, 'there.txt', 'c');
  await change(page, '주소', 'new.example.com');
  await expect(told(page)).toContainText('복사 1개');
  await go(page, FILES, 2);
  await paste(page);
  await expect.poll(() => callsOf(page, 'plan_transfer')).toHaveLength(1);

  await go(page, SRV);
  await take(page, 'notes.txt', 'c');
  await change(page, '주소', 'newer.example.com');
  await page.evaluate(() => Object.assign(window, { p4ClipboardSequence: 40, p4ClipboardMarker: null, p4ClipboardFiles: true, p4ClipboardIntent: 'copy', p4ClipboardCount: 1 }));
  await go(page, FILES, 2);
  await paste(page);
  await expect(told(page)).toContainText('복사 작업 1개 시작.');
  await expect(page.getByRole('alert').filter({ hasText: GONE })).toHaveCount(0);
});

test('another folder to open first does not make it another server', async ({ page }) => {
  await start(page, SRV, WWW);
  await take(page, 'notes.txt', 'x');
  const before = (await remoteReads(page)).length;
  await change(page, '처음 열 폴더', '/srv');
  await expect(told(page)).toContainText('잘라내기 1개');
  await expect(row(page, 'notes.txt')).toHaveAttribute('aria-selected', 'true');
  expect(await remoteReads(page)).toHaveLength(before);
  await go(page, WWW, 2);
  await paste(page);
  await expect.poll(() => callsOf(page, 'remote_move')).toHaveLength(1);
});

test('nothing of a server stays on the screen once its entry leads to another one', async ({ page }) => {
  await start(page, SRV, WWW);
  const region = page.getByRole('region', { name: '패널 1', exact: true });
  await row(page, 'site').dblclick();
  await row(page, 'index.html').click();
  await page.keyboard.press('Alt+ArrowLeft');
  await expect(row(page, 'notes.txt')).toBeVisible();
  // A second tab, with something selected in it.
  await page.keyboard.press('Control+t');
  await go(page, SITE);
  await row(page, 'index.html').click();
  await region.getByRole('tab').first().click();
  await row(page, 'notes.txt').click();
  await expect(row(page, 'notes.txt')).toHaveAttribute('aria-selected', 'true');

  await choose(page, '서버 정보…');
  await changeFolder(page, SRV, [remoteFile('notes.txt'), remoteFile('of the new one.txt')]);
  await holdReadings(page);
  await save(page, '주소', 'new.example.com');
  await expect(list(page).getByRole('option')).toHaveCount(0);
  await expect(region.getByText('1개 선택', { exact: false })).toHaveCount(0);
  await goOn(page);
  await expect(row(page, 'of the new one.txt')).toBeVisible();
  await expect(row(page, 'notes.txt')).toHaveAttribute('aria-selected', 'false');
  expect((await remoteReads(page)).at(-1)).toEqual([SRV, true]);

  // Neither are the rows remembered that the way back and forward shows.
  await holdReadings(page);
  await list(page).press('Alt+ArrowRight');
  await expect(page.getByRole('textbox', { name: '패널 1 주소', exact: true })).toHaveValue(SITE);
  await expect(list(page).getByRole('option')).toHaveCount(0);
  await goOn(page);
  await expect(row(page, 'index.html')).toHaveAttribute('aria-selected', 'false');
  // Nor what is selected in a tab that was not shown.
  await region.getByRole('tab').last().click();
  await expect(row(page, 'index.html')).toHaveAttribute('aria-selected', 'false');
});

test('a copy whose question waits is not done once the server is another one', async ({ page }) => {
  await start(page, FILES, SRV);
  await takenNames(page, ['한글.txt']);
  await take(page, '한글.txt', 'c');
  await holdPlanning(page);
  await paste(page);
  await expect.poll(() => callsOf(page, 'plan_transfer')).toHaveLength(1);
  await choose(page, '서버 정보…', 1);
  await endPlanning(page);
  await nothingComes(page);
  await expect(page.getByRole('dialog', { name: '이름이 같은 항목이 있습니다', exact: true })).toHaveCount(0);
  await save(page, '주소', 'new.example.com');
  await expect(page.getByRole('alert')).toContainText('올리기: 이 서버의 설정이 그동안 바뀌어 작업하지 않았습니다. 다시 시도하세요.');
  await nothingComes(page);
  await expect(dialog(page)).toHaveCount(0);
  const [plan] = await callsOf(page, 'plan_transfer');
  expect(await callsOf(page, 'cancel_transfer')).toEqual([{ id: plan!.id }]);
  expect(await callsOf(page, 'start_transfer')).toEqual([]);
});

test('a copy that is still being prepared does not begin on the server that has taken the place', async ({ page }) => {
  await start(page, SRV, OTHER);
  await take(page, 'notes.txt', 'c');
  await holdPlanning(page);
  await paste(page);
  await expect.poll(() => callsOf(page, 'plan_transfer')).toHaveLength(1);
  await change(page, '주소', 'new.example.com');
  await endPlanning(page);
  await expect(page.getByRole('alert')).toContainText('복사: 이 서버의 설정이 그동안 바뀌어 작업하지 않았습니다. 다시 시도하세요.');
  expect(await callsOf(page, 'cancel_transfer')).toHaveLength(1);
  expect(await callsOf(page, 'start_transfer')).toEqual([]);
});

// The core is only asked once the items are collected or the clipboard is read, and the entry can lead to another server by then.
const ANOTHER = '이 서버의 설정이 그동안 바뀌어 작업하지 않았습니다. 다시 시도하세요.';
const captured = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p4CopyCaptures') as Map<string, unknown>).size);
async function middle(page: Page, pane: number) {
  const { x, y, width, height } = (await list(page, pane).boundingBox())!;
  return { x: x + width / 2, y: y + height - 20 };
}
/** Takes an entry of pane 1 over pane 2. It is dropped there with `page.mouse.up()`. */
async function dragOver(page: Page, name: string, shift = false) {
  const { x, y, height } = (await row(page, name).boundingBox())!, to = await middle(page, 2);
  await page.mouse.move(x + 30, y + height / 2);
  await page.mouse.down();
  await page.mouse.move(x + 60, y + height / 2, { steps: 3 });
  if (shift) await page.keyboard.down('Shift');
  await page.mouse.move(to.x, to.y, { steps: 6 });
}
const inExplorer = (page: Page) => page.evaluate(() => Object.assign(window, { p4ClipboardSequence: 40, p4ClipboardMarker: null, p4ClipboardFiles: true, p4ClipboardIntent: 'copy', p4ClipboardCount: 1 }));

for (const { how, held, stage, begin } of [
  { how: 'dropped from Explorer', held: 'seal_copy_capture', stage: '끌어온 항목 수집', begin: async (page: Page) => {
    const { x, y } = await middle(page, 2);
    await page.evaluate(({ x, y }) => Reflect.get(window, 'p3Emit')('tauri://drag-drop', { paths: ['C:\\External\\한글.txt'], position: { x: x * devicePixelRatio, y: y * devicePixelRatio } }), { x, y });
  } },
  { how: 'dragged from the other pane', held: 'seal_copy_capture', stage: '선택 항목 수집', begin: async (page: Page) => { await dragOver(page, '한글.txt'); await page.mouse.up(); } },
  { how: 'pasted from Explorer', held: 'capture_copy_clipboard', stage: 'Windows 클립보드 읽기', begin: async (page: Page) => { await inExplorer(page); await paste(page); } },
]) test(`files ${how} are not sent to the server that has taken the place of the one meant`, async ({ page }) => {
  await start(page, FILES, SRV);
  await holdAnswers(page, held);
  await begin(page);
  await expect(told(page)).toContainText(stage);
  await change(page, '주소', 'new.example.com', 1);
  await answerNext(page);
  await expect(page.getByRole('alert')).toContainText(`올리기: ${ANOTHER}`);
  expect(await callsOf(page, 'plan_transfer')).toEqual([]);
  await expect.poll(() => captured(page)).toBe(0);
});

test('a paste that waits for its folder does not upload to the server that has taken the place of its own', async ({ page }) => {
  await start(page, FILES, SRV);
  await inExplorer(page);
  await holdReadings(page);
  await page.getByRole('region', { name: '패널 2', exact: true }).getByRole('button', { name: '새로 고침', exact: true }).click();
  await paste(page);
  await expect(page.getByText('실행 대기 중: 붙여넣기', { exact: true })).toBeVisible();
  await change(page, '주소', 'new.example.com', 1);
  await goOn(page);
  await expect(page.getByRole('alert')).toContainText('기다리던 작업(붙여넣기)을 실행하지 않았습니다. 다시 시도하세요.');
  await nothingComes(page);
  expect(await callsOf(page, 'plan_transfer')).toEqual([]);
});

for (const key of ['c', 'x'] as const) test(`items of a server that became another one before they were ${key === 'c' ? 'copied' : 'cut'} cannot be pasted`, async ({ page }) => {
  await start(page, SRV, WWW);
  await holdAnswers(page, 'clipboard_sequence');
  await row(page, 'notes.txt').click();
  await list(page).press(`Control+${key}`);
  await expect(told(page)).toContainText('파일 요청 처리 중');
  await change(page, '주소', 'new.example.com');
  // It is asked for before and after.
  await answerNext(page);
  await nothingComes(page);
  await answerNext(page);
  await expect(page.getByRole('alert')).toContainText(ANOTHER);
  await expect(told(page)).not.toContainText('Ctrl+V');
  expect(await page.evaluate(() => (Reflect.get(window, 'p4Calls') as { command: string }[]).filter(({ command }) => command === 'mark_cut_clipboard'))).toEqual([]);
});

test('a folder picked for a download gets nothing from the server that has taken the place of the one meant', async ({ page }) => {
  await start(page, SRV, FILES);
  await pickedFolder(page, 'C:\\Downloads');
  await holdAnswers(page, 'pick_folder');
  await row(page, 'notes.txt').click({ button: 'right' });
  await page.getByRole('menuitem', { name: '다른 폴더로 내려받기…', exact: true }).click();
  await nothingComes(page);
  await change(page, '주소', 'new.example.com');
  await answerNext(page);
  await expect(page.getByRole('alert')).toContainText(`내려받기: ${ANOTHER}`);
  expect(await callsOf(page, 'plan_transfer')).toEqual([]);
});

for (const shift of [false, true]) test(`what is ${shift ? 'moved' : 'copied'} by dragging is not taken from a server that changes on the way`, async ({ page }) => {
  await start(page, SRV, WWW);
  await changeLater(page);
  await go(page, shift ? WWW : FILES, 2);
  await dragOver(page, 'notes.txt', shift);
  await answerNext(page);
  await nothingComes(page);
  await page.mouse.up();
  if (shift) {
    await page.keyboard.up('Shift');
    await dialog(page).getByRole('button', { name: '이동', exact: true }).click();
    await expect(dialog(page).getByRole('alert')).toContainText(ANOTHER);
  } else await expect(page.getByRole('alert')).toContainText(`내려받기: ${ANOTHER}`);
  expect([...await callsOf(page, 'plan_transfer'), ...await callsOf(page, 'remote_move')]).toEqual([]);
});

const fromMenu = async (page: Page, item: string) => {
  await row(page, 'notes.txt').click({ button: 'right' });
  await page.getByRole('menuitem', { name: item, exact: true }).click();
};
for (const { what, command, button, open } of [
  { what: 'deleted', command: 'remote_delete', button: '영구 삭제', open: async (page: Page) => { await row(page, 'notes.txt').click(); await page.keyboard.press('Shift+Delete'); } },
  { what: 'given other permissions', command: 'remote_set_mode', button: '바꾸기', open: async (page: Page) => { await fromMenu(page, '권한 바꾸기…'); await dialog(page).getByLabel('숫자로', { exact: true }).fill('600'); } },
  { what: 'renamed', command: 'remote_rename', button: '이름 변경', open: async (page: Page) => { await row(page, 'notes.txt').click(); await page.keyboard.press('F2'); await dialog(page).getByLabel('새 이름', { exact: true }).fill('other.txt'); } },
  { what: 'made', command: 'remote_create', button: '만들기', open: async (page: Page) => { await page.getByRole('button', { name: '패널 1 새 폴더', exact: true }).click(); await dialog(page).getByLabel('새 이름', { exact: true }).fill('new'); } },
]) test(`nothing is ${what} on a server that changes while its dialog is open`, async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('projectpane.pref.rename', JSON.stringify('dialog')));
  await start(page, SRV, WWW);
  await changeLater(page);
  await open(page);
  await answerNext(page);
  await nothingComes(page);
  await dialog(page).getByRole('button', { name: button, exact: true }).click();
  await expect(dialog(page).getByRole('alert')).toContainText(ANOTHER);
  expect(await callsOf(page, command)).toEqual([]);
});

test('a name that is being typed in the list is not given to an item of the server that takes the place', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('projectpane.pref.rename', JSON.stringify('list')));
  await start(page, SRV, WWW);
  await changeLater(page);
  await row(page, 'notes.txt').click();
  await page.keyboard.press('F2');
  await page.locator('.rename-field').fill('other.txt');
  await answerNext(page);
  await expect(page.locator('.rename-field')).toHaveCount(0);
  await expect(row(page, 'notes.txt')).toBeVisible();
  expect(await callsOf(page, 'remote_rename')).toEqual([]);
});
