import { expect, test, type Locator, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { answerNext, callsOf, endJobs, endPlanning, goOn, holdAnswers, holdPlanning, holdReadings, installRemote, nothingComes, nothingRefused, remoteCalls, remoteFault, remoteFile, remoteFolder, takenNames, type RemoteWorld } from './remote-fixture';

// Copying and moving to, from and between servers. The core is a mock: nothing is copied.
const SRV = 'sftp://test-server/srv', WWW = 'sftp://test-server/www', OTHER = 'sftp://other-server/srv', FILES = 'C:\\Files';
const LOCKED = { ...remoteFile('깨진\uFFFD.txt', 0o644, { locked: true }), id: 'r-ff2e747874' };
const WORLD: RemoteWorld = {
  list: [{ name: 'test-server', state: 'connected' }, { name: 'other-server', state: 'connected' }],
  folders: { [SRV]: [remoteFolder('site'), remoteFile('notes.txt'), LOCKED], [WWW]: [], [OTHER]: [] },
};
const SKIPPED_FOLDERS = '‘건너뛰기’를 고르면 이름이 같은 폴더는 안에 있는 항목까지 모두 건너뜁니다.';
const ACROSS = 'PC와 서버 사이, 서로 다른 서버 사이에서는 옮길 수 없습니다. 대신 복사하세요.';

const list = (page: Page, pane = 1) => page.getByRole('listbox', { name: `패널 ${pane} 파일 목록`, exact: true });
const row = (page: Page, name: string, pane = 1) => list(page, pane).getByRole('option').filter({ has: page.getByTitle(name, { exact: true }) });
const told = (page: Page) => page.locator('.transfer-status');
const conflicts = (page: Page) => page.getByRole('dialog', { name: '이름이 같은 항목이 있습니다', exact: true });
const pcCalls = (page: Page, command: string) => page.evaluate(command => (Reflect.get(window, 'p4Calls') as { command: string; args: unknown }[]).filter(item => item.command === command).map(({ args }) => args), command);
/** What was asked of the core about files on servers. */
const asked = async (page: Page) => (await remoteCalls(page)).map(([command]) => command).filter(command => /transfer|^remote_/.test(command));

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
  await installRemote(page, WORLD);
  await page.goto('/');
  await page.getByRole('region', { name: '패널 2', exact: true }).locator('[role="tab"][data-source="real"]').click();
  await go(page, first);
  await go(page, second, 2);
}
/** Chooses an entry in pane 1 and presses the key for copying or cutting. */
async function take(page: Page, name: string, key: 'c' | 'x') {
  await row(page, name).click();
  await list(page).press(`Control+${key}`);
  await expect(told(page)).toContainText(key === 'c' ? '복사 1개' : '잘라내기 1개');
}
const paste = (page: Page) => list(page, 2).press('Control+v');
async function drag(page: Page, from: Locator, to: Locator, { shift = false, over }: { readonly shift?: boolean; readonly over?: () => Promise<void> } = {}) {
  const source = await from.boundingBox(), target = await to.boundingBox();
  if (!source || !target) throw new Error('Visible drag endpoints required');
  await page.mouse.move(source.x + 30, source.y + source.height / 2);
  await page.mouse.down();
  await page.mouse.move(source.x + 60, source.y + source.height / 2, { steps: 3 });
  if (shift) await page.keyboard.down('Shift');
  try {
    await page.mouse.move(target.x + target.width / 2, target.y + target.height - 20, { steps: 6 });
    await over?.();
    await page.mouse.up();
  } finally { if (shift) await page.keyboard.up('Shift'); await page.mouse.up(); }
}
/** What Explorer has put on the clipboard. */
const inExplorer = (page: Page, intent: 'copy' | 'move', count = 1) => page.evaluate(([intent, count]) => {
  Object.assign(window, { p4ClipboardSequence: 40, p4ClipboardMarker: null, p4ClipboardFiles: true, p4ClipboardIntent: intent, p4ClipboardCount: count });
}, [intent, count] as const);
const captured = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p4CopyCaptures') as Map<string, unknown>).size);

test.afterEach(nothingRefused);

test('files of this PC are copied to a server', async ({ page }) => {
  await start(page, FILES, SRV);
  await take(page, '한글.txt', 'c');
  await paste(page);
  await expect(told(page)).toContainText('올리기 작업 1개 시작. 복사·삭제 작업에서 진행 상황과 결과를 확인하세요.');
  const [plan] = await callsOf(page, 'plan_transfer');
  expect(plan).toEqual({ id: expect.any(String), items: { capture: expect.stringMatching(/^capture-/) }, target: SRV });
  expect(await callsOf(page, 'start_transfer')).toEqual([{ id: plan!.id, choice: 'skip', language: 'ko' }]);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(page.locator('.status-running')).toContainText('올리는 중 · test-server');
  // It stays copied, for another folder or for File Explorer.
  await expect(told(page)).toContainText('복사 1개 · Ctrl+V로 붙여넣기 (탐색기에서도 가능)');
  await paste(page);
  await expect.poll(() => callsOf(page, 'start_transfer')).toHaveLength(2);
});

