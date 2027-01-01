import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { installFeatures } from './v2-feature-fixture';
import { answerNext, changeFolder, copiedTexts, endLogin, goOn, holdAnswers, holdReadings, installRemote, loseServer, nextLogin, nothingRefused, remoteCalls, remoteFault, remoteFile, remoteFolder, remoteReads, silentLogin, type RemoteWorld } from './remote-fixture';

// Folders on servers in the tabs. The core is a mock: nothing here connects to anything.
const WORLD: RemoteWorld = {
  list: [{ name: 'test-server' }],
  folders: {
    'sftp://test-server/': [remoteFolder('etc'), remoteFolder('srv')],
    'sftp://test-server/etc': [remoteFile('hosts')],
    'sftp://test-server/srv': [remoteFolder('site'), remoteFolder('사진'), remoteFile('notes.txt')],
    'sftp://test-server/srv/site': [remoteFile('index.html')],
    'sftp://test-server/srv/사진': [remoteFile('봄.jpg')],
  },
};
async function start(page: Page, world: Parameters<typeof installRemote>[1] = {}) {
  await installProjects(page);
  await installRemote(page, { ...WORLD, ...world });
  await page.goto('/');
  await expect(page.getByText('자동 갱신을 사용할 수 없습니다', { exact: false })).toBeVisible();
}
const pane = (page: Page) => page.getByRole('region', { name: '패널 1', exact: true });
const files = (page: Page) => page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
const row = (page: Page, name: string) => files(page).getByRole('option').filter({ has: page.getByTitle(name, { exact: true }) });
const address = (page: Page) => page.getByRole('textbox', { name: '패널 1 주소', exact: true });
const status = (page: Page) => pane(page).locator('.pane-status');
const connect = (page: Page) => pane(page).getByRole('button', { name: '연결', exact: true });
const dialog = (page: Page) => page.getByRole('dialog');
async function go(page: Page, path: string) {
  await address(page).fill(path);
  await address(page).press('Enter');
}

test.afterEach(nothingRefused);

test('folders on a server open like folders of this PC', async ({ page }) => {
  await start(page);
  await go(page, 'sftp://test-server/srv');
  await expect(row(page, 'notes.txt')).toBeVisible();
  await row(page, 'site').dblclick();
  await expect(row(page, 'index.html')).toBeVisible();
  await expect(address(page)).toHaveValue('sftp://test-server/srv/site');
  await page.keyboard.press('Alt+ArrowUp');
  await expect(row(page, 'site')).toHaveAttribute('aria-selected', 'true');
  await row(page, '사진').dblclick();
  await expect(row(page, '봄.jpg')).toBeVisible();
  // From the top of the server, as `/` there has no other meaning.
  await go(page, '/etc');
  await expect(row(page, 'hosts')).toBeVisible();
  await page.keyboard.press('Alt+ArrowLeft');
  await expect(row(page, '봄.jpg')).toBeVisible();
  expect(await remoteReads(page)).toEqual(['srv', 'srv/site', 'srv', 'srv/사진', 'etc', 'srv/사진'].map(path => [`sftp://test-server/${path}`, true]));
});

test('a folder on a server shows permissions, and where it is', async ({ page }) => {
  await start(page);
  const titles = pane(page).locator('.column-sort'), path = pane(page).locator('.address-path');
  await expect(titles).toHaveText(['이름', '유형', '크기', '수정한 날짜']);
  await expect(pane(page).getByRole('tab').locator('svg')).toHaveCount(0);
  await go(page, 'sftp://test-server/srv/site');
  await expect(titles).toHaveText(['이름', '권한', '크기', '수정한 날짜']);
  await expect(pane(page).getByRole('separator', { name: '권한 열 너비', exact: true })).toBeVisible();
  await expect(row(page, 'index.html').locator('.kind')).toHaveText('rw-r--r--');
  await expect(status(page).getByRole('status').first()).toHaveText('test-server 연결됨 · 자동 갱신 없음(F5) · 1개');
  await expect(pane(page).getByRole('tab', { name: 'site', exact: true }).locator('svg')).toHaveCount(1);
  await expect(path).toHaveText('test-server›srv›site');
  // The path is drawn while the address is not being edited.
  await row(page, 'index.html').click();
  await path.getByText('srv', { exact: true }).click();
  await expect(row(page, 'site').locator('.kind')).toHaveText('rwxr-xr-x');
  await path.getByText('test-server', { exact: true }).click();
  await expect(row(page, 'etc')).toBeVisible();
  await expect(path).toHaveText('test-server');
  await expect(path.locator('svg')).toHaveCount(1);
});

