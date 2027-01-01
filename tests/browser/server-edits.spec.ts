import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { addEdit, answerNext, callsOf, changeEdits, changeEditsUntold, holdAnswers, installRemote, loseServer, nextLogin, nothingComes, nothingRefused, remoteCalls, remoteFault, remoteFile, remoteFolder, remoteReads, type RemoteEdit, type RemoteWorld } from './remote-fixture';
import { closeSettings, openSettings } from './v2-ui-fixture';

// Files on servers that are edited with a program on this PC. The core is a mock: it fetches the files, follows their copies and uploads them.
const SRV = 'sftp://test-server/srv', WINDOWS = 'sftp://windows-server/C:/Users';
const WORLD: RemoteWorld = {
  list: [{ name: 'test-server', state: 'connected' }, { name: 'windows-server', state: 'connected' }],
  folders: {
    [SRV]: [remoteFolder('site'), remoteFile('deploy.sh', 0o755), remoteFile('latest', 0o777, { link: true }), remoteFile('notes.txt'), remoteFile('setup.exe')],
    [`${SRV}/site`]: [remoteFile('index.html')],
    [WINDOWS]: [remoteFile('hosts')],
  },
};
const NOTES = `${SRV}/notes.txt`, DEPLOY = `${SRV}/deploy.sh`, HOSTS = `${WINDOWS}/hosts`;
const CONFLICT: RemoteEdit = { path: NOTES, state: { kind: 'conflict', server: { size: 2048, mtime: 1_798_710_000 }, blocked: false }, mine: { size: 14, modifiedMs: 1_798_720_000_000 }, unsent: true };
const LEFTOVER: RemoteEdit = { path: DEPLOY, state: { kind: 'leftover' }, unsent: true };
const LOST = { id: '00000000-0000-4000-8000-000000000001/todo.txt', name: 'todo.txt', mine: { size: 12, modifiedMs: 1_798_700_000_000 }, version: '12 3' };

const pane = (page: Page, number = 1) => page.getByRole('region', { name: `패널 ${number}`, exact: true });
const list = (page: Page, number = 1) => page.getByRole('listbox', { name: `패널 ${number} 파일 목록`, exact: true });
const row = (page: Page, name: string) => list(page).getByRole('option').filter({ has: page.getByTitle(name, { exact: true }) });
const strip = (page: Page, number = 1) => pane(page, number).getByRole('group', { name: '편집 중인 서버 파일', exact: true });
const text = (page: Page) => strip(page).getByRole('status');
const button = (page: Page, name: string) => strip(page).getByRole('button', { name, exact: true });
const inStatusBar = (page: Page) => page.getByRole('group', { name: '상태 표시줄', exact: true }).getByRole('button', { name: /^서버 파일/ });
const dialog = (page: Page, name: string) => page.getByRole('dialog', { name, exact: true });
const allEdits = (page: Page) => dialog(page, '편집 중인 서버 파일');
const question = (page: Page) => dialog(page, '서버의 파일이 그사이 바뀌었습니다');
const closing = (page: Page) => dialog(page, '서버에 올리지 않은 변경이 있습니다');
const login = (page: Page) => dialog(page, 'test-server에 로그인');
const choices = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string; args: { choice: string } }[]).filter(({ command }) => command === 'operation_close_choice').map(({ args }) => args.choice));

async function go(page: Page, path: string, number = 1) {
  const address = page.getByRole('textbox', { name: `패널 ${number} 주소`, exact: true });
  await address.fill(path);
  await address.press('Enter');
  await expect(address).toHaveValue(path);
  await expect(list(page, number)).toHaveAttribute('aria-busy', 'false');
}
/** The app, which shows what the run before has left first. */
async function open(page: Page, world: RemoteWorld, hasCode = false) {
  await installOperations(page);
  await installRemote(page, { ...WORLD, ...world });
  if (hasCode) await installCode(page);
  await page.goto('/');
}
/** Pane 1 shows a folder on `test-server`, unless something of the run before is shown first. */
async function start(page: Page, edits: readonly RemoteEdit[] = [], beside = 'C:\\Files', hasCode = false) {
  await open(page, { edits }, hasCode);
  if (edits.some(({ state }) => state?.kind === 'leftover')) return;
  await pane(page, 2).locator('[role="tab"][data-source="real"]').click();
  await go(page, beside, 2);
  await go(page, SRV);
}
async function fromMenu(page: Page, name: string, item: string) {
  await row(page, name).click({ button: 'right' });
  await page.getByRole('menuitem', { name: item, exact: true }).click();
}
/** The line to the server was cut, and only a person can log in there. */
async function needLogin(page: Page) {
  await loseServer(page, 'test-server', 'login_needed');
  await nextLogin(page, { asks: [{ kind: 'password' }] });
}
async function logIn(page: Page) {
  await login(page).getByLabel('비밀번호', { exact: true }).fill('right');
  await login(page).getByRole('button', { name: '접속', exact: true }).click();
  await expect(login(page)).toHaveCount(0);
}
/** What was wanted from the server so far, in this order. */
const wanted = async (page: Page) => (await remoteCalls(page)).map(([command]) => command).filter(command => command === 'connect_server' || command.endsWith('_edit'));
/** Windows has VS Code. */
const installCode = (page: Page) => page.addInitScript(() => {
  const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> }, { invoke } = bridge;
  bridge.invoke = async (command, args) => command === 'installed_menu_programs' ? { programs: [{ id: 'vscode', name: 'VS Code', items: true, space: true }], commands: [] } : invoke(command, args);
});
/** This time today. */
const today = (page: Page, hours: number, minutes: number) => page.evaluate(([hours, minutes]) => new Date().setHours(hours!, minutes, 0, 0), [hours, minutes]);