test('files that Explorer has copied, or that are dropped from it, are copied to a server', async ({ page }) => {
  await start(page, FILES, SRV);
  await inExplorer(page, 'copy', 3);
  await paste(page);
  await expect(told(page)).toContainText('올리기 작업 3개 시작.');
  await expect.poll(() => captured(page)).toBe(0);
  const target = (await list(page, 2).boundingBox())!;
  await page.evaluate(({ x, y }) => Reflect.get(window, 'p3Emit')('tauri://drag-drop', { paths: ['C:\\External\\한글.txt', 'C:\\External\\b.txt'], position: { x: x * devicePixelRatio, y: y * devicePixelRatio } }), { x: target.x + 40, y: target.y + 60 });
  await expect(told(page)).toContainText('올리기 작업 2개 시작.');
  await expect.poll(() => captured(page)).toBe(0);
  expect((await callsOf(page, 'plan_transfer')).map(args => args!.target)).toEqual([SRV, SRV]);
  expect(await pcCalls(page, 'begin_copy_job')).toEqual([]);
});

test('files that take the place of others on the clipboard while a paste begins are not uploaded', async ({ page }) => {
  await start(page, FILES, SRV);
  await inExplorer(page, 'copy');
  await page.evaluate(() => Reflect.set(window, 'p4ClipboardReplaced', true));
  await paste(page);
  await expect(page.getByRole('alert')).toContainText('Windows 클립보드가 바뀌어 붙여넣지 않았습니다. 다시 붙여넣으세요.');
  expect(await asked(page)).toEqual([]);
  expect(await captured(page)).toBe(0);
  await paste(page);
  await expect(told(page)).toContainText('올리기 작업 1개 시작.');
});

test('files that come to the clipboard right after the keys were pressed are not uploaded', async ({ page }) => {
  await start(page, FILES, SRV);
  await inExplorer(page, 'copy');
  await holdAnswers(page, 'clipboard_state');
  await paste(page);
  await expect(told(page)).toContainText('Windows 클립보드 읽기');
  await page.evaluate(() => Reflect.set(window, 'p4ClipboardSequence', 41));
  await answerNext(page);
  await expect(page.getByRole('alert')).toContainText(CHANGED);
  expect(await asked(page)).toEqual([]);
  expect(await pcCalls(page, 'capture_copy_clipboard')).toEqual([]);
});

const CHANGED = 'Windows 클립보드가 바뀌어 붙여넣지 않았습니다. 다시 붙여넣으세요.';
const waits = (page: Page) => page.getByRole('region', { name: '패널 2', exact: true }).locator('footer').getByText('실행 대기 중: 붙여넣기', { exact: true });
/** Pane 2 is read again, which takes until `goOn`. */
async function readAgain(page: Page) {
  await holdReadings(page);
  await page.getByRole('region', { name: '패널 2', exact: true }).getByRole('button', { name: '새로 고침', exact: true }).click();
  await expect(list(page, 2)).toHaveAttribute('aria-busy', 'true');
}
for (const key of ['Control+v', 'Control+Shift+v']) test(`a paste that has to wait for its folder uploads what was on the clipboard when it was pressed, or nothing (${key})`, async ({ page }) => {
  await start(page, FILES, SRV);
  await inExplorer(page, 'copy');
  await readAgain(page);
  await list(page, 2).press(key);
  await expect(waits(page)).toBeVisible();
  // It is asked at once, not when its turn has come.
  await expect.poll(() => pcCalls(page, 'clipboard_state')).toEqual([{ sequence: 40 }]);
  await page.evaluate(() => Reflect.set(window, 'p4ClipboardSequence', 41));
  await goOn(page);
  await expect(page.getByRole('alert')).toContainText(CHANGED);
  expect(await asked(page)).toEqual([]);
  expect(await captured(page)).toBe(0);

  await readAgain(page);
  await list(page, 2).press(key);
  await expect(waits(page)).toBeVisible();
  await goOn(page);
  await expect(told(page)).toContainText('올리기 작업 1개 시작.');
  expect(await pcCalls(page, 'clipboard_state')).toEqual([{ sequence: 40 }, { sequence: 41 }]);
  expect(await pcCalls(page, 'capture_copy_clipboard')).toEqual([{ acceptCut: false, sequence: 40 }, { acceptCut: false, sequence: 41 }]);
});

test('a paste that has to wait takes what was copied or cut in the app when it was pressed', async ({ page }) => {
  await start(page, FILES, SRV);
  await take(page, '한글.txt', 'c');
  await readAgain(page);
  await paste(page);
  await expect(waits(page)).toBeVisible();
  await expect.poll(() => pcCalls(page, 'clipboard_state')).toHaveLength(1);
  await inExplorer(page, 'copy', 3);
  await goOn(page);
  await expect(told(page)).toContainText('올리기 작업 1개 시작.');

  await go(page, SRV);
  await go(page, WWW, 2);
  await take(page, 'notes.txt', 'x');
  await readAgain(page);
  await paste(page);
  await expect(waits(page)).toBeVisible();
  expect(await callsOf(page, 'remote_move')).toEqual([]);
  await goOn(page);
  await expect.poll(() => callsOf(page, 'remote_move')).toEqual([{ id: expect.any(String), items: { folder: SRV, names: ['notes.txt'], kinds: ['file'] }, target: WWW }]);
  expect(await pcCalls(page, 'capture_copy_clipboard')).toEqual([]);
});

