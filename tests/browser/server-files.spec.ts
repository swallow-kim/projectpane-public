import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { answerNext, callsOf, changeFolder, endJobs, goOn, holdAnswers, holdReadings, installRemote, nothingComes, nothingRefused, pickedFolder, remoteCalls, remoteFault, remoteFile, remoteFolder, remoteReads, type RemoteWorld } from './remote-fixture';

// What can be done with the files on a server besides copying them. The core is a mock.
const SRV = 'sftp://test-server/srv', FILES = 'C:\\Files', WINDOWS = 'sftp://windows-server/C:/Users';
const LOCKED = { ...remoteFile('깨진\uFFFD.txt', 0o644, { locked: true }), id: 'r-ff2e747874' };
const WORLD: RemoteWorld = {
  list: [{ name: 'test-server', state: 'connected' }, { name: 'windows-server', state: 'connected' }],
  folders: {
    [SRV]: [remoteFolder('site'), remoteFile('deploy.sh', 0o755), remoteFile('latest', 0o777, { link: true }), remoteFile('notes.txt', 0o644), remoteFile('secret.key', 0o600), LOCKED],
    [`${SRV}/site`]: [remoteFile('index.html'), remoteFile('style.css')],
    [WINDOWS]: [remoteFolder('deploy')],
  },
};

const pane = (page: Page, number = 1) => page.getByRole('region', { name: `패널 ${number}`, exact: true });
const list = (page: Page, number = 1) => page.getByRole('listbox', { name: `패널 ${number} 파일 목록`, exact: true });
const row = (page: Page, name: string) => list(page).getByRole('option').filter({ has: page.getByTitle(name, { exact: true }) });
const told = (page: Page) => page.locator('.transfer-status');
const items = (page: Page) => page.getByRole('menuitem');
const button = (page: Page, name: string) => pane(page).getByRole('group', { name: '패널 1 파일 작업', exact: true }).getByRole('button', { name, exact: true });
const dialog = (page: Page, name: string) => page.getByRole('dialog', { name, exact: true });
/** What was asked of the core about files on servers. */
const asked = async (page: Page) => (await remoteCalls(page)).map(([command]) => command).filter(command => /transfer|^remote_/.test(command));

async function go(page: Page, path: string, number = 1) {
  const address = page.getByRole('textbox', { name: `패널 ${number} 주소`, exact: true });
  await address.fill(path);
  await address.press('Enter');
  await expect(address).toHaveValue(path);
  await expect(list(page, number)).toHaveAttribute('aria-busy', 'false');
}
async function start(page: Page, folder = SRV, beside = FILES, folders: RemoteWorld['folders'] = {}) {
  await installOperations(page);
  await installRemote(page, { ...WORLD, folders: { ...WORLD.folders, ...folders } });
  await page.goto('/');
  await pane(page, 2).locator('[role="tab"][data-source="real"]').click();
  await go(page, beside, 2);
  await go(page, folder);
}
async function choose(page: Page, first: string, ...more: string[]) {
  await row(page, first).click();
  for (const name of more) await row(page, name).click({ modifiers: ['Control'] });
}
const openMenu = (page: Page, name: string) => row(page, name).click({ button: 'right' });
async function fromMenu(page: Page, name: string, item: string | RegExp) {
  await openMenu(page, name);
  await items(page).filter({ hasText: item }).click();
}

test.afterEach(nothingRefused);

test('the menu has what can be done on a server', async ({ page }) => {
  await start(page);
  const shown = ['옆 패널로 내려받기', '다른 폴더로 내려받기…', '여기서 SSH 터미널 열기', /^복사/, /^잘라내기/, /^붙여넣기/, /^서버 경로 복사/, /^이름 변경/, '권한 바꾸기…', /^서버에서 영구 삭제…/, '새 폴더', '새 파일', '새로 고침'];
  await openMenu(page, 'site');
  await expect(items(page)).toHaveText(['열기', ...shown]);
  for (const item of await items(page).all()) await expect(item).toBeEnabled();
  await page.keyboard.press('Escape');
  await openMenu(page, 'notes.txt');
  await expect(items(page)).toHaveText(['편집 (저장하면 올림)', '연결 프로그램…', ...shown]);
  await page.keyboard.press('Escape');
  await list(page).click({ button: 'right', position: { x: 200, y: 220 } });
  await expect(items(page)).toHaveText(['여기서 SSH 터미널 열기', /^붙여넣기/, '새 폴더', '새 파일', '새로 고침']);
  await page.keyboard.press('Escape');
  // OpenSSH for Windows has no such permissions.
  await go(page, WINDOWS);
  await openMenu(page, 'deploy');
  await expect(items(page)).toHaveText(['열기', ...shown.filter(item => item !== '권한 바꾸기…')]);
});