test.afterEach(nothingRefused);

test('a file on a server opens in an editor, and the pane tells that it is edited', async ({ page }) => {
  await start(page);
  await expect(strip(page)).toHaveCount(0);
  await expect(inStatusBar(page)).toHaveCount(0);
  await row(page, 'notes.txt').dblclick();
  await expect(text(page)).toHaveText('편집 중 1개 · notes.txt 저장하면 올림');
  await row(page, 'deploy.sh').click();
  await page.keyboard.press('Enter');
  await expect(text(page)).toHaveText('편집 중 2개 · notes.txt 저장하면 올림 · deploy.sh 저장하면 올림');
  await fromMenu(page, 'notes.txt', '편집 (저장하면 올림)');
  await fromMenu(page, 'latest', '연결 프로그램…');
  await expect(inStatusBar(page)).toHaveText('서버 파일 3개 편집 중');
  expect(await callsOf(page, 'begin_edit')).toEqual([
    { path: NOTES, editor: 'auto' }, { path: DEPLOY, editor: 'auto' }, { path: NOTES, editor: 'auto' }, { path: `${SRV}/latest`, editor: 'open_with' },
  ]);
  await expect(page.getByRole('dialog')).toHaveCount(0);
});

test('the pane tells that a file is on its way, and why it was not opened', async ({ page }) => {
  await start(page);
  await holdAnswers(page, 'begin_edit');
  await row(page, 'notes.txt').dblclick();
  await expect(pane(page).getByText('여는 중: notes.txt', { exact: true })).toBeVisible();
  await answerNext(page);
  await expect(strip(page)).toBeVisible();
  for (const [code, told] of [
    ['program_not_opened', '프로그램은 서버에서 바로 열지 않습니다. 실행하려면 이 PC로 내려받으세요.'],
    ['too_large_to_edit', '100MB가 넘는 파일은 서버에서 바로 열지 않습니다. 이 PC로 내려받은 뒤 여세요.'],
    ['name_not_allowed', 'Windows에서 쓸 수 없는 이름이라 이 PC에서 열 수 없습니다.'],
  ] as const) {
    await remoteFault(page, 'begin_edit', code);
    await row(page, 'setup.exe').dblclick();
    await answerNext(page);
    await expect(pane(page).getByRole('alert')).toHaveText(told);
  }
});

test('the editor of the settings opens the files', async ({ page }) => {
  await start(page);
  await openSettings(page);
  const editors = dialog(page, '설정').getByRole('group', { name: '서버 파일을 여는 편집기', exact: true });
  await expect(editors.getByRole('radio')).toHaveCount(4);
  await expect(editors.getByRole('radio', { name: '자동' })).toBeChecked();
  await editors.getByRole('radio', { name: '메모장' }).check();
  await closeSettings(page);
  await row(page, 'notes.txt').dblclick();
  await fromMenu(page, 'deploy.sh', '연결 프로그램…');
  await expect.poll(async () => (await callsOf(page, 'begin_edit')).map(args => args!.editor)).toEqual(['notepad', 'open_with']);
});