test('files that another program only lists once they are asked for are uploaded all the same', async ({ page }) => {
  await start(page, FILES, SRV);
  await inExplorer(page, 'copy');
  await page.evaluate(() => Reflect.set(window, 'p4ListMadeLate', true));
  await paste(page);
  await expect(told(page)).toContainText('올리기 작업 1개 시작.');
  expect(await pcCalls(page, 'capture_copy_clipboard')).toEqual([{ acceptCut: false, sequence: 41 }]);
});

test('a copy that Windows did not take is uploaded, and not what another program has listed since then', async ({ page }) => {
  await start(page, FILES, SRV);
  await inExplorer(page, 'copy', 3);
  await page.evaluate(() => Object.assign(window, { p4PublishError: 'io_error', p4ListMadeLate: true }));
  await take(page, '한글.txt', 'c');
  await paste(page);
  await expect(told(page)).toContainText('올리기 작업 1개 시작.');
  expect(await pcCalls(page, 'capture_copy_clipboard')).toEqual([]);
});

for (const { fault, text } of [
  { fault: 'stale_request', text: CHANGED },
  { fault: 'busy', text: 'Windows 클립보드를 읽을 수 없어 붙여넣지 않았습니다. 잠시 후 다시 시도하세요.' },
]) test(`nothing is uploaded when the clipboard changes or does not come to rest while it is looked at (${fault})`, async ({ page }) => {
  await start(page, FILES, SRV);
  await inExplorer(page, 'copy');
  await page.evaluate(fault => Reflect.set(window, 'p4ListFault', fault), fault);
  await paste(page);
  await expect(page.getByRole('alert')).toContainText(text);
  expect(await pcCalls(page, 'capture_copy_clipboard')).toEqual([]);
  expect(await asked(page)).toEqual([]);
});

test('a paste that waits for a copy of the app uploads that copy, or nothing', async ({ page }) => {
  await start(page, FILES, SRV);
  await inExplorer(page, 'copy');
  for (const isReplaced of [false, true]) {
    await page.evaluate(() => Reflect.set(window, 'p4HoldCopyCapture', true));
    await row(page, '한글.txt').click();
    await list(page).press('Control+c');
    await expect.poll(() => pcCalls(page, 'seal_copy_capture')).toHaveLength(isReplaced ? 2 : 1);
    await readAgain(page);
    await paste(page);
    await expect(waits(page)).toBeVisible();
    await nothingComes(page);
    // What raises the number of the clipboard would end the copy that it waits for.
    expect(await pcCalls(page, 'clipboard_state')).toHaveLength(isReplaced ? 1 : 0);
    await page.evaluate(() => { Reflect.set(window, 'p4HoldCopyCapture', false); Reflect.get(window, 'p4Release')(); });
    await expect.poll(() => pcCalls(page, 'publish_copy_capture')).toHaveLength(isReplaced ? 2 : 1);
    if (isReplaced) await inExplorer(page, 'copy');
    await goOn(page);
    if (isReplaced) await expect(page.getByRole('alert')).toContainText(CHANGED);
    else await expect(told(page)).toContainText('올리기 작업 1개 시작.');
  }
  expect(await callsOf(page, 'plan_transfer')).toHaveLength(1);
  expect(await pcCalls(page, 'capture_copy_clipboard')).toEqual([]);
});

test('reading the clipboard for a server can be cancelled', async ({ page }) => {
  await start(page, FILES, SRV);
  await inExplorer(page, 'copy');
  await holdAnswers(page, 'clipboard_state');
  await paste(page);
  await expect(told(page)).toContainText('Windows 클립보드 읽기');
  await page.getByRole('button', { name: '항목 수집 취소', exact: true }).click();
  await answerNext(page);
  await nothingComes(page);
  expect(await pcCalls(page, 'capture_copy_clipboard')).toEqual([]);
  expect(await asked(page)).toEqual([]);
  await expect(page.getByRole('alert')).toHaveCount(0);
});

for (const { to, name, where } of [
  { to: FILES, name: '내려받기', where: 'to this PC' }, { to: WWW, name: '복사', where: 'within the server' }, { to: OTHER, name: '복사', where: 'to another server' },
]) test(`files on a server are copied ${where}`, async ({ page }) => {
  await start(page, SRV, to);
  await row(page, 'site').click();
  await row(page, 'notes.txt').click({ modifiers: ['Control'] });
  await list(page).press('Control+c');
  await expect(told(page)).toContainText('복사 2개 · ProjectPane 안에서 Ctrl+V (탐색기에는 붙여넣을 수 없음)');
  // Nothing is read for it, and other programs get nothing to paste.
  expect(await pcCalls(page, 'begin_copy_capture')).toEqual([]);
  expect(await pcCalls(page, 'publish_copy_capture')).toEqual([]);
  expect(await pcCalls(page, 'mark_cut_clipboard')).toHaveLength(1);
  await paste(page);
  await expect(told(page)).toContainText(`${name} 작업 2개 시작.`);
  const [plan] = await callsOf(page, 'plan_transfer');
  expect(plan).toEqual({ id: expect.any(String), items: { folder: SRV, names: ['site', 'notes.txt'], kinds: ['folder', 'file'] }, target: to });
  expect(await callsOf(page, 'start_transfer')).toEqual([{ id: plan!.id, choice: 'skip', language: 'ko' }]);
  await expect(told(page)).toContainText('복사 2개');
});