test('the buttons below the list work on a server', async ({ page }) => {
  await start(page);
  const some = ['패널 1 이름 변경', '복사', '잘라내기', '패널 1 서버에서 영구 삭제'], always = ['패널 1 새 폴더', '패널 1 새 파일', '붙여넣기'];
  const can = async (names: readonly string[], enabled: boolean) => { for (const name of names) await expect(button(page, name), name).toBeEnabled({ enabled }); };
  await can(always, true);
  await can(some, false);
  await choose(page, 'notes.txt');
  await can([...always, ...some], true);
  await choose(page, 'notes.txt', 'site');
  await can(['패널 1 이름 변경'], false);
  await can(some.slice(1), true);
  // No path can hold this name.
  await choose(page, LOCKED.name);
  await can(some, false);
  // What another program has copied.
  await button(page, '붙여넣기').click();
  await expect(told(page)).toContainText('올리기 작업 1개 시작.');
});

test('nothing is done with an item whose name cannot be part of a path', async ({ page }) => {
  await start(page);
  await openMenu(page, LOCKED.name);
  await expect(items(page).and(page.locator(':disabled'))).toHaveText(['옆 패널로 내려받기', '다른 폴더로 내려받기…', /^복사/, /^잘라내기/, /^이름 변경/, '권한 바꾸기…', /^서버에서 영구 삭제…/]);
  await page.keyboard.press('Escape');
  for (const key of ['F2', 'Delete', 'Shift+Delete']) await page.keyboard.press(key);
  await expect(page.getByRole('textbox', { name: '새 이름' })).toHaveCount(0);
  // Among others it is told, but not for a mere click.
  const reason = pane(page).getByText('경로로 쓸 수 없는 이름이 있어 실행하지 않았습니다. 그 항목을 빼고 다시 시도하세요.');
  await choose(page, 'notes.txt', LOCKED.name);
  await nothingComes(page);
  await expect(reason).toHaveCount(0);
  await page.keyboard.press('Delete');
  await expect(reason).toBeVisible();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  expect(await asked(page)).toEqual([]);
});

test('an item whose name cannot be part of a path cannot be dragged', async ({ page }) => {
  await start(page);
  const reason = pane(page).getByText('경로로 쓸 수 없는 이름이 있어 실행하지 않았습니다.');
  const from = (await row(page, LOCKED.name).boundingBox())!, to = (await list(page, 2).boundingBox())!;
  await page.mouse.move(from.x + 30, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + 33, from.y + from.height / 2);
  await nothingComes(page);
  await expect(reason).toHaveCount(0);
  await page.mouse.move(from.x + 60, from.y + from.height / 2, { steps: 3 });
  await expect(reason).toBeVisible();
  await page.mouse.move(to.x + to.width / 2, to.y + to.height - 20, { steps: 4 });
  await page.mouse.up();
  expect(await asked(page)).toEqual([]);
});

test('items are downloaded to the pane beside or to a folder that is picked', async ({ page }) => {
  await start(page);
  await fromMenu(page, 'site', '옆 패널로 내려받기');
  await expect(told(page)).toContainText('내려받기 작업 1개 시작.');
  await fromMenu(page, 'site', '다른 폴더로 내려받기…');
  await expect.poll(() => callsOf(page, 'pick_folder')).toEqual([{ start: FILES, title: '내려받을 폴더 선택' }]);
  await expect(page.getByRole('menu')).toHaveCount(0);
  expect(await callsOf(page, 'plan_transfer')).toHaveLength(1);
  await pickedFolder(page, 'D:\\받은 파일');
  await fromMenu(page, 'site', '다른 폴더로 내려받기…');
  await expect.poll(async () => (await callsOf(page, 'plan_transfer')).map(args => args!.target)).toEqual([FILES, 'D:\\받은 파일']);
  expect(await callsOf(page, 'plan_transfer')).toMatchObject([{ items: { folder: SRV, names: ['site'] } }, { items: { folder: SRV, names: ['site'] } }]);
  await remoteFault(page, 'pick_folder', 'io_error');
  await fromMenu(page, 'site', '다른 폴더로 내려받기…');
  await expect(page.getByRole('alert')).toContainText('폴더 선택 창을 열지 못했습니다.');
});

test('a download to the pane beside goes to the folder that was there', async ({ page }) => {
  await start(page);
  await choose(page, 'site');
  await holdReadings(page);
  await list(page).press('F5');
  await expect(list(page)).toHaveAttribute('aria-busy', 'true');
  await fromMenu(page, 'site', '옆 패널로 내려받기');
  await expect(pane(page)).toContainText('실행 대기 중: 옆 패널로 내려받기');
  await go(page, 'C:\\Other', 2);
  await goOn(page);
  await expect(pane(page).getByRole('alert')).toContainText('목록이나 선택이 바뀌어 요청한 작업을 실행하지 않았습니다. 다시 시도하세요.');
  expect(await asked(page)).toEqual([]);
});