test('a pane only tells of the edits of its own server, and the status bar of all', async ({ page }) => {
  await start(page, [{ path: NOTES, state: { kind: 'uploading' }, unsent: true }, { path: HOSTS }, { path: DEPLOY }], WINDOWS);
  await expect(text(page)).toHaveText('편집 중 2개 · notes.txt 올리는 중… · deploy.sh 저장하면 올림');
  await expect(strip(page, 2).getByRole('status')).toHaveText('편집 중 1개 · hosts 저장하면 올림');
  await expect(inStatusBar(page)).toHaveText('서버 파일 3개 편집 중');
  // Nobody is interrupted by an upload that has worked.
  await changeEdits(page, { state: { kind: 'watching' }, unsent: false, uploadedAtMs: await today(page, 17, 34) }, NOTES);
  await expect(text(page)).toHaveText('편집 중 2개 · notes.txt 17:34 올림 · deploy.sh 저장하면 올림');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await go(page, 'C:\\Files');
  await expect(strip(page)).toHaveCount(0);
  await expect(inStatusBar(page)).toBeVisible();
});

test('a file that could not be uploaded is told alone, with what can be done', async ({ page }) => {
  await start(page, [{ path: DEPLOY }, { path: NOTES }]);
  await loseServer(page, 'test-server', 'login_needed');
  await changeEdits(page, { state: { kind: 'failed', code: 'remote_disconnected' }, unsent: true }, NOTES);
  await expect(text(page)).toHaveText('편집 중 2개 · notes.txt 못 올림: 연결이 끊겼습니다. 저장한 내용은 PC에 있습니다.');
  await expect(inStatusBar(page)).toHaveText('서버 파일 2개 편집 중 · 1개 확인 필요');
  await expect(strip(page).getByRole('button')).toHaveText(['다시 연결', '편집 목록']);
  await button(page, '다시 연결').click();
  await expect.poll(() => callsOf(page, 'connect_server')).toEqual([{ name: 'test-server', how: 'ask' }]);
  // Something else is wrong now.
  await changeEdits(page, { state: { kind: 'failed', code: 'access_denied' } }, NOTES);
  await expect(strip(page).getByRole('button')).toHaveText(['올리기', '편집 목록']);
  await button(page, '올리기').click();
  await expect(text(page)).toHaveText(/^편집 중 2개 · deploy\.sh 저장하면 올림 · notes\.txt .* 올림$/);
  expect(await callsOf(page, 'upload_edit')).toEqual([{ id: 'edit-2' }]);
});

test('a folder on a server is read again when a file in it was uploaded', async ({ page }) => {
  await start(page, [{ path: NOTES }, { path: HOSTS }], `${SRV}/site`);
  const before = await remoteReads(page);
  await changeEdits(page, { uploadedAtMs: 1_798_730_000_000 }, NOTES);
  await expect.poll(async () => (await remoteReads(page)).slice(before.length)).toEqual([[SRV, false]]);
  await changeEdits(page, { uploadedAtMs: 1_798_730_000_000 }, HOSTS);
  await nothingComes(page);
  expect((await remoteReads(page)).slice(before.length)).toHaveLength(1);
});