test('a copy pasted into its own folder is made there', async ({ page }) => {
  await start(page, SRV, SRV);
  await take(page, 'notes.txt', 'c');
  await paste(page);
  await expect(told(page)).toContainText('복사 작업 1개 시작.');
  expect(await callsOf(page, 'plan_transfer')).toMatchObject([{ items: { folder: SRV, names: ['notes.txt'] }, target: SRV }]);
});

test('cut items move at once within their server, and only once', async ({ page }) => {
  await start(page, SRV, WWW);
  await take(page, 'site', 'x');
  await expect(told(page)).toContainText('잘라내기 1개 · ProjectPane 안에서 Ctrl+V');
  await paste(page);
  await expect(told(page)).toContainText('이동 작업 1개 시작.');
  await expect(told(page)).not.toContainText('잘라내기 1개');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  expect(await callsOf(page, 'remote_move')).toEqual([{ id: expect.any(String), items: { folder: SRV, names: ['site'], kinds: ['folder'] }, target: WWW }]);
  await endJobs(page);
  await expect(row(page, 'site')).toHaveCount(0);
  await expect(row(page, 'site', 2)).toBeVisible();
  await paste(page);
  await expect(page.getByRole('alert')).toContainText('잘라낸 항목은 이미 옮겼습니다');
  expect(await asked(page)).toEqual(['remote_move']);
});

test('cut items count as moving until their job has ended, and not as moved before', async ({ page }) => {
  await start(page, SRV, WWW);
  await take(page, 'site', 'x');
  await paste(page);
  await expect(told(page)).toContainText('이동 작업 1개 시작.');
  await paste(page);
  await expect(page.getByRole('alert')).toContainText('잘라낸 항목을 아직 옮기는 중입니다. 복사·삭제 작업에서 진행 상황을 확인하세요.');
  await endJobs(page);
  await paste(page);
  await expect(page.getByRole('alert')).toContainText('잘라낸 항목은 이미 옮겼습니다');
  expect(await asked(page)).toEqual(['remote_move']);
});

for (const { end, how } of [
  { end: { status: 'failed', counts: { changed: 0, skipped: 0, failed: 1, unknown: 0 } }, how: 'has failed' },
  { end: { status: 'cancelled', counts: { changed: 0, skipped: 0, failed: 0, unknown: 0 } }, how: 'was cancelled' },
  { end: { status: 'succeeded', counts: { changed: 0, skipped: 1, failed: 0, unknown: 0 } }, how: 'has left an item out' },
  { end: { status: 'failed', counts: { changed: 0, skipped: 0, failed: 0, unknown: 1 } }, how: 'cannot say what became of them' },
] as const) test(`cut items do not count as moved when their job ${how}`, async ({ page }) => {
  await start(page, SRV, WWW);
  await take(page, 'site', 'x');
  await paste(page);
  await expect(told(page)).toContainText('이동 작업 1개 시작.');
  await endJobs(page, end);
  await paste(page);
  await expect(page.getByRole('alert')).toContainText('잘라낸 항목을 모두 옮기지는 못했습니다. 복사·삭제 작업에서 결과를 확인한 뒤 남은 항목을 다시 잘라내세요.');
  expect(await asked(page)).toEqual(['remote_move']);
});

test('a paste does not say what became of cut items when their job is not listed any more', async ({ page }) => {
  await start(page, SRV, WWW);
  await take(page, 'site', 'x');
  await paste(page);
  await expect(told(page)).toContainText('이동 작업 1개 시작.');
  await endJobs(page);
  // The core only keeps the latest jobs.
  await page.evaluate(() => { Reflect.get(window, 'remote').jobs.length = 0; });
  await paste(page);
  await expect(page.getByRole('alert')).toContainText('잘라낸 항목을 모두 옮겼는지 확인할 수 없습니다. 원래 폴더와 대상 폴더를 확인한 뒤 남은 항목을 다시 잘라내세요.');
  expect(await asked(page)).toEqual(['remote_move']);
});

test('cut items stay cut when their move does not begin', async ({ page }) => {
  await start(page, SRV, WWW);
  await take(page, 'site', 'x');
  await remoteFault(page, 'remote_move', 'busy');
  await paste(page);
  await expect(page.getByRole('alert')).toContainText('이동 작업 시작: 이미 진행 중인 작업이 많습니다.');
  await expect(told(page)).toContainText('잘라내기 1개');
  await remoteFault(page, 'remote_move');
  await paste(page);
  await expect(told(page)).toContainText('이동 작업 1개 시작.');
});

for (const { from, name, to, where } of [
  { from: FILES, name: '한글.txt', to: SRV, where: 'from this PC to a server' }, { from: SRV, name: 'site', to: FILES, where: 'from a server to this PC' }, { from: SRV, name: 'site', to: OTHER, where: 'to another server' },
]) test(`cut items do not move ${where}`, async ({ page }) => {
  await start(page, from, to);
  await take(page, name, 'x');
  await paste(page);
  await expect(page.getByRole('alert')).toContainText(ACROSS);
  // They are still cut, for a folder where they can go.
  await expect(told(page)).toContainText('잘라내기 1개');
  expect(await asked(page)).toEqual([]);
  expect(await pcCalls(page, 'begin_copy_job')).toEqual([]);
  expect(await pcCalls(page, 'prepare_transfer')).toEqual([]);
});