test('nothing of Windows is asked about a folder on a server', async ({ page }) => {
  await start(page);
  await go(page, 'sftp://test-server/srv');
  await row(page, 'site').click();
  // The window with the properties is one of Windows.
  await page.keyboard.press('Alt+Enter');
  await expect(dialog(page)).toHaveCount(0);
  const items = page.getByRole('menuitem');
  await row(page, 'site').click({ button: 'right' });
  await expect(items.first()).toHaveText('열기');
  const menu = await items.allTextContents();
  await page.keyboard.press('Escape');
  // With Shift Windows is asked for its menu on this PC.
  await row(page, 'site').click({ button: 'right', modifiers: ['Shift'] });
  await expect(items).toHaveText(menu);
  await page.keyboard.press('Escape');
  await page.keyboard.press('Control+Shift+E');
  await expect(page.getByRole('tree').first()).toBeVisible();
  // Only this PC has a Recycle Bin.
  const recycle = pane(page).getByRole('button', { name: '패널 1 휴지통', exact: true });
  await expect(recycle).toHaveCount(0);
  await go(page, 'C:\\Alpha');
  await expect(recycle).toBeVisible();
  await expect(pane(page).getByRole('button', { name: '패널 1 서버에서 영구 삭제', exact: true })).toHaveCount(0);
});

test('paths are copied as they are on the server', async ({ page }) => {
  // A byte in the name that is not UTF-8.
  const locked = { ...remoteFile('a\\xFFb', 0o644, { locked: true }), id: 'r-61ff62' };
  await start(page, { folders: { ...WORLD.folders, 'sftp://test-server/srv': [remoteFolder('site'), remoteFolder('사진'), locked] } });
  const said = page.locator('.transfer-status');
  await go(page, 'sftp://test-server/srv');
  await row(page, 'site').click();
  await page.keyboard.press('Control+Shift+C');
  await expect(said).toHaveText('서버 경로 1개를 텍스트로 복사했습니다');
  await row(page, '사진').click({ modifiers: ['Control'] });
  await row(page, '사진').click({ button: 'right' });
  await page.getByRole('menuitem', { name: '서버 경로 복사' }).click();
  await expect(said).toHaveText('서버 경로 2개를 텍스트로 복사했습니다');

  await row(page, 'a\\xFFb').click({ modifiers: ['Control'] });
  await page.keyboard.press('Control+Shift+C');
  await expect(pane(page).getByText('경로로 쓸 수 없는 이름이 있어 복사하지 않았습니다.', { exact: false })).toBeVisible();
  await row(page, 'a\\xFFb').click();
  await row(page, 'a\\xFFb').click({ button: 'right' });
  await page.getByRole('menuitem', { name: '이름 복사' }).click();
  await expect(said).toHaveText('이름을 텍스트로 복사했습니다');
  expect(await copiedTexts(page)).toEqual(['/srv/site', '/srv/site\r\n/srv/사진', 'a\\xFFb']);

  await remoteFault(page, 'clipboard', 'refused');
  await page.keyboard.press('Control+Shift+C');
  await expect(page.getByRole('alert').filter({ hasText: '클립보드에 복사하지 못했습니다.' })).toBeVisible();
  await expect(said).not.toContainText('복사했습니다');
});

test('what cannot be opened on a server says why', async ({ page }) => {
  const locked = { ...remoteFolder('a\\xFFb', 0o755, { locked: true }), id: 'r-61ff62' }, link = { ...remoteFile('dead', 0o777, { link: true }), kind: 'link' as const };
  await start(page, { folders: { 'sftp://test-server/srv': [remoteFile('notes.txt'), locked, link] } });
  const said = pane(page).getByRole('alert');
  await go(page, 'sftp://test-server/srv');
  await row(page, 'dead').dblclick();
  await expect(said).toHaveText('파일을 찾을 수 없습니다. 목록을 새로 고쳐 주세요. 링크라면 가리키는 대상이 없을 수 있습니다.');
  await row(page, 'a\\xFFb').dblclick();
  await expect(said).toHaveText('경로로 쓸 수 없는 이름이라 열 수 없습니다.');
  await remoteFault(page, 'activate_entry', 'timeout');
  await row(page, 'dead').dblclick();
  await expect(said).toHaveText('서버가 제한 시간 안에 응답하지 않았습니다.');
  await expect(row(page, 'notes.txt')).toBeVisible();
});

