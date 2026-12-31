import { expect, test, type Page } from '@playwright/test';
import type { SavedServer } from '../../src/shared/remote-ipc';
import { installOperations } from './p4-operation-fixture';
import { callsOf, changeFolder, endPlanning, goOn, holdPlanning, holdReadings, installRemote, nothingComes, nothingRefused, remoteFault, remoteFile, remoteFolder, remoteReads, takenNames, type RemoteWorld } from './remote-fixture';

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
async function change(page: Page, field: string, value: string) {
  await choose(page, '서버 정보…');
  await save(page, field, value);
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