test('what Explorer has cut is not copied to a server either', async ({ page }) => {
  await start(page, FILES, SRV);
  await inExplorer(page, 'move');
  await paste(page);
  await expect(page.getByRole('alert')).toContainText(ACROSS);
  expect(await pcCalls(page, 'capture_copy_clipboard')).toEqual([]);
  expect(await asked(page)).toEqual([]);
});

test('cut items that are in the folder already stay as they are', async ({ page }) => {
  await start(page, SRV, SRV);
  await take(page, 'site', 'x');
  await paste(page);
  await expect(told(page)).toContainText('이미 이 폴더에 있는 항목입니다.');
  await expect(told(page)).toContainText('잘라내기 1개');
  expect(await asked(page)).toEqual([]);
});

test('names that are taken are asked about once', async ({ page }) => {
  await start(page, FILES, SRV);
  await take(page, '한글.txt', 'c');
  await takenNames(page, ['site/index.html', 'site/logo.png', 'notes.txt']);
  await paste(page);
  const dialog = conflicts(page);
  await expect(dialog).toContainText('이름이 같은 항목 3개가 이미 있습니다.');
  await expect(dialog).toContainText(SRV);
  await expect(dialog.getByRole('listitem')).toHaveText(['site/index.html', 'site/logo.png', 'notes.txt']);
  await expect(dialog.getByRole('button', { name: '건너뛰기', exact: true })).toBeFocused();
  expect(await callsOf(page, 'start_transfer')).toEqual([]);
  await dialog.getByRole('button', { name: '덮어쓰기', exact: true }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(told(page)).toContainText('올리기 작업 1개 시작.');
  expect(await callsOf(page, 'start_transfer')).toEqual([{ id: expect.any(String), choice: 'overwrite', language: 'ko' }]);
  expect(await asked(page)).toEqual(['plan_transfer', 'start_transfer']);
});

test('a download replaces nothing', async ({ page }) => {
  await start(page, SRV, FILES);
  await take(page, 'site', 'c');
  await takenNames(page, ['site'], true);
  await paste(page);
  const dialog = conflicts(page);
  await expect(dialog.getByRole('button')).toHaveText(['건너뛰기', '새 이름으로 복사', '취소']);
  await expect(dialog).toContainText(SKIPPED_FOLDERS);
  await expect(dialog).not.toContainText('덮어쓰');
  await dialog.getByRole('button', { name: '새 이름으로 복사', exact: true }).click();
  await expect(told(page)).toContainText('내려받기 작업 1개 시작.');
  expect(await callsOf(page, 'start_transfer')).toMatchObject([{ choice: 'new_name' }]);
});

test('folders with the same name only become one when they are overwritten, and the question says so', async ({ page }) => {
  await start(page, SRV, OTHER);
  await take(page, 'site', 'c');
  await takenNames(page, ['site'], true);
  await paste(page);
  await expect(conflicts(page)).toContainText(`${SKIPPED_FOLDERS} ‘덮어쓰기’를 고르면 이름이 같은 폴더를 하나로 합칩니다.`);
  await expect(conflicts(page)).toContainText('덮어쓴 파일은 되돌릴 수 없습니다.');
});

test('only the first of many names are shown', async ({ page }) => {
  await start(page, FILES, SRV);
  await take(page, '한글.txt', 'c');
  await takenNames(page, Array.from({ length: 1234 }, (_, index) => `site/${index}.txt`));
  await paste(page);
  await expect(conflicts(page)).toContainText('이름이 같은 항목 1,234개가 이미 있습니다.');
  await expect(conflicts(page).getByRole('listitem')).toHaveCount(101);
  await expect(conflicts(page).getByRole('listitem').last()).toHaveText('외 1,134개');
  await expect(conflicts(page)).not.toContainText('이름이 같은 폴더');
});

test('without a choice nothing is copied', async ({ page }) => {
  await start(page, FILES, SRV);
  await take(page, '한글.txt', 'c');
  await takenNames(page, ['notes.txt']);
  const given = async (leave: () => Promise<void>, times: number) => {
    await paste(page);
    await expect(conflicts(page)).toBeVisible();
    await leave();
    await expect(page.getByRole('dialog')).toHaveCount(0);
    const plans = await callsOf(page, 'plan_transfer');
    await expect.poll(async () => (await callsOf(page, 'cancel_transfer')).map(args => args!.id)).toEqual(plans.map(args => args!.id));
    expect(plans).toHaveLength(times);
  };
  await given(() => conflicts(page).getByRole('button', { name: '취소', exact: true }).click(), 1);
  await given(() => page.keyboard.press('Escape'), 2);
  await given(() => page.evaluate(() => (document.querySelector('.project-tabs [role="tab"][aria-selected="false"]') as HTMLElement).click()), 3);
  expect(await callsOf(page, 'start_transfer')).toEqual([]);
});

test('the question about taken names waits until nothing else is typed or asked', async ({ page }) => {
  await start(page, FILES, SRV);
  await take(page, '한글.txt', 'c');
  await takenNames(page, ['notes.txt']);
  await holdPlanning(page);
  await paste(page);
  await page.getByRole('button', { name: '패널 2 새 폴더', exact: true }).click();
  const folder = page.getByRole('dialog', { name: '새 폴더', exact: true }), name = folder.getByRole('textbox', { name: '새 이름', exact: true });
  await name.fill('사진');
  await endPlanning(page);
  await nothingComes(page);
  await expect(page.getByRole('dialog')).toHaveCount(1);
  await expect(name).toHaveValue('사진');
  await name.press('Enter');
  await expect(row(page, '사진', 2)).toBeVisible();
  await expect(conflicts(page)).toBeVisible();
  expect(await callsOf(page, 'start_transfer')).toEqual([]);
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);

  // The same with a name that is changed in the list.
  await holdPlanning(page);
  await paste(page);
  await row(page, 'notes.txt', 2).click();
  await page.keyboard.press('F2');
  const field = list(page, 2).getByRole('textbox', { name: '새 이름', exact: true });
  await field.fill('메모.txt');
  await endPlanning(page);
  await nothingComes(page);
  await expect(field).toBeFocused();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await field.press('Enter');
  await expect(conflicts(page)).toBeVisible();
  expect(await callsOf(page, 'remote_rename')).toEqual([{ folder: SRV, name: 'notes.txt', newName: '메모.txt' }]);
});