test('a terminal opens in the folder that is shown', async ({ page }) => {
  await start(page);
  await go(page, 'sftp://test-server/srv');
  const terminal = page.getByRole('menuitem', { name: '여기서 SSH 터미널 열기', exact: true });
  const terminals = async () => (await remoteCalls(page)).filter(([command]) => command === 'open_server_terminal').map(([, args]) => args);
  await row(page, 'site').click({ button: 'right' });
  await terminal.click();
  await expect.poll(terminals).toEqual([{ path: 'sftp://test-server/srv' }]);
  await expect(pane(page).getByRole('alert')).toHaveCount(0);
  await remoteFault(page, 'open_server_terminal', 'ssh_missing');
  await files(page).click({ button: 'right', position: { x: 200, y: 300 } });
  await terminal.click();
  await expect(pane(page).getByRole('alert')).toContainText('OpenSSH 클라이언트가 없습니다');
  // It is not about the next folder.
  await go(page, 'sftp://test-server/etc');
  await expect(row(page, 'hosts')).toBeVisible();
  await expect(pane(page).getByRole('alert')).toHaveCount(0);
});

test('two folders on servers are compared by exact names, and one on this PC as Windows does', async ({ page }) => {
  await installProjects(page);
  await installFeatures(page, { folders: { 'C:\\Alpha\\left': [{ name: 'readme', modifiedAtMs: 0, sizeBytes: 12 }, { name: 'notes', modifiedAtMs: 0, sizeBytes: 12 }] } });
  await installRemote(page, { ...WORLD, folders: { 'sftp://test-server/a': [remoteFile('README'), remoteFile('same')], 'sftp://test-server/b': [remoteFile('readme'), remoteFile('same')] } });
  await page.goto('/');
  await page.getByRole('button', { name: '2패널', exact: true }).click();
  const second = page.getByRole('region', { name: '패널 2', exact: true }), other = page.getByRole('textbox', { name: '패널 2 주소', exact: true });
  const marks = (area: ReturnType<typeof pane>) => area.locator('.file-name[data-compare]').evaluateAll(names => names.map(name => `${name.getAttribute('title')}: ${name.getAttribute('data-compare')}`));
  await other.fill('sftp://test-server/b');
  await other.press('Enter');
  await expect(second.getByTitle('readme', { exact: true })).toBeVisible();
  await go(page, 'sftp://test-server/a');
  await expect(row(page, 'README')).toBeVisible();
  await page.keyboard.press('Control+Shift+D');
  await expect.poll(async () => [await marks(pane(page)), await marks(second)]).toEqual([['README: only'], ['readme: only']]);
  await other.fill('C:\\Alpha\\left');
  await other.press('Enter');
  await expect.poll(async () => [await marks(pane(page)), await marks(second)]).toEqual([['same: only'], ['notes: only']]);
});

test('a folder on a server is read again when the person comes back to the app', async ({ page }) => {
  await start(page);
  await go(page, 'sftp://test-server/srv');
  await expect(row(page, 'notes.txt')).toBeVisible();
  await changeFolder(page, 'sftp://test-server/srv', [remoteFile('notes.txt'), remoteFile('new.txt')]);
  await page.evaluate(() => { window.dispatchEvent(new Event('blur')); window.dispatchEvent(new Event('focus')); });
  await expect(row(page, 'new.txt')).toBeVisible();
  // It does not ask the person for that, nor try again where it failed.
  await silentLogin(page, 'test-server', 'login_needed');
  await loseServer(page, 'test-server', 'login_needed');
  await page.evaluate(() => { window.dispatchEvent(new Event('blur')); window.dispatchEvent(new Event('focus')); });
  await expect.poll(() => remoteReads(page)).toHaveLength(3);
  expect(await remoteReads(page)).toEqual([['sftp://test-server/srv', true], ['sftp://test-server/srv', false], ['sftp://test-server/srv', false]]);
  await expect(row(page, 'new.txt')).toBeVisible();
  await expect(dialog(page)).toHaveCount(0);
});