test('the pane beside has to show a folder of this PC', async ({ page }) => {
  await start(page, SRV, `${SRV}/site`);
  const beside = items(page).filter({ hasText: '옆 패널로 내려받기' });
  await openMenu(page, 'site');
  await expect(beside).toBeDisabled();
  await expect(beside).toHaveAttribute('title', '옆 패널에 이 PC의 폴더를 열면 쓸 수 있습니다.');
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: '1패널', exact: true }).click();
  await openMenu(page, 'site');
  await expect(beside).toBeDisabled();
});

test('a new folder and a new file are made on the server', async ({ page }) => {
  await start(page);
  await button(page, '패널 1 새 폴더').click();
  const folder = dialog(page, '새 폴더'), name = folder.getByRole('textbox', { name: '새 이름', exact: true });
  await expect(folder).toContainText(SRV);
  await expect(name).toBeFocused();
  await name.press('Enter');
  await name.fill('site');
  await name.press('Enter');
  await expect(folder.getByRole('alert')).toContainText('같은 이름의 항목이 이미 있습니다.');
  await name.fill('a/b');
  await expect(folder.getByRole('alert')).toHaveCount(0);
  await name.press('Enter');
  await expect(folder.getByRole('alert')).toContainText('쓸 수 없는 이름입니다.');
  await name.fill('사진');
  const reads = (await remoteReads(page)).length;
  await name.press('Enter');
  await expect(folder).toHaveCount(0);
  await expect(row(page, '사진')).toHaveAttribute('aria-selected', 'true');
  expect(await remoteReads(page)).toHaveLength(reads + 1);

  await fromMenu(page, 'site', '새 파일');
  const file = dialog(page, '새 파일'), field = file.getByRole('textbox', { name: '파일 이름', exact: true });
  await expect(field).toHaveValue('새 텍스트 문서.txt');
  // The extension stays when the suggested name is typed over.
  await page.keyboard.type('할 일');
  await file.getByRole('button', { name: '만들기', exact: true }).click();
  await expect(row(page, '할 일.txt')).toHaveAttribute('aria-selected', 'true');
  expect((await callsOf(page, 'remote_create')).map(args => [args!.folder, args!.name, args!.kind])).toEqual([[SRV, 'site', 'folder'], [SRV, 'a/b', 'folder'], [SRV, '사진', 'folder'], [SRV, '할 일.txt', 'file']]);
});

test('a name is changed in the list', async ({ page }) => {
  await start(page);
  await choose(page, 'notes.txt');
  await page.keyboard.press('F2');
  const field = pane(page).getByRole('textbox', { name: '새 이름', exact: true });
  await expect(field).toHaveValue('notes.txt');
  await field.fill('site');
  await field.press('Enter');
  await expect(pane(page).getByRole('alert')).toContainText('같은 이름의 항목이 이미 있습니다.');
  // An ending says little on a server, and neither do the names Windows keeps for itself.
  await field.fill('aux.md');
  const reads = (await remoteReads(page)).length;
  await field.press('Enter');
  await expect(field).toHaveCount(0);
  await expect(row(page, 'aux.md')).toHaveAttribute('aria-selected', 'true');
  await expect(list(page)).toBeFocused();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  expect(await remoteReads(page)).toHaveLength(reads + 1);
  expect(await callsOf(page, 'remote_rename')).toEqual([{ folder: SRV, name: 'notes.txt', newName: 'site' }, { folder: SRV, name: 'notes.txt', newName: 'aux.md' }]);
  // A link and a folder have names like files.
  await choose(page, 'latest');
  await button(page, '패널 1 이름 변경').click();
  await field.fill('newest');
  await field.press('Enter');
  await expect(row(page, 'newest')).toHaveAttribute('aria-selected', 'true');
});