test('keys pressed for the list or a menu do not answer the question about taken names', async ({ page }) => {
  await start(page, FILES, SRV);
  await take(page, '한글.txt', 'c');
  await takenNames(page, ['notes.txt']);
  await holdPlanning(page);
  await paste(page);
  await row(page, 'notes.txt', 2).click({ button: 'right' });
  const menu = page.getByRole('menu');
  await expect(menu).toBeVisible();
  await endPlanning(page);
  await nothingComes(page);
  await expect(menu).toBeVisible();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(conflicts(page)).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);

  await holdPlanning(page);
  await paste(page);
  await list(page, 2).press('Home');
  await endPlanning(page);
  await nothingComes(page);
  await list(page, 2).press('Enter');
  await expect(page.getByRole('textbox', { name: '패널 2 주소', exact: true })).not.toHaveValue(SRV);
  await expect(conflicts(page)).toBeVisible();
  expect(await callsOf(page, 'start_transfer')).toEqual([]);
});

test('keys are only watched while a copy with a server is being prepared', async ({ page }) => {
  await page.addInitScript(() => {
    const listening: Record<string, number> = { keydown: 0, input: 0 }, add = window.addEventListener.bind(window), remove = window.removeEventListener.bind(window);
    const count = (type: string, more: number) => { if (type in listening) listening[type]! += more; };
    Object.assign(window, {
      listening,
      addEventListener: (type: string, listener: EventListener, options?: AddEventListenerOptions | boolean) => {
        count(type, 1);
        if (typeof options === 'object') options.signal?.addEventListener('abort', () => count(type, -1));
        add(type, listener, options);
      },
      removeEventListener: (type: string, listener: EventListener, options?: EventListenerOptions | boolean) => { count(type, -1); remove(type, listener, options); },
    });
  });
  const listening = () => page.evaluate(() => ({ ...Reflect.get(window, 'listening') as { keydown: number; input: number } }));
  await start(page, FILES, SRV);
  await take(page, '한글.txt', 'c');
  const before = await listening();
  expect(before.input).toBe(0);
  await takenNames(page, ['notes.txt']);
  await holdPlanning(page);
  await paste(page);
  await expect(told(page)).toContainText('보낼 항목 확인');
  expect(await listening()).toEqual({ keydown: before.keydown + 1, input: 1 });
  await endPlanning(page);
  await expect(conflicts(page)).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  expect(await listening()).toEqual(before);
});

test('a question that waits goes away with the project', async ({ page }) => {
  await start(page, FILES, SRV);
  await take(page, '한글.txt', 'c');
  await takenNames(page, ['notes.txt']);
  await holdPlanning(page);
  await paste(page);
  await page.getByRole('button', { name: '패널 2 새 폴더', exact: true }).click();
  await expect(page.getByRole('dialog', { name: '새 폴더', exact: true })).toBeVisible();
  await endPlanning(page);
  await nothingComes(page);
  await page.evaluate(() => (document.querySelector('.project-tabs [role="tab"][aria-selected="false"]') as HTMLElement).click());
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await nothingComes(page);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  const plans = (await callsOf(page, 'plan_transfer')).map(args => args!.id);
  expect(plans).toHaveLength(1);
  expect((await callsOf(page, 'cancel_transfer')).map(args => args!.id)).toEqual(plans);
});