test('without servers their addresses are refused', async ({ page }) => {
  await start(page, { servers: false });
  await go(page, 'sftp://test-server/srv');
  await expect(pane(page).getByRole('alert').filter({ hasText: '올바른 절대 경로를 입력하세요.' })).toBeVisible();
  expect(await remoteCalls(page)).toEqual([]);
});

test('a server that needs the person waits for the button and asks only then', async ({ page }) => {
  await start(page, { silent: { 'test-server': 'login_needed' } });
  await nextLogin(page, { asks: [{ kind: 'password' }] });
  await go(page, 'sftp://test-server/srv');
  await expect(pane(page).getByRole('alert')).toContainText('로그인');
  await expect(dialog(page)).toHaveCount(0);
  await connect(page).click();
  await dialog(page).getByLabel('비밀번호', { exact: true }).fill('secret');
  await page.keyboard.press('Enter');
  await expect(row(page, 'notes.txt')).toBeVisible();
  await expect(connect(page)).toHaveCount(0);
  await expect(pane(page).getByRole('alert')).toHaveCount(0);
  await expect(status(page)).toContainText('test-server 연결됨');
});

test('a list stays while the connection is lost, and is read again once it is back', async ({ page }) => {
  await start(page);
  await go(page, 'sftp://test-server/srv');
  await expect(row(page, 'notes.txt')).toBeVisible();
  await silentLogin(page, 'test-server', 'login_needed');
  await loseServer(page, 'test-server', 'login_needed');
  await expect(connect(page)).toBeVisible();
  await expect(status(page)).toContainText('test-server 연결 끊김');
  await expect(row(page, 'notes.txt')).toBeVisible();

  await files(page).press('F5');
  await expect.poll(async () => (await remoteReads(page)).length).toBe(2);
  await expect(row(page, 'notes.txt')).toBeVisible();
  await expect(connect(page)).toBeVisible();
  // What was read can still be sorted and filtered.
  await page.getByRole('searchbox', { name: '패널 1 이름 필터', exact: true }).fill('notes');
  await expect(row(page, 'site')).toHaveCount(0);
  await expect(connect(page)).toBeVisible();

  await changeFolder(page, 'sftp://test-server/srv', [remoteFile('notes.txt'), remoteFile('notes-2.txt')]);
  await connect(page).click();
  await expect(row(page, 'notes-2.txt')).toBeVisible();
  await expect(connect(page)).toHaveCount(0);
  await expect(status(page)).toContainText('test-server 연결됨');
});

test('going back waits for the server and finds the same place again', async ({ page }) => {
  await start(page);
  await go(page, 'sftp://test-server/srv');
  await row(page, 'site').dblclick();
  await expect(row(page, 'index.html')).toBeVisible();
  await silentLogin(page, 'test-server', 'login_needed');
  await loseServer(page, 'test-server', 'login_needed');
  await page.keyboard.press('Alt+ArrowLeft');
  await expect(address(page)).toHaveValue('sftp://test-server/srv');
  await connect(page).click();
  await expect(row(page, 'site')).toHaveAttribute('aria-selected', 'true');
  await expect(connect(page)).toHaveCount(0);
});

test('a connection that is made again by itself reads nothing again', async ({ page }) => {
  await start(page);
  await go(page, 'sftp://test-server/srv');
  await expect(row(page, 'notes.txt')).toBeVisible();
  // As the core does it when a server has stopped answering.
  const become = (state: string) => page.evaluate(state => { const remote = Reflect.get(window, 'remote'); remote.rows[0].state = state; remote.changed(); }, state);
  await become('connecting');
  await expect(status(page)).toContainText('test-server에 연결하는 중…');
  await expect(pane(page).getByRole('button', { name: '연결 취소', exact: true })).toHaveCount(0);
  await become('connected');
  await expect(status(page)).toContainText('test-server 연결됨');
  expect(await remoteReads(page)).toHaveLength(1);
});