test('when the file on the server has changed, a new name is offered first', async ({ page }) => {
  await start(page, [CONFLICT]);
  await expect(text(page)).toHaveText('편집 중 1개 · notes.txt 안 올림: 서버 파일이 그사이 바뀌었습니다.');
  await button(page, '확인').click();
  await expect(question(page).getByRole('rowheader')).toHaveText(['내가 저장한 파일', '서버의 현재 파일', '열었을 때의 파일']);
  await expect(question(page).getByRole('row', { name: /^서버의 현재 파일/ }).getByRole('cell').first()).toHaveText('2 KiB');
  // There is no VS Code on this PC.
  await expect(question(page).getByRole('button')).toHaveText(['새 이름으로 올리기', '서버 파일 덮어쓰기', '나중에']);
  await expect(question(page).getByRole('button', { name: '새 이름으로 올리기' })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(question(page)).toHaveCount(0);
  await expect(text(page)).toHaveText(/^편집 중 1개 · notes \(내 수정본\)\.txt .* 올림$/);
  expect(await callsOf(page, 'resolve_edit')).toEqual([{ id: 'edit-1', answer: 'new_name', language: 'ko' }]);
});

test('the question about two versions stays until an answer has worked', async ({ page }) => {
  await start(page, [CONFLICT], undefined, true);
  await button(page, '확인').click();
  await question(page).getByRole('button', { name: 'VS Code로 비교' }).click();
  await expect.poll(() => callsOf(page, 'compare_edit')).toEqual([{ id: 'edit-1' }]);
  await expect(question(page)).toBeVisible();
  await remoteFault(page, 'resolve_edit', 'remote_changed');
  await question(page).getByRole('button', { name: '서버 파일 덮어쓰기' }).click();
  await expect(question(page).getByRole('alert')).toHaveText('그사이 서버의 파일이 또 바뀌었습니다. 바뀐 내용을 보고 다시 고르세요.');
  await question(page).getByRole('button', { name: '나중에' }).click();
  await expect(question(page)).toHaveCount(0);
  await expect(text(page)).toContainText('안 올림');
  await remoteFault(page, 'resolve_edit');
  await button(page, '확인').click();
  await question(page).getByRole('button', { name: '서버 파일 덮어쓰기' }).click();
  await expect(question(page)).toHaveCount(0);
  expect((await callsOf(page, 'resolve_edit')).at(-1)).toEqual({ id: 'edit-1', answer: 'overwrite', language: 'ko' });
});

test('a folder in the place of the file is not replaced', async ({ page }) => {
  await start(page, [{ ...CONFLICT, state: { kind: 'conflict', server: null, blocked: true } }], undefined, true);
  await expect(text(page)).toHaveText('편집 중 1개 · notes.txt 안 올림: 서버의 그 자리에 파일이 아닌 것이 있습니다.');
  await button(page, '확인').click();
  const blocked = dialog(page, '서버의 그 자리에 파일이 아닌 것이 있습니다');
  await expect(blocked.getByRole('rowheader')).toHaveText(['내가 저장한 파일', '열었을 때의 파일']);
  await expect(blocked.getByRole('button')).toHaveText(['새 이름으로 올리기', '나중에']);
});

test('a file that is gone from the server can go there again', async ({ page }) => {
  await start(page, [{ ...CONFLICT, state: { kind: 'conflict', server: null, blocked: false } }], undefined, true);
  await button(page, '확인').click();
  const gone = dialog(page, '서버에 이 파일이 없습니다');
  await expect(gone.getByRole('rowheader')).toHaveText(['내가 저장한 파일', '열었을 때의 파일']);
  // There is nothing to compare with.
  await expect(gone.getByRole('button')).toHaveText(['새 이름으로 올리기', '원래 이름으로 올리기', '나중에']);
  // Somebody has answered it elsewhere, or it was uploaded.
  await changeEdits(page, { state: { kind: 'watching' } });
  await expect(gone).toHaveCount(0);
});

test('the list shows all edits, and ends those that are uploaded', async ({ page }) => {
  await start(page, [{ path: NOTES, uploadedAtMs: 1_798_700_000_000 }, { path: HOSTS }, { path: DEPLOY, state: { kind: 'failed', code: 'access_denied' }, unsent: true }]);
  await inStatusBar(page).click();
  const rows = allEdits(page).getByRole('listitem');
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(1)).toContainText(`hosts ${WINDOWS}`);
  await expect(rows.nth(1).getByRole('button')).toHaveText(['편집기로 열기', '편집 끝내기']);
  await expect(rows.nth(2).getByRole('button')).toHaveText(['올리기', '편집기로 열기', '변경 버리기…']);
  await rows.nth(1).getByRole('button', { name: 'hosts: 편집기로 열기' }).click();
  await expect.poll(() => callsOf(page, 'reopen_edit')).toEqual([{ id: 'edit-2', editor: 'auto' }]);
  await allEdits(page).getByRole('button', { name: '올린 편집 모두 끝내기 (2개)' }).click();
  await expect(rows).toHaveCount(1);
  expect(await callsOf(page, 'finish_edit')).toEqual([{ id: 'edit-1' }, { id: 'edit-2' }]);
  await rows.getByRole('button', { name: 'deploy.sh: 올리기' }).click();
  await expect(rows.getByRole('button')).toHaveText(['편집기로 열기', '편집 끝내기']);
  await rows.getByRole('button', { name: 'deploy.sh: 편집 끝내기' }).click();
  await expect(allEdits(page).getByText('편집 중인 서버 파일이 없습니다.')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(allEdits(page)).toHaveCount(0);
  await expect(strip(page)).toHaveCount(0);
});

test('a file that takes long to open can be given up in the list', async ({ page }) => {
  await start(page, [{ path: NOTES, state: { kind: 'opening' } }]);
  await inStatusBar(page).click();
  const opening = allEdits(page).getByRole('listitem');
  await expect(opening).toContainText('여는 중…');
  await expect(opening.getByRole('button')).toHaveText(['열기 취소']);
  await opening.getByRole('button', { name: 'notes.txt: 열기 취소' }).click();
  await expect(allEdits(page).getByText('편집 중인 서버 파일이 없습니다.')).toBeVisible();
  expect(await callsOf(page, 'cancel_edit_opening')).toEqual([{ id: 'edit-1' }]);
  // That would throw away what somebody has saved when it has just been opened.
  expect(await callsOf(page, 'discard_edit')).toEqual([]);
});

test('a file that has just opened stays open when it is given up too late', async ({ page }) => {
  await start(page, [{ path: NOTES, state: { kind: 'opening' } }]);
  await inStatusBar(page).click();
  await changeEditsUntold(page, { state: { kind: 'watching' } });
  await allEdits(page).getByRole('button', { name: 'notes.txt: 열기 취소' }).click();
  await expect(allEdits(page).getByRole('alert')).toHaveText('이미 열린 파일입니다.');
  await expect(allEdits(page).getByRole('button', { name: 'notes.txt: 편집 끝내기' })).toBeVisible();
});

test('whoever uploads a file by hand is asked what a login takes', async ({ page }) => {
  await start(page, [{ path: NOTES, state: { kind: 'failed', code: 'login_needed' }, unsent: true }]);
  await needLogin(page);
  await inStatusBar(page).click();
  const upload = allEdits(page).getByRole('button', { name: 'notes.txt: 올리기' });
  await upload.click();
  await login(page).getByRole('button', { name: '취소', exact: true }).click();
  await expect(allEdits(page).getByRole('alert')).toHaveText('올리기를 멈췄습니다.');
  expect(await wanted(page)).toEqual(['connect_server']);
  await upload.click();
  await logIn(page);
  await expect(allEdits(page).getByRole('listitem')).toContainText(/\d\d:\d\d 올림/);
  expect(await wanted(page)).toEqual(['connect_server', 'connect_server', 'upload_edit']);
});

test('whoever answers the question about two versions is asked what a login takes', async ({ page }) => {
  await start(page, [CONFLICT], undefined, true);
  await needLogin(page);
  await button(page, '확인').click();
  await question(page).getByRole('button', { name: 'VS Code로 비교' }).click();
  await logIn(page);
  await expect.poll(() => wanted(page)).toEqual(['connect_server', 'compare_edit']);
  await loseServer(page, 'test-server', 'login_needed');
  await question(page).getByRole('button', { name: '서버 파일 덮어쓰기' }).click();
  await logIn(page);
  await expect(question(page)).toHaveCount(0);
  expect(await wanted(page)).toEqual(['connect_server', 'compare_edit', 'connect_server', 'resolve_edit']);
});

test('an edit that is uploaded ends without its server', async ({ page }) => {
  await start(page, [{ path: NOTES, uploadedAtMs: 1_798_700_000_000 }]);
  await needLogin(page);
  await inStatusBar(page).click();
  await allEdits(page).getByRole('button', { name: 'notes.txt: 편집 끝내기' }).click();
  await expect(allEdits(page).getByRole('listitem')).toHaveCount(0);
  expect(await wanted(page)).toEqual(['finish_edit']);
});

test('what was saved is only thrown away after a second click', async ({ page }) => {
  await start(page, [{ path: NOTES, state: { kind: 'failed', code: 'access_denied' }, unsent: true }]);
  await button(page, '편집 목록').click();
  await allEdits(page).getByRole('button', { name: 'notes.txt: 변경 버리기…' }).click();
  const asked = allEdits(page).getByRole('group', { name: 'notes.txt의 변경 버리기', exact: true });
  await expect(asked).toContainText('PC에 저장한 내용이 사라집니다. 서버의 파일은 그대로 둡니다.');
  await expect(asked.getByRole('button', { name: '취소' })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(asked).toHaveCount(0);
  expect(await callsOf(page, 'discard_edit')).toEqual([]);
  await allEdits(page).getByRole('button', { name: 'notes.txt: 변경 버리기…' }).click();
  await asked.getByRole('button', { name: '버리기' }).click();
  await expect(allEdits(page).getByRole('listitem')).toHaveCount(0);
  expect(await callsOf(page, 'discard_edit')).toEqual([{ id: 'edit-1', version: '12 1' }]);
});

test('what was saved after the question is not thrown away with the rest', async ({ page }) => {
  await start(page, [{ path: NOTES, state: { kind: 'failed', code: 'access_denied' }, unsent: true }]);
  await button(page, '편집 목록').click();
  const discard = allEdits(page).getByRole('button', { name: 'notes.txt: 변경 버리기…' }), asked = allEdits(page).getByRole('group', { name: 'notes.txt의 변경 버리기', exact: true });
  await discard.click();
  await expect(asked).toBeVisible();
  // The window hears of the save while the question is open.
  await changeEdits(page, { version: '20 2' });
  await asked.getByRole('button', { name: '버리기' }).click();
  await expect(allEdits(page).getByRole('alert')).toHaveText('그사이 이 파일이 다시 저장되어 버리지 않았습니다.');
  await expect(asked).toHaveCount(0);
  // And once more, before it has heard of it.
  await changeEditsUntold(page, { version: '30 3' });
  await discard.click();
  await asked.getByRole('button', { name: '버리기' }).click();
  await expect(allEdits(page).getByRole('alert')).toBeVisible();
  await discard.click();
  await asked.getByRole('button', { name: '버리기' }).click();
  await expect(allEdits(page).getByRole('listitem')).toHaveCount(0);
  expect((await callsOf(page, 'discard_edit')).map(args => args!.version)).toEqual(['12 1', '20 2', '30 3']);
});

test('a file that a program keeps is told as not uploaded', async ({ page }) => {
  await start(page, [{ path: DEPLOY }, { path: NOTES, uploadedAtMs: 1_798_700_000_000, unsent: true, held: true }]);
  await expect(text(page)).toHaveText('편집 중 2개 · notes.txt 아직 못 올림: 다른 프로그램이 파일을 잡고 있습니다. 그 프로그램에서 파일을 닫으면 올라갑니다. 저장한 내용은 PC에 있습니다.');
  await expect(inStatusBar(page)).toHaveText('서버 파일 2개 편집 중 · 1개 확인 필요');
  // It goes by itself once the program lets go of it.
  await expect(strip(page).getByRole('button')).toHaveText(['편집 목록']);
});

test('after an update that failed nothing is offered that cannot work', async ({ page }) => {
  await start(page, [{ path: NOTES, state: { kind: 'failed', code: 'worker_unavailable' }, unsent: true }]);
  await expect(text(page)).toHaveText('편집 중 1개 · notes.txt 앱을 다시 켜야 올라갑니다. 저장한 내용은 PC에 있습니다.');
  await expect(strip(page).getByRole('button')).toHaveText(['편집 목록']);
  await button(page, '편집 목록').click();
  await expect(allEdits(page).getByRole('listitem').getByRole('button')).toHaveText(['편집기로 열기', '변경 버리기…']);
  await page.keyboard.press('Escape');
  await page.evaluate(() => Reflect.get(window, 'p3OperationClose')('edits_unsent'));
  await expect(closing(page).getByRole('listitem')).toHaveCount(1);
  await expect(closing(page).getByRole('button', { name: '올리고 종료', exact: true })).toBeDisabled();
  await expect(closing(page).getByRole('button', { name: '그대로 두고 종료' })).toBeEnabled();
});

test('a file whose changes were thrown away is not told to be uploaded', async ({ page }) => {
  await start(page, [{ path: NOTES, state: { kind: 'failed', code: 'access_denied' }, unsent: true }]);
  await button(page, '편집 목록').click();
  await allEdits(page).getByRole('button', { name: 'notes.txt: 올리기' }).click();
  // It is still edited. What is saved in it next does not get there.
  await expect(allEdits(page).getByRole('button', { name: 'notes.txt: 편집 끝내기' })).toBeVisible();
  await changeEdits(page, { state: { kind: 'failed', code: 'access_denied' }, unsent: true });
  await allEdits(page).getByRole('button', { name: 'notes.txt: 변경 버리기…' }).click();
  await allEdits(page).getByRole('button', { name: '버리기', exact: true }).click();
  await expect(allEdits(page).getByRole('listitem')).toHaveCount(0);
  await expect(allEdits(page)).not.toContainText('올렸습니다');
});

test('the only whole copy of a file is not thrown away unasked', async ({ page }) => {
  // Something else has gone wrong since it was broken.
  await start(page, [{ path: NOTES, state: { kind: 'failed', code: 'remote_disconnected' }, unsent: true, broken: true }]);
  await button(page, '편집 목록').click();
  await expect(allEdits(page).getByRole('listitem')).toContainText('서버의 파일은 덜 써진 상태입니다.');
  await allEdits(page).getByRole('button', { name: 'notes.txt: 변경 버리기…' }).click();
  await expect(allEdits(page).getByRole('group')).toContainText('서버의 파일이 덜 써진 상태입니다. PC에 저장한 내용을 버리면 온전하게 되돌릴 수 없습니다.');
});

test('what the run before could not upload is shown once at the start', async ({ page }) => {
  await start(page, [LEFTOVER, { ...LEFTOVER, path: HOSTS }]);
  await expect(allEdits(page)).toContainText('저장했지만 서버에 올라가지 않은 파일이 있습니다. 올리거나 버리세요.');
  await expect(allEdits(page).getByRole('listitem').first()).toContainText('안 올림: 저장한 내용이 PC에만 있습니다.');
  await expect(allEdits(page).getByRole('button', { name: '닫기', exact: true })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(allEdits(page)).toHaveCount(0);
  await expect(inStatusBar(page)).toHaveText('서버 파일 2개 편집 중 · 2개 확인 필요');
  await changeEdits(page, {});
  await nothingComes(page);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  // Opening the file shows it again, and no editor.
  await go(page, SRV);
  await row(page, 'deploy.sh').dblclick();
  await allEdits(page).getByRole('button', { name: 'deploy.sh: 올리기' }).click();
  await expect(allEdits(page).getByRole('listitem')).toHaveCount(1);
  // Its row is gone, with the button that was clicked.
  await expect(allEdits(page).getByText('deploy.sh: 서버에 올렸습니다.', { exact: true })).toBeVisible();
  await expect(allEdits(page).getByRole('button', { name: '닫기', exact: true })).toBeFocused();
});

test('a copy that an editor makes again after the start is told without a question', async ({ page }) => {
  await open(page, { edited: true });
  await go(page, SRV);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(inStatusBar(page)).toHaveCount(0);
  await addEdit(page, LEFTOVER);
  await expect(inStatusBar(page)).toHaveText('서버 파일 1개 편집 중 · 1개 확인 필요');
  await expect(text(page)).toHaveText('편집 중 1개 · deploy.sh 안 올림: 저장한 내용이 PC에만 있습니다.');
  await nothingComes(page);
  await expect(page.getByRole('dialog')).toHaveCount(0);
});

test('a file that the app has no record of is shown and not removed', async ({ page }) => {
  await open(page, { lost: [LOST] });
  const file = allEdits(page).getByRole('listitem');
  await expect(file).toContainText('todo.txt');
  await expect(file).toContainText('기록이 없어 어느 서버의 파일인지 알 수 없습니다. 열어서 필요한 내용을 다른 곳에 저장하거나 버리세요.');
  await expect(inStatusBar(page)).toHaveText('서버 파일 1개 편집 중 · 1개 확인 필요');
  await expect(file.getByRole('button')).toHaveText(['편집기로 열기', '버리기…']);
  await file.getByRole('button', { name: 'todo.txt: 편집기로 열기' }).click();
  await expect.poll(() => callsOf(page, 'reopen_edit')).toEqual([{ id: LOST.id, editor: 'auto' }]);
  await file.getByRole('button', { name: 'todo.txt: 버리기…' }).click();
  const asked = allEdits(page).getByRole('group', { name: 'todo.txt의 변경 버리기', exact: true });
  await expect(asked).toContainText('이 파일이 PC에서 사라집니다.');
  await asked.getByRole('button', { name: '버리기', exact: true }).click();
  await expect(allEdits(page).getByText('편집 중인 서버 파일이 없습니다.')).toBeVisible();
  expect(await callsOf(page, 'discard_edit')).toEqual([{ id: LOST.id, version: LOST.version }]);
  await page.keyboard.press('Escape');
  await expect(inStatusBar(page)).toHaveCount(0);
});

test('a list that cannot be read is told, and not taken for an empty one', async ({ page }) => {
  await open(page, { edits: [{ path: NOTES }], faults: { list_edits: 'newer_data' } });
  await expect(allEdits(page).getByRole('alert')).toHaveText('편집하던 파일의 목록을 읽을 수 없습니다. 더 새로운 ProjectPane이 만든 것이면 ProjectPane을 업데이트하세요. 저장한 파일은 이 PC에 그대로 있습니다.');
  await expect(allEdits(page)).not.toContainText('편집 중인 서버 파일이 없습니다.');
  await page.keyboard.press('Escape');
  await expect(inStatusBar(page)).toHaveText('서버 파일 편집 목록을 읽을 수 없음');
  // The list is read again when it is opened.
  await remoteFault(page, 'list_edits');
  await inStatusBar(page).click();
  await expect(allEdits(page).getByRole('listitem')).toContainText('notes.txt');
  await expect(allEdits(page).getByRole('alert')).toHaveCount(0);
  await expect(inStatusBar(page)).toHaveText('서버 파일 1개 편집 중');
});

test('a start without anything left asks only once and shows nothing', async ({ page }) => {
  await start(page);
  await nothingComes(page);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  expect(await page.evaluate(() => (Reflect.get(window, 'remote').calls as [string][]).filter(([command]) => command === 'list_edits').length)).toBe(1);
});

test('closing asks when something that was saved is not on a server', async ({ page }) => {
  await start(page, [{ path: NOTES, state: { kind: 'failed', code: 'remote_disconnected' }, unsent: true }, { path: DEPLOY }, { path: HOSTS, unsent: true }]);
  await page.evaluate(() => Reflect.get(window, 'p3OperationClose')('edits_unsent'));
  const rows = closing(page).getByRole('listitem'), upload = closing(page).getByRole('button', { name: '올리고 종료', exact: true });
  await expect(rows).toHaveText(['notes.txt 못 올림: 연결이 끊겼습니다. 저장한 내용은 PC에 있습니다.', 'hosts 곧 올림']);
  await expect(closing(page)).toContainText('그대로 두고 종료하면 다음에 앱을 켤 때 목록이 나오고, 거기서 올리거나 버릴 수 있습니다.');
  await expect(closing(page).getByRole('button')).toHaveText(['올리고 종료', '그대로 두고 종료', '편집 목록 보기']);
  await expect(closing(page).getByRole('button', { name: '편집 목록 보기' })).toBeFocused();
  await upload.click();
  await expect.poll(() => choices(page)).toEqual(['upload_edits']);
  // The core uploads, and nobody has to wait for that.
  await changeEdits(page, { state: { kind: 'uploading' } }, NOTES);
  await expect(upload).toBeDisabled();
  await expect(closing(page).getByRole('button', { name: '그대로 두고 종료' })).toBeEnabled();
  await changeEdits(page, { state: { kind: 'watching' }, unsent: false, uploadedAtMs: await today(page, 9, 5) }, HOSTS);
  await changeEdits(page, { state: { kind: 'failed', code: 'access_denied' } }, NOTES);
  await expect(rows).toHaveText([/^notes\.txt 못 올림/, 'hosts 09:05 올림']);
  await expect(upload).toBeEnabled();
  await closing(page).getByRole('button', { name: '그대로 두고 종료' }).click();
  await expect.poll(() => choices(page)).toEqual(['upload_edits', 'leave_edits']);
});

test('closing only asks about what was saved in this run, as the core does', async ({ page }) => {
  // The last upload of `deploy.sh` has not worked, and it is still from the run before.
  const left: RemoteEdit = { path: DEPLOY, state: { kind: 'failed', code: 'access_denied' }, unsent: true, leftover: true };
  await start(page, [left, { path: NOTES }, { path: HOSTS, state: { kind: 'opening' }, unsent: true }]);
  // The window has not heard yet that something was saved.
  await changeEditsUntold(page, { unsent: true }, NOTES);
  await page.evaluate(() => Reflect.get(window, 'p3OperationClose')('edits_unsent'));
  await expect(closing(page).getByRole('listitem')).toHaveText(['notes.txt 곧 올림']);
});

test('closing asks what the logins take for what is uploaded then', async ({ page }) => {
  const failed = { state: { kind: 'failed', code: 'login_needed' }, unsent: true } as const;
  await start(page, [{ path: NOTES, ...failed }, { path: DEPLOY, ...failed }, { path: HOSTS, unsent: true }]);
  await needLogin(page);
  await page.evaluate(() => Reflect.get(window, 'p3OperationClose')('edits_unsent'));
  await closing(page).getByRole('button', { name: '올리고 종료', exact: true }).click();
  // What can go by itself does not wait for that.
  await expect.poll(() => choices(page)).toEqual(['upload_edits']);
  await logIn(page);
  // The core uploads the others when the server is there.
  expect(await callsOf(page, 'connect_server')).toEqual([{ name: 'test-server', how: 'ask' }]);
  await expect(closing(page)).toBeVisible();
});

test('the window stays open to look at what was not uploaded', async ({ page }) => {
  await start(page, [CONFLICT]);
  await page.evaluate(() => Reflect.get(window, 'p3OperationClose')('edits_unsent'));
  await page.keyboard.press('Enter');
  await expect(closing(page)).toHaveCount(0);
  await expect(allEdits(page).getByRole('listitem')).toHaveCount(1);
  expect(await choices(page)).toEqual(['continue']);
  await page.keyboard.press('Escape');
  // Escape only keeps the window.
  await page.evaluate(() => Reflect.get(window, 'p3OperationClose')('edits_unsent'));
  await expect(closing(page)).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(closing(page)).toHaveCount(0);
  await nothingComes(page);
  await expect(allEdits(page)).toHaveCount(0);
  await expect.poll(() => choices(page)).toEqual(['continue', 'continue']);
});

test('the strip keeps its buttons in sight in a narrow pane', async ({ page }) => {
  await page.setViewportSize({ width: 800, height: 560 });
  const long = `${SRV}/${'아주 긴 이름의 설정 파일 '.repeat(5)}.conf`;
  await start(page, [{ path: long, state: { kind: 'failed', code: 'partly_written' }, unsent: true, broken: true }, { path: NOTES }]);
  const around = (await pane(page).boundingBox())!, inside = (await button(page, '편집 목록').boundingBox())!;
  expect(inside.x + inside.width).toBeLessThanOrEqual(around.x + around.width);
  expect((await strip(page).boundingBox())!.height).toBeLessThanOrEqual(28);
  await expect(text(page)).toHaveAttribute('title', new RegExp('원래 파일에 직접 쓰다가 멈춰'));
});