test('names that look like paths of Windows are those of the server', async ({ page }) => {
  const top = 'sftp://test-server/', users = `${top}C:\\Users`, address = page.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await start(page, top, FILES, {
    [top]: [remoteFolder('C:\\Users'), remoteFile('C:\\..\\report'), remoteFile('report')],
    [users]: [remoteFile('inside.txt')], [`${top}C:/Users`]: [remoteFile('windows.txt')],
  });
  await row(page, 'C:\\Users').dblclick();
  await expect(row(page, 'inside.txt')).toBeVisible();
  // Nobody has edited this address.
  await address.press('Enter');
  await expect.poll(() => remoteReads(page)).toEqual([[top, true], [users, true], [users, true]]);
  await expect(address).toHaveValue(users);
  await list(page).press('Alt+ArrowUp');
  await expect(row(page, 'C:\\Users')).toHaveAttribute('aria-selected', 'true');

  // The one beside it has the name that Windows would make of this one.
  await choose(page, 'C:\\..\\report');
  await page.keyboard.press('F2');
  const field = pane(page).getByRole('textbox', { name: '새 이름', exact: true });
  await field.fill('old');
  await field.press('Enter');
  await expect(row(page, 'old')).toHaveAttribute('aria-selected', 'true');
  await expect(row(page, 'report')).toBeVisible();
  expect(await callsOf(page, 'remote_rename')).toEqual([{ folder: top, name: 'C:\\..\\report', newName: 'old' }]);

  // Somebody who types such a path means the folders of Windows.
  await address.fill('/C:\\Users');
  await address.press('Enter');
  await expect(address).toHaveValue(`${top}C:/Users`);
  await expect(row(page, 'windows.txt')).toBeVisible();
});

test('an answer about a name leaves the next one alone, and says what it is about', async ({ page }) => {
  await start(page);
  await holdAnswers(page, 'remote_rename');
  const field = pane(page).getByRole('textbox', { name: '새 이름', exact: true });
  const change = async (name: string, to: string) => {
    await choose(page, name);
    await page.keyboard.press('F2');
    await expect(field).toHaveValue(name);
    await field.fill(to);
  };
  await change('notes.txt', 'memo.txt');
  await field.press('Enter');
  await change('deploy.sh', 'run.sh');
  await answerNext(page);
  await expect(row(page, 'memo.txt')).toBeVisible();
  await expect(field).toHaveValue('run.sh');
  await expect(field).toBeFocused();
  await field.press('Enter');
  await answerNext(page);
  await expect(row(page, 'run.sh')).toHaveAttribute('aria-selected', 'true');
  await expect(pane(page).getByRole('alert')).toHaveCount(0);

  // This one is refused when another item has the focus already.
  await change('memo.txt', 'site');
  await field.press('Enter');
  await choose(page, 'secret.key');
  await answerNext(page);
  await expect(pane(page).getByRole('alert')).toContainText('memo.txt: 같은 이름의 항목이 이미 있습니다.');
});

test('a name is changed in a dialog when the setting says so', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('projectpane.pref.rename', JSON.stringify('dialog')));
  await start(page);
  await fromMenu(page, 'notes.txt', '이름 변경');
  const rename = dialog(page, '이름 변경'), field = rename.getByRole('textbox', { name: '새 이름', exact: true });
  await expect(field).toHaveValue('notes.txt');
  await page.keyboard.type('메모');
  await remoteFault(page, 'remote_rename', 'access_denied');
  await rename.getByRole('button', { name: '이름 변경', exact: true }).click();
  await expect(rename.getByRole('alert')).toContainText('권한이 없어 처리하지 못했습니다.');
  await remoteFault(page, 'remote_rename');
  await field.press('Enter');
  await expect(rename).toHaveCount(0);
  await expect(row(page, '메모.txt')).toHaveAttribute('aria-selected', 'true');
});

test('deleting on a server always asks first', async ({ page }) => {
  await start(page);
  await choose(page, 'site', 'notes.txt');
  const remove = dialog(page, '서버에서 영구 삭제');
  for (const open of [
    () => list(page).press('Delete'), () => list(page).press('Shift+Delete'), () => fromMenu(page, 'site', '서버에서 영구 삭제…'), () => button(page, '패널 1 서버에서 영구 삭제').click(),
  ]) {
    await open();
    await expect(remove).toContainText('선택한 2개 항목과 폴더 안의 모든 항목을 지웁니다. 서버에는 휴지통이 없습니다. 지운 항목은 되돌릴 수 없습니다.');
    await expect(remove.locator('.operation-paths')).toContainText('site');
    await expect(remove.locator('.operation-paths')).toContainText('notes.txt');
    await expect(remove.getByRole('button', { name: '취소', exact: true })).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(remove).toHaveCount(0);
  }
  expect(await asked(page)).toEqual([]);

  await list(page).press('Delete');
  await remoteFault(page, 'remote_delete', 'protected_folder');
  await remove.getByRole('button', { name: '영구 삭제', exact: true }).click();
  await expect(remove.getByRole('alert')).toContainText('서버의 맨 위 폴더');
  await remoteFault(page, 'remote_delete');
  await remove.getByRole('button', { name: '영구 삭제', exact: true }).click();
  await expect(remove).toHaveCount(0);
  await expect(told(page)).toContainText('영구 삭제 작업 2개 시작.');
  await expect(row(page, 'site')).toBeVisible();
  await endJobs(page);
  await expect(row(page, 'site')).toHaveCount(0);
  await expect(row(page, 'notes.txt')).toHaveCount(0);
  expect((await callsOf(page, 'remote_delete')).at(-1)).toEqual({ id: expect.any(String), items: { folder: SRV, names: ['site', 'notes.txt'], kinds: ['folder', 'file'] } });
});