test('a server that opens without the person is connected again by the next action', async ({ page }) => {
  await start(page);
  await go(page, 'sftp://test-server/srv');
  await expect(row(page, 'notes.txt')).toBeVisible();
  await loseServer(page, 'test-server');
  await expect(status(page)).toContainText('test-server 연결 끊김');
  // Nothing has to be pressed first.
  await expect(connect(page)).toHaveCount(0);
  await row(page, 'site').dblclick();
  await expect(row(page, 'index.html')).toBeVisible();
  await expect(status(page)).toContainText('test-server 연결됨');
});

test('a login on its way can be given up', async ({ page }) => {
  await start(page, { silent: { 'test-server': 'host_unreachable' } });
  await nextLogin(page, { late: true });
  await go(page, 'sftp://test-server/srv');
  await expect(pane(page).getByRole('alert')).toContainText('서버가 응답하지 않습니다.');
  await connect(page).click();
  await expect(status(page)).toContainText('test-server에 연결하는 중…');
  await pane(page).getByRole('button', { name: '연결 취소', exact: true }).click();
  await expect(connect(page)).toBeVisible();
  expect((await remoteCalls(page)).filter(([command]) => command === 'disconnect_server')).toEqual([['disconnect_server', { name: 'test-server' }]]);

  await connect(page).click();
  await expect(status(page)).toContainText('test-server에 연결하는 중…');
  await endLogin(page);
  await expect(row(page, 'notes.txt')).toBeVisible();
});

test('one more click or Enter does not give up the login that has just begun', async ({ page }) => {
  await start(page, { silent: { 'test-server': 'login_needed' } });
  const stopped = async () => (await remoteCalls(page)).filter(([command]) => command === 'disconnect_server');
  await nextLogin(page, { late: true });
  await go(page, 'sftp://test-server/srv');
  await connect(page).dblclick();
  await expect(status(page)).toContainText('test-server에 연결하는 중…');
  await expect(connect(page)).toHaveCSS('opacity', '0.45');
  expect(await stopped()).toEqual([]);
  await endLogin(page, { fault: 'host_unreachable' });
  await expect(pane(page).getByRole('alert')).toContainText('서버가 응답하지 않습니다.');

  await nextLogin(page, { asks: [{ kind: 'password' }], late: true });
  await connect(page).press('Enter');
  await dialog(page).getByLabel('비밀번호', { exact: true }).fill('secret');
  await page.keyboard.press('Enter');
  await expect(dialog(page)).toHaveCount(0);
  await page.keyboard.press('Enter');
  await expect(status(page)).toContainText('test-server에 연결하는 중…');
  expect(await stopped()).toEqual([]);
  await endLogin(page);
  await expect(row(page, 'notes.txt')).toBeVisible();
});

test('the keyboard stays in the pane when a button is no longer there', async ({ page }) => {
  await start(page, { silent: { 'test-server': 'login_needed' } });
  await nextLogin(page, { late: true });
  await go(page, 'sftp://test-server/srv');
  await connect(page).press('Enter');
  await pane(page).getByRole('button', { name: '연결 취소', exact: true }).press('Enter');
  await expect(status(page)).toContainText('test-server 연결 안 됨');
  await expect(connect(page)).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(status(page)).toContainText('test-server에 연결하는 중…');
  await endLogin(page);
  await expect(row(page, 'notes.txt')).toBeVisible();
  await expect(connect(page)).toHaveCount(0);
  await expect(files(page)).toBeFocused();
  await page.keyboard.press('End');
  await expect(row(page, 'notes.txt')).toHaveAttribute('aria-selected', 'true');
});

test('a key that is held down begins no other login', async ({ page }) => {
  await start(page, { silent: { 'test-server': 'login_needed' } });
  await nextLogin(page, { late: true });
  await go(page, 'sftp://test-server/srv');
  await connect(page).click();
  await pane(page).getByRole('button', { name: '연결 취소', exact: true }).focus();
  await page.keyboard.down('Enter');
  await expect(connect(page)).toBeFocused();
  await page.keyboard.down('Enter');
  await page.keyboard.down('Enter');
  await page.keyboard.up('Enter');
  await expect(status(page)).toContainText('test-server 연결 안 됨');
  expect((await remoteCalls(page)).filter(([command]) => command === 'connect_server')).toHaveLength(1);
});

