import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { changeFolder, endLogin, installRemote, loseServer, nextLogin, remoteCalls, remoteFile, remoteFolder, remoteReads, silentLogin, type RemoteWorld } from './remote-fixture';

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