test('what is to be deleted is what the list showed when it was asked about', async ({ page }) => {
  await start(page, SRV, FILES, { [SRV]: [remoteFolder('current', 0o777, { link: true }), remoteFolder('site'), remoteFile('latest', 0o777, { link: true }), remoteFile('notes.txt')] });
  await list(page).press('Control+a');
  await list(page).press('Delete');
  const remove = dialog(page, '서버에서 영구 삭제');
  await expect(remove).toContainText('선택한 4개 항목');
  // Meanwhile a link takes the place of the folder. The core can only notice that when it is told what was shown.
  await changeFolder(page, SRV, ['current', 'site', 'latest', 'notes.txt'].map(name => remoteFolder(name, 0o777, { link: true })));
  await remove.getByRole('button', { name: '영구 삭제', exact: true }).click();
  await expect.poll(() => callsOf(page, 'remote_delete')).toEqual([{ id: expect.any(String), items: { folder: SRV, names: ['current', 'site', 'latest', 'notes.txt'], kinds: ['link', 'folder', 'link', 'file'] } }]);
});

test('Del asks for the same while the folder is still read', async ({ page }) => {
  await start(page);
  await holdReadings(page);
  await row(page, 'site').dblclick();
  await expect(page.getByRole('textbox', { name: '패널 1 주소', exact: true })).toHaveValue(`${SRV}/site`);
  await page.keyboard.press('Control+a');
  await page.keyboard.press('Delete');
  await goOn(page);
  await expect(dialog(page, '서버에서 영구 삭제')).toContainText('선택한 2개 항목');
  await expect(dialog(page, '서버에서 영구 삭제')).toContainText('style.css');
});

const box = (page: Page, who: string, what: string) => dialog(page, '권한 바꾸기').getByRole('checkbox', { name: `${who} ${what}`, exact: true });
const change = (page: Page) => dialog(page, '권한 바꾸기').getByRole('button', { name: '바꾸기', exact: true });
const digits = (page: Page) => dialog(page, '권한 바꾸기').getByRole('textbox', { name: '숫자로', exact: true });
const note = (page: Page) => dialog(page, '권한 바꾸기').getByText('0부터 7까지의 숫자 세 자리로 입력하세요. setuid, setgid, sticky는 여기서 바꿀 수 없습니다.');
const inBetween = (page: Page, who: string, what: string) => box(page, who, what).evaluate((input: HTMLInputElement) => input.indeterminate);

test('permissions that differ stay as they are unless somebody changes them', async ({ page }) => {
  await start(page);
  await choose(page, 'notes.txt', 'secret.key');
  await fromMenu(page, 'notes.txt', '권한 바꾸기…');
  await expect(dialog(page, '권한 바꾸기')).toContainText('notes.txt 외 1개');
  await expect(box(page, '소유자', '읽기')).toBeChecked();
  await expect(box(page, '소유자', '쓰기')).toBeChecked();
  await expect(box(page, '소유자', '실행')).not.toBeChecked();
  expect([await inBetween(page, '소유자', '실행'), await inBetween(page, '그룹', '읽기'), await inBetween(page, '그 외', '읽기'), await inBetween(page, '그 외', '쓰기')]).toEqual([false, true, true, false]);
  await expect(digits(page)).toHaveValue('');
  await expect(change(page)).toHaveAttribute('aria-disabled', 'true');
  await change(page).click({ force: true });
  expect(await asked(page)).toEqual([]);

  await box(page, '소유자', '실행').click();
  // On, off, and as it was.
  for (let times = 0; times < 3; times++) await box(page, '그룹', '읽기').click();
  expect(await inBetween(page, '그룹', '읽기')).toBe(true);
  await change(page).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(told(page)).toContainText('권한 바꾸기 작업 2개 시작.');
  expect(await callsOf(page, 'remote_set_mode')).toEqual([{ id: expect.any(String), items: { folder: SRV, names: ['notes.txt', 'secret.key'], kinds: ['file', 'file'] }, change: { set: 0o100, clear: 0 }, recursive: false }]);
  await endJobs(page);
  await expect(row(page, 'notes.txt')).toContainText('rwxr--r--');
  await expect(row(page, 'secret.key')).toContainText('rwx------');
});