test('what is said stays as it is while the app tries again by itself', async ({ page }) => {
  await start(page, { silent: { 'test-server': 'login_needed' } });
  const message = pane(page).getByRole('alert'), again = () => page.evaluate(() => { window.dispatchEvent(new Event('blur')); window.dispatchEvent(new Event('focus')); });
  const mark = () => message.evaluate(node => node.setAttribute('data-first', ''));
  await go(page, 'sftp://test-server/srv');
  await expect(connect(page)).toBeVisible();
  await mark();
  await connect(page).focus();
  await again();
  await expect.poll(async () => (await remoteReads(page)).length).toBe(2);
  await expect(status(page)).toContainText('test-server 연결 안 됨');
  await expect(message).toHaveAttribute('data-first', '');
  await expect(connect(page)).toBeFocused();

  // The same with a list that was read before.
  await silentLogin(page, 'test-server');
  await files(page).press('F5');
  await expect(row(page, 'notes.txt')).toBeVisible();
  await silentLogin(page, 'test-server', 'login_needed');
  await loseServer(page, 'test-server', 'login_needed');
  await expect(connect(page)).toBeVisible();
  await mark();
  await again();
  await expect.poll(async () => (await remoteReads(page)).length).toBe(4);
  await expect(status(page)).toContainText('test-server 연결 끊김');
  await expect(message).toHaveAttribute('data-first', '');
});

test('why a login failed is not said any more once the server is connected', async ({ page }) => {
  await start(page, { silent: { 'test-server': 'login_needed' } });
  await nextLogin(page, { fault: 'auth_failed' });
  await go(page, 'sftp://test-server/srv');
  await connect(page).click();
  await expect(pane(page).getByRole('alert')).toContainText('서버가 로그인을 받아들이지 않았습니다.');
  // A key is there now, for example.
  await silentLogin(page, 'test-server');
  await files(page).press('F5');
  await expect(row(page, 'notes.txt')).toBeVisible();
  await expect(pane(page).getByRole('alert')).toHaveCount(0);
  await expect(connect(page)).toHaveCount(0);
  await loseServer(page, 'test-server');
  await expect(status(page)).toContainText('test-server 연결 끊김');
  await expect(pane(page).getByRole('alert')).toHaveCount(0);
});

test('a reading that was given up does not begin again by itself', async ({ page }) => {
  await start(page);
  const reads = async () => (await remoteReads(page)).length, cancel = pane(page).getByRole('button', { name: '취소', exact: true });
  await go(page, 'sftp://test-server/srv');
  await expect(row(page, 'notes.txt')).toBeVisible();
  await silentLogin(page, 'test-server', 'host_unreachable');
  await loseServer(page, 'test-server');
  await files(page).press('F5');
  await expect(connect(page)).toBeVisible();

  await silentLogin(page, 'test-server');
  await holdReadings(page);
  await files(page).press('F5');
  await expect(connect(page)).toHaveCount(0);
  await cancel.click();
  await expect(cancel).toHaveCount(0);
  await expect(row(page, 'notes.txt')).toBeVisible();
  expect(await reads()).toBe(3);

  await goOn(page);
  await changeFolder(page, 'sftp://test-server/srv', [remoteFile('new.txt')]);
  await files(page).press('F5');
  await expect(row(page, 'new.txt')).toBeVisible();
  await expect(pane(page).getByRole('alert')).toHaveCount(0);
});

test('panes with the same server come back together', async ({ page }) => {
  await start(page, { silent: { 'test-server': 'login_needed' } });
  await page.getByRole('button', { name: '2패널', exact: true }).click();
  const second = page.getByRole('region', { name: '패널 2', exact: true });
  await go(page, 'sftp://test-server/srv');
  await page.getByRole('textbox', { name: '패널 2 주소', exact: true }).fill('sftp://test-server/etc');
  await page.keyboard.press('Enter');
  await expect(second.getByRole('button', { name: '연결', exact: true })).toBeVisible();
  await connect(page).click();
  await expect(row(page, 'notes.txt')).toBeVisible();
  await expect(second.getByTitle('hosts', { exact: true })).toBeVisible();
});