test('a transfer that cannot begin says why, and can be tried again', async ({ page }) => {
  await start(page, FILES, SRV);
  await take(page, '한글.txt', 'c');
  await remoteFault(page, 'plan_transfer', 'access_denied');
  await paste(page);
  await expect(page.getByRole('alert')).toContainText('올리기: 권한이 없어 처리하지 못했습니다.');
  await remoteFault(page, 'plan_transfer');
  await takenNames(page, ['notes.txt']);
  await remoteFault(page, 'start_transfer', 'busy');
  await paste(page);
  await conflicts(page).getByRole('button', { name: '건너뛰기', exact: true }).click();
  await expect(conflicts(page).getByRole('alert')).toContainText('이미 진행 중인 작업이 많습니다.');
  await remoteFault(page, 'start_transfer');
  await conflicts(page).getByRole('button', { name: '건너뛰기', exact: true }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(told(page)).toContainText('올리기 작업 1개 시작.');
  expect(await callsOf(page, 'cancel_transfer')).toEqual([]);
});

test('looking at what is to be copied can be cancelled', async ({ page }) => {
  await start(page, SRV, FILES);
  await take(page, 'site', 'c');
  await holdPlanning(page);
  await paste(page);
  await expect(told(page)).toContainText('보낼 항목 확인');
  await page.getByRole('button', { name: '항목 수집 취소', exact: true }).click();
  const [plan] = await callsOf(page, 'plan_transfer');
  await expect.poll(() => callsOf(page, 'cancel_transfer')).toEqual([{ id: plan!.id }]);
  await endPlanning(page);
  await expect(told(page)).not.toContainText('보낼 항목 확인');
  await expect(page.getByRole('alert')).toHaveCount(0);
  expect(await callsOf(page, 'start_transfer')).toEqual([]);
  // What was copied is still there to paste.
  await expect(told(page)).toContainText('복사 1개');
});

test('an item whose name cannot be part of a path is not copied', async ({ page }) => {
  await start(page, SRV, WWW);
  await list(page).press('Control+a');
  await list(page).press('Control+c');
  await expect(page.getByRole('region', { name: '패널 1', exact: true })).toContainText('경로로 쓸 수 없는 이름이 있어 실행하지 않았습니다. 그 항목을 빼고 다시 시도하세요.');
  expect(await pcCalls(page, 'mark_cut_clipboard')).toEqual([]);
  // What was copied before is not pasted in its place, but it can be once more.
  await take(page, 'notes.txt', 'c');
  await list(page).press('Control+a');
  await list(page).press('Control+c');
  await paste(page);
  await expect(page.getByRole('alert')).toContainText('앞의 복사나 잘라내기가 실행되지 않아 붙여넣지 않았습니다.');
  expect(await callsOf(page, 'plan_transfer')).toEqual([]);
  await paste(page);
  await expect.poll(() => callsOf(page, 'plan_transfer')).toMatchObject([{ items: { names: ['notes.txt'] } }]);
});

test('dragging copies to and from a server', async ({ page }) => {
  await start(page, FILES, SRV);
  await drag(page, row(page, '한글.txt'), list(page, 2), { over: () => expect(page.locator('.file-drop-hint')).toHaveText('놓으면 여기에 복사합니다') });
  await expect(told(page)).toContainText('올리기 작업 1개 시작.');
  await expect.poll(() => captured(page)).toBe(0);
  await drag(page, row(page, 'notes.txt', 2), list(page));
  await expect(told(page)).toContainText('내려받기 작업 1개 시작.');
  expect(await callsOf(page, 'plan_transfer')).toMatchObject([{ target: SRV }, { items: { folder: SRV, names: ['notes.txt'], kinds: ['file'] }, target: FILES }]);
});

test('with Shift items move within their server once that is confirmed', async ({ page }) => {
  await start(page, SRV, WWW);
  const dialog = page.getByRole('dialog', { name: '파일 이동', exact: true });
  await drag(page, row(page, 'site'), list(page, 2), { shift: true, over: () => expect(page.locator('.file-drop-hint')).toHaveText('놓으면 이동 위치를 확인합니다') });
  await expect(dialog).toContainText('선택한 1개 항목을 아래 폴더로 옮깁니다.');
  await expect(dialog.locator('.operation-paths')).toContainText('site');
  await expect(dialog.locator('.operation-paths')).toContainText(WWW);
  await dialog.getByRole('button', { name: '취소', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  expect(await asked(page)).toEqual([]);
  await drag(page, row(page, 'site'), list(page, 2), { shift: true });
  await remoteFault(page, 'remote_move', 'remote_disconnected');
  await dialog.getByRole('button', { name: '이동', exact: true }).click();
  await expect(dialog.getByRole('alert')).toContainText('서버와 연결이 끊어졌습니다.');
  await remoteFault(page, 'remote_move');
  await dialog.getByRole('button', { name: '이동', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(told(page)).toContainText('이동 작업 1개 시작.');
  expect((await callsOf(page, 'remote_move')).at(-1)).toMatchObject({ items: { folder: SRV, names: ['site'], kinds: ['folder'] }, target: WWW });
});

for (const { from, name, to, where } of [
  { from: FILES, name: '한글.txt', to: SRV, where: 'from this PC to a server' }, { from: SRV, name: 'site', to: FILES, where: 'from a server to this PC' }, { from: SRV, name: 'site', to: OTHER, where: 'to another server' },
]) test(`with Shift nothing moves ${where}`, async ({ page }) => {
  await start(page, from, to);
  await drag(page, row(page, name), list(page, 2), { shift: true, over: () => expect(page.locator('.file-drop-hint')).toHaveText('여기로는 옮길 수 없습니다. Shift를 놓으면 복사합니다') });
  await expect(page.getByRole('alert')).toContainText(ACROSS);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  expect(await asked(page)).toEqual([]);
  expect(await pcCalls(page, 'begin_copy_capture')).toEqual([]);
});

test('a move that waits for the server does not begin any more once it is cancelled', async ({ page }) => {
  await start(page, SRV, WWW);
  const dialog = page.getByRole('dialog', { name: '파일 이동', exact: true });
  await drag(page, row(page, 'site'), list(page, 2), { shift: true });
  await holdAnswers(page, 'remote_move');
  await dialog.getByRole('button', { name: '이동', exact: true }).click();
  await expect(dialog.getByRole('button', { name: '이동', exact: true })).toHaveAttribute('aria-disabled', 'true');
  await dialog.getByRole('button', { name: '취소', exact: true }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect.poll(() => callsOf(page, 'cancel_transfer')).toHaveLength(1);
  await answerNext(page);
  await nothingComes(page);
  expect(await callsOf(page, 'cancel_transfer')).toEqual((await callsOf(page, 'remote_move')).map(args => ({ id: args!.id })));
  await expect(page.getByRole('alert')).toHaveCount(0);
  await expect(told(page)).not.toContainText('시작');
  await expect(row(page, 'site')).toBeVisible();
});

test('a pasted move that waits for the server can be cancelled, and its items stay cut', async ({ page }) => {
  await start(page, SRV, WWW);
  await take(page, 'site', 'x');
  await holdAnswers(page, 'remote_move');
  await paste(page);
  await expect(told(page)).toContainText('이동 작업 시작');
  await page.getByRole('button', { name: '항목 수집 취소', exact: true }).click();
  await expect.poll(() => callsOf(page, 'cancel_transfer')).toHaveLength(1);
  await answerNext(page);
  await expect(told(page)).toHaveText('잘라내기 1개 · ProjectPane 안에서 Ctrl+V (탐색기에는 붙여넣을 수 없음)');
  expect(await callsOf(page, 'cancel_transfer')).toEqual((await callsOf(page, 'remote_move')).map(args => ({ id: args!.id })));
  await expect(page.getByRole('alert')).toHaveCount(0);
  await expect(page.getByRole('button', { name: '항목 수집 취소', exact: true })).toHaveCount(0);
  // It is a new one when it is pasted again.
  await paste(page);
  await answerNext(page);
  await expect(told(page)).toContainText('이동 작업 1개 시작.');
  expect(new Set((await callsOf(page, 'remote_move')).map(args => args!.id)).size).toBe(2);
});

test('a pasted move that had begun before it was cancelled says so', async ({ page }) => {
  await start(page, SRV, WWW);
  await take(page, 'site', 'x');
  await holdAnswers(page, 'remote_move');
  await remoteFault(page, 'cancel_transfer', 'io_error');
  await paste(page);
  await page.getByRole('button', { name: '항목 수집 취소', exact: true }).click();
  await answerNext(page);
  await expect(told(page)).toHaveText('이동: 취소하기 전에 이미 시작되었습니다. 복사·삭제 작업에서 결과를 확인하세요.');
  // They are not cut any more.
  await paste(page);
  await expect(page.getByRole('alert')).toContainText('잘라낸 항목을 아직 옮기는 중입니다.');
  expect(await callsOf(page, 'remote_move')).toHaveLength(1);
});

test('items dropped where they are stay as they are', async ({ page }) => {
  await start(page, SRV, SRV);
  await drag(page, row(page, 'site'), list(page, 2));
  await expect(told(page)).toContainText('이미 이 폴더에 있는 항목입니다. 사본을 만들려면 복사한 뒤 붙여넣으세요.');
  await drag(page, row(page, 'site'), list(page, 2), { shift: true });
  await expect(told(page)).toContainText('이미 이 폴더에 있는 항목입니다.');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  expect(await asked(page)).toEqual([]);
});

test('clearing what was copied on a server leaves nothing to paste', async ({ page }) => {
  await start(page, SRV, WWW);
  await take(page, 'site', 'c');
  await list(page).press('Escape');
  await expect(told(page)).toHaveText('앱의 복사 기록을 비웠습니다');
  await paste(page);
  await expect(page.getByRole('alert')).toContainText('비우거나 앱을 다시 시작하면 사라집니다. 다시 복사하거나 다시 잘라내세요.');
  expect(await asked(page)).toEqual([]);
});

test('a folder shows no notice about what the app downloads to it', async ({ page }) => {
  await page.addInitScript(() => {
    Reflect.set(window, 'p3Push', { watch: true, operations: true, copyJobs: true });
    Reflect.set(window, 'p3Watch', { changed: [], unavailable: [] });
  });
  await start(page, SRV, FILES);
  const notice = page.locator('[data-pane="1"] .watch-changed');
  const change = () => page.evaluate(path => { Reflect.get(window, 'p3Watch').changed.push(path); Reflect.get(window, 'p3Emit')('projectpane-watch', null); }, FILES);
  const count = (command: string) => page.evaluate(([command, path]) => (Reflect.get(window, 'p3Calls') as { command: string; args: { path?: string; paths?: string[] } }[])
    .filter(({ command: name, args }) => name === command && (args.path === path || args.paths?.includes(path))).length, [command, FILES] as const);
  // The first answer admits the folder; a change is told from the next one on.
  await page.evaluate(() => Reflect.get(window, 'p3Emit')('projectpane-watch', null));
  await expect.poll(() => count('poll_watch')).toBeGreaterThanOrEqual(2);
  await change();
  await expect(notice).toBeVisible();
  await expect(notice).toBeHidden();
  await take(page, 'site', 'c');
  await paste(page);
  await expect(told(page)).toContainText('내려받기 작업 1개 시작.');
  await page.evaluate(() => {
    Reflect.set(window, 'noticeSeen', false);
    new MutationObserver(() => { if (document.querySelector('.watch-changed')) Reflect.set(window, 'noticeSeen', true); }).observe(document, { childList: true, subtree: true });
  });
  const reads = await count('start_listing');
  await change();
  await expect.poll(() => count('start_listing')).toBe(reads + 1);
  expect(await page.evaluate(() => Reflect.get(window, 'noticeSeen'))).toBe(false);
});