test('permissions can be typed as a number of three octal digits', async ({ page }) => {
  await start(page);
  await fromMenu(page, 'notes.txt', '권한 바꾸기…');
  await expect(digits(page)).toHaveValue('644');
  await digits(page).fill('');
  await expect(change(page)).toHaveAttribute('aria-disabled', 'true');
  await digits(page).pressSequentially('75');
  await expect(change(page)).toHaveAttribute('aria-disabled', 'true');
  // Whoever is still typing is only told when that is to be applied.
  await expect(note(page)).toHaveCount(0);
  await digits(page).press('Enter');
  await expect(note(page)).toBeVisible();
  await digits(page).pressSequentially('5');
  await expect(note(page)).toHaveCount(0);
  await expect(change(page)).not.toHaveAttribute('aria-disabled');
  // The special bits are not changed here.
  await digits(page).pressSequentially('1');
  await expect(digits(page)).toHaveValue('7551');
  await expect(note(page)).toBeVisible();
  await expect(change(page)).toHaveAttribute('aria-disabled', 'true');
  await digits(page).press('Backspace');
  await expect(note(page)).toHaveCount(0);
  await expect(digits(page)).toHaveValue('755');
  await expect(box(page, '소유자', '실행')).toBeChecked();
  await expect(box(page, '그 외', '쓰기')).not.toBeChecked();
  // The boxes and the number say the same.
  await box(page, '그 외', '읽기').click();
  await expect(digits(page)).toHaveValue('751');
  await digits(page).press('Enter');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  // A number is about all nine of them.
  expect(await callsOf(page, 'remote_set_mode')).toMatchObject([{ change: { set: 0o751, clear: 0o026 }, recursive: false }]);
});

for (const text of ['6784', '07550', '9a7x5', '7 5 5', '755 ', '2775']) test(`permissions are not made up out of ${JSON.stringify(text)}`, async ({ page }) => {
  await start(page);
  await fromMenu(page, 'notes.txt', '권한 바꾸기…');
  await digits(page).fill(text);
  await expect(digits(page)).toHaveValue(text);
  await expect(digits(page)).toHaveAttribute('aria-invalid', 'true');
  await expect(note(page)).toBeVisible();
  // They are still what they were.
  await expect(box(page, '소유자', '읽기')).toBeChecked();
  await expect(box(page, '소유자', '실행')).not.toBeChecked();
  await expect(change(page)).toHaveAttribute('aria-disabled', 'true');
  await digits(page).press('Enter');
  await change(page).click({ force: true });
  await nothingComes(page);
  expect(await asked(page)).toEqual([]);
  await digits(page).fill('0755');
  await expect(digits(page)).toHaveValue('0755');
  await expect(note(page)).toHaveCount(0);
  await expect(box(page, '소유자', '실행')).toBeChecked();
  await digits(page).press('Enter');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  expect(await callsOf(page, 'remote_set_mode')).toMatchObject([{ change: { set: 0o755, clear: 0o022 } }]);
});

for (const { what, command, title, confirm, open } of [
  { what: 'a deletion', command: 'remote_delete', title: '서버에서 영구 삭제', confirm: '영구 삭제', open: (page: Page) => list(page).press('Delete') },
  { what: 'a change of permissions', command: 'remote_set_mode', title: '권한 바꾸기', confirm: '바꾸기', open: async (page: Page) => { await fromMenu(page, 'notes.txt', '권한 바꾸기…'); await box(page, '그 외', '쓰기').click(); } },
]) {
  const send = async (page: Page) => {
    await start(page);
    await choose(page, 'notes.txt');
    await open(page);
    await holdAnswers(page, command);
    const button = dialog(page, title).getByRole('button', { name: confirm, exact: true });
    await button.click();
    await expect(button).toHaveAttribute('aria-disabled', 'true');
  };

  for (const leave of ['Cancel', 'Escape']) test(`${what} that waits for the server does not begin any more after ${leave}`, async ({ page }) => {
    await send(page);
    if (leave === 'Escape') await page.keyboard.press('Escape'); else await dialog(page, title).getByRole('button', { name: '취소', exact: true }).click();
    await expect(page.getByRole('dialog')).toHaveCount(0);
    await expect(list(page)).toBeFocused();
    await expect.poll(() => callsOf(page, 'cancel_transfer')).toHaveLength(1);
    await answerNext(page);
    await nothingComes(page);
    expect(await callsOf(page, 'cancel_transfer')).toEqual((await callsOf(page, command)).map(args => ({ id: args!.id })));
    // The person knows that already.
    await expect(page.getByRole('alert')).toHaveCount(0);
    await expect(told(page)).not.toContainText('시작');
    await expect(told(page)).not.toContainText('취소');
  });

  test(`${what} that has begun before it was cancelled says so`, async ({ page }) => {
    await send(page);
    await remoteFault(page, 'cancel_transfer', 'io_error');
    await page.keyboard.press('Escape');
    await expect(page.getByRole('dialog')).toHaveCount(0);
    await answerNext(page);
    await expect(told(page)).toContainText(`${what === 'a deletion' ? '영구 삭제' : '권한 바꾸기'}: 취소하기 전에 이미 시작되었습니다. 복사·삭제 작업에서 결과를 확인하세요.`);
  });
}