test('a server that is no longer in the list says so', async ({ page }) => {
  await start(page);
  await go(page, 'sftp://gone/srv');
  await expect(pane(page).getByRole('alert')).toContainText('이 서버가 목록에 없습니다.');
  await expect(connect(page)).toHaveCount(0);
  // A missing folder is something else.
  await go(page, 'sftp://test-server/missing');
  await expect(pane(page).getByRole('alert')).not.toContainText('서버가 목록에');
});

/** Time only passes when the test says so, from here on. */
async function stopTime(page: Page) { await page.clock.pauseAt(await page.evaluate(() => Date.now()) + 1000); }
/** A login is under way, and what it asks has not reached the window yet. */
async function logsIn(page: Page, world: Parameters<typeof installRemote>[1] = {}) {
  await page.clock.install();
  await start(page, { silent: { 'test-server': 'login_needed' }, ...world });
  await page.getByRole('button', { name: '2패널', exact: true }).click();
  await go(page, 'sftp://test-server/srv');
  await expect(connect(page)).toBeVisible();
  await nextLogin(page, { asks: [{ kind: 'password' }, { kind: 'other', text: 'Code: ' }] });
  await holdAnswers(page, 'login_prompts');
}
const login = (page: Page) => page.getByRole('dialog', { name: 'test-server에 로그인', exact: true });
const beside = (page: Page) => page.getByRole('textbox', { name: '패널 2 주소', exact: true });

test('the question of a login waits for somebody who types elsewhere', async ({ page }) => {
  await logsIn(page);
  await connect(page).click();
  await answerNext(page);
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'heldBack')())).toBe(1);
  await stopTime(page);
  await beside(page).selectText();
  await page.keyboard.type('C:');
  await answerNext(page);
  await page.clock.runFor(1400);
  await page.keyboard.type('\\Tools');
  await page.clock.runFor(1400);
  await expect(beside(page)).toHaveValue('C:\\Tools');
  await expect(beside(page)).toBeFocused();
  await expect(login(page)).toHaveCount(0);
  await page.clock.runFor(200);
  await expect(login(page).getByLabel('비밀번호', { exact: true })).toBeFocused();
  await expect(beside(page)).toHaveValue('C:\\Tools');
});

for (const [what, key, locator] of [['a name is typed in a list', 'F2', '.rename-field'], ['a menu is open', 'Shift+F10', '[role="menu"]']] as const)
  test(`the question of a login waits while ${what}`, async ({ page }) => {
    await logsIn(page, { list: [{ name: 'test-server' }, { name: 'second' }], folders: { ...WORLD.folders, 'sftp://second/srv': [remoteFile('draft.txt')] } });
    await beside(page).fill('sftp://second/srv');
    await beside(page).press('Enter');
    await page.getByRole('listbox', { name: '패널 2 파일 목록', exact: true }).getByTitle('draft.txt', { exact: true }).click();
    await connect(page).click();
    await answerNext(page);
    await expect.poll(() => page.evaluate(() => Reflect.get(window, 'heldBack')())).toBe(1);
    await page.getByRole('listbox', { name: '패널 2 파일 목록', exact: true }).focus();
    await page.keyboard.press(key);
    await expect(page.locator(locator)).toBeVisible();
    await stopTime(page);
    await answerNext(page);
    await page.clock.runFor(10_000);
    await expect(page.locator(locator)).toBeVisible();
    await expect(login(page)).toHaveCount(0);
    await page.keyboard.press('Escape');
    await page.clock.runFor(1700);
    await expect(login(page).getByLabel('비밀번호', { exact: true })).toBeFocused();
    await expect(page.locator(locator)).toHaveCount(0);
  });

test('neither the key that begins a login nor its answers hold back the next question', async ({ page }) => {
  await logsIn(page);
  await connect(page).focus();
  await stopTime(page);
  await page.keyboard.press('Enter');
  await answerNext(page);
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'heldBack')())).toBe(1);
  await answerNext(page);
  await expect(login(page).getByLabel('비밀번호', { exact: true })).toBeFocused();
  await page.keyboard.type('right');
  await page.keyboard.press('Enter');
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'heldBack')())).toBeGreaterThan(0);
  while (await page.evaluate(() => Reflect.get(window, 'heldBack')()) > 0) { await answerNext(page); await page.evaluate(() => Promise.resolve()); }
  await expect(login(page).getByLabel('답', { exact: true })).toBeFocused();
});