/** Chooses the first and the last one of very many, a link and a file. Only some of the rows that were read are kept. */
async function chooseFarApart(page: Page) {
  const names = Array.from({ length: 900 }, (_, index) => `${String(index).padStart(3, '0')}.txt`);
  await start(page, SRV, FILES, { [SRV]: [remoteFile('000', 0o777, { link: true }), ...names.map(name => remoteFile(name))] });
  await row(page, '000').click();
  for (let at = 64; at < names.length; at += 64) {
    await list(page).evaluate((element, top) => { element.scrollTop = top; }, at * 26);
    await expect(row(page, names[at]!)).toBeVisible();
  }
  await row(page, '896.txt').click({ modifiers: ['Control'] });
}

test('a link is warned about also when it is far away from what is on the screen', async ({ page }) => {
  await chooseFarApart(page);
  await fromMenu(page, '896.txt', '권한 바꾸기…');
  await expect(dialog(page, '권한 바꾸기')).toContainText('000 외 1개');
  await expect(dialog(page, '권한 바꾸기')).toContainText('링크를 고르면 링크가 가리키는 항목의 권한을 바꿉니다.');
  // The core is told what its row has shown all the same.
  await box(page, '그 외', '쓰기').click();
  await change(page).click();
  await expect.poll(() => callsOf(page, 'remote_set_mode')).toMatchObject([{ items: { names: ['000', '896.txt'], kinds: ['link', 'file'] } }]);
});

test('nothing is deleted before it is known what all of it is', async ({ page }) => {
  await chooseFarApart(page);
  await holdAnswers(page, 'locate_entry');
  await list(page).press('Delete');
  const question = dialog(page, '서버에서 영구 삭제'), confirm = question.getByRole('button', { name: '영구 삭제', exact: true });
  await expect(question).toContainText('선택한 2개 항목');
  await confirm.click();
  await expect(confirm).toHaveAttribute('aria-disabled', 'true');
  await nothingComes(page);
  expect(await callsOf(page, 'remote_delete')).toEqual([]);
  await answerNext(page);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  expect(await callsOf(page, 'remote_delete')).toEqual([{ id: expect.any(String), items: { folder: SRV, names: ['000', '896.txt'], kinds: ['link', 'file'] } }]);
});

test('nothing is deleted when somebody leaves before it is known what all of it is', async ({ page }) => {
  await chooseFarApart(page);
  await holdAnswers(page, 'locate_entry');
  await list(page).press('Delete');
  await dialog(page, '서버에서 영구 삭제').getByRole('button', { name: '영구 삭제', exact: true }).click();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await answerNext(page);
  await nothingComes(page);
  expect(await asked(page)).toEqual([]);
  await expect(told(page)).not.toContainText('시작');
});

test('nothing is deleted when nobody can say what all of it is', async ({ page }) => {
  await chooseFarApart(page);
  await remoteFault(page, 'locate_entry', 'stale_request');
  await list(page).press('Delete');
  const question = dialog(page, '서버에서 영구 삭제'), confirm = question.getByRole('button', { name: '영구 삭제', exact: true });
  await confirm.click();
  await expect(question.getByRole('alert')).toHaveText('준비한 내용이 바뀌었습니다. 목록을 새로 고친 뒤 다시 시도하세요.');
  expect(await asked(page)).toEqual([]);
  await page.keyboard.press('Escape');
  await remoteFault(page, 'locate_entry');
  await list(page).press('Delete');
  await confirm.click();
  await expect.poll(() => callsOf(page, 'remote_delete')).toMatchObject([{ items: { kinds: ['link', 'file'] } }]);
});

test('permissions can be changed for everything in the folders', async ({ page }) => {
  await start(page);
  const inside = dialog(page, '권한 바꾸기').getByRole('checkbox', { name: '폴더 안의 모든 항목에도 적용', exact: true });
  await fromMenu(page, 'notes.txt', '권한 바꾸기…');
  await expect(inside).toHaveCount(0);
  await page.keyboard.press('Escape');
  await fromMenu(page, 'site', '권한 바꾸기…');
  await expect(dialog(page, '권한 바꾸기')).not.toContainText('나머지는 항목마다 그대로');
  await inside.click();
  await expect(dialog(page, '권한 바꾸기')).toContainText('바꾼 칸만 적용하고 나머지는 항목마다 그대로 둡니다. 모두 똑같이 맞추려면 숫자로 입력하세요.');
  await expect(change(page)).toHaveAttribute('aria-disabled', 'true');
  await box(page, '그 외', '실행').click();
  await remoteFault(page, 'remote_set_mode', 'remote_disconnected');
  await change(page).click();
  await expect(dialog(page, '권한 바꾸기').getByRole('alert')).toContainText('서버와 연결이 끊어졌습니다.');
  await remoteFault(page, 'remote_set_mode');
  await change(page).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  expect((await callsOf(page, 'remote_set_mode')).at(-1)).toMatchObject({ items: { names: ['site'] }, change: { set: 0, clear: 0o001 }, recursive: true });
  // The same number again, for all that is inside.
  await fromMenu(page, 'site', '권한 바꾸기…');
  await inside.click();
  await digits(page).selectText();
  await digits(page).pressSequentially('755');
  await change(page).click();
  await expect.poll(async () => (await callsOf(page, 'remote_set_mode')).at(-1)).toMatchObject({ change: { set: 0o755, clear: 0o022 }, recursive: true });
});

test('the permissions of what a link leads to are not known', async ({ page }) => {
  await start(page);
  await fromMenu(page, 'latest', '권한 바꾸기…');
  await expect(dialog(page, '권한 바꾸기')).toContainText('링크를 고르면 링크가 가리키는 항목의 권한을 바꿉니다.');
  await expect(digits(page)).toHaveValue('');
  for (const who of ['소유자', '그룹', '그 외']) for (const what of ['읽기', '쓰기', '실행']) expect(await inBetween(page, who, what)).toBe(true);
  await page.keyboard.press('Escape');
  await fromMenu(page, 'notes.txt', '권한 바꾸기…');
  await expect(dialog(page, '권한 바꾸기')).not.toContainText('링크');
});

test('what is asked goes away with the project, and what changed meanwhile is seen', async ({ page }) => {
  await start(page);
  await choose(page, 'notes.txt');
  await page.keyboard.press('Delete');
  await expect(dialog(page, '서버에서 영구 삭제')).toBeVisible();
  // The lists are not read again under an open dialog.
  await changeFolder(page, SRV, [remoteFile('new.txt'), remoteFile('notes.txt')]);
  const reads = (await remoteReads(page)).length;
  const comeBack = () => page.evaluate(() => { window.dispatchEvent(new Event('blur')); window.dispatchEvent(new Event('focus')); });
  await comeBack();
  await nothingComes(page);
  await expect(row(page, 'new.txt')).toHaveCount(0);
  expect(await remoteReads(page)).toHaveLength(reads);
  await page.keyboard.press('Escape');
  await comeBack();
  await expect(row(page, 'new.txt')).toBeVisible();
  await page.keyboard.press('Delete');
  await expect(dialog(page, '서버에서 영구 삭제')).toBeVisible();
  await page.evaluate(() => (document.querySelector('.project-tabs [role="tab"][aria-selected="false"]') as HTMLElement).click());
  await expect(page.getByRole('dialog')).toHaveCount(0);
  expect(await asked(page)).toEqual([]);
});

for (const began of [false, true]) test(`a deletion that ${began ? 'had begun already is told of' : 'waits for the server is given up'} when another project takes its dialog away, and the next dialog is left alone`, async ({ page }) => {
  await start(page);
  await holdAnswers(page, 'remote_delete');
  // The core cannot stop any more what it has begun.
  if (began) await remoteFault(page, 'cancel_transfer', 'io_error');
  await choose(page, 'notes.txt');
  await page.keyboard.press('Delete');
  await dialog(page, '서버에서 영구 삭제').getByRole('button', { name: '영구 삭제', exact: true }).click();
  await page.evaluate(() => (document.querySelector('.project-tabs [role="tab"][aria-selected="false"]') as HTMLElement).click());
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect.poll(() => callsOf(page, 'cancel_transfer')).toHaveLength(1);
  await go(page, SRV);
  await button(page, '패널 1 새 폴더').click();
  await expect(dialog(page, '새 폴더')).toBeVisible();
  await answerNext(page);
  if (began) await expect(told(page)).toContainText('영구 삭제: 취소하기 전에 이미 시작되었습니다. 복사·삭제 작업에서 결과를 확인하세요.');
  await nothingComes(page);
  expect(await callsOf(page, 'cancel_transfer')).toEqual((await callsOf(page, 'remote_delete')).map(args => ({ id: args!.id })));
  await expect(told(page)).not.toContainText('영구 삭제 작업 1개 시작.');
  await expect(page.getByRole('alert')).toHaveCount(0);
  await expect(dialog(page, '새 폴더')).toBeVisible();
});
