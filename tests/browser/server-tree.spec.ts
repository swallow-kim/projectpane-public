import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { callsOf, changeFolder, endLogin, goOn, holdReadings, installRemote, loseServer, nextLogin, nothingComes, nothingRefused, remoteFault, remoteFile, remoteFolder, serverIsBack, silentLogin, treeReads, type RemoteWorld } from './remote-fixture';
import { featureCalls, installFeatures, type FeatureFolder } from './v2-feature-fixture';

// The folder tree beside a tab that shows a folder on a server.
const TOP = 'sftp://test-server/', SITE = 'sftp://test-server/srv/site';
const folder = (name: string) => ({ name, kind: 'folder' as const });
const FOLDERS: Record<string, FeatureFolder> = { 'C:\\Alpha': [folder('docs'), { name: 'readme.txt' }], 'C:\\Alpha\\docs': [] };
const WORLD: RemoteWorld = { list: [{ name: 'test-server' }], folders: {
  [TOP]: [remoteFolder('etc'), remoteFolder('srv'), remoteFile('motd')], [`${TOP}etc`]: [],
  [`${TOP}srv`]: [remoteFolder('Site'), remoteFolder('site')], [`${TOP}srv/Site`]: [],
  [SITE]: [remoteFolder('a\\b'), remoteFile('index.html')], [`${SITE}/a\\b`]: [remoteFile('c.txt')],
} };

/** Shows the site in the pane, and the tree beside it. */
async function start(page: Page, world: RemoteWorld = {}) {
  await installProjects(page);
  await installFeatures(page, { folders: FOLDERS });
  await installRemote(page, { ...WORLD, ...world });
  await page.goto('/');
  await go(page, SITE);
  await page.keyboard.press('Control+Shift+E');
  await expect(item(page, 'docs')).toBeVisible();
}
/** As `start`, with a server that asks for a password. */
async function startWaiting(page: Page) {
  await start(page, { silent: { 'test-server': 'login_needed' } });
  await nextLogin(page, { asks: [{ kind: 'password' }] });
  await expect(connect(page)).toBeVisible();
}
const pane = (page: Page) => page.getByRole('region', { name: '패널 1', exact: true });
const address = (page: Page) => page.getByRole('textbox', { name: '패널 1 주소', exact: true });
const row = (page: Page, name: string) => pane(page).getByTitle(name, { exact: true });
const tree = (page: Page) => page.getByRole('tree', { name: '폴더 트리' });
const item = (page: Page, name: string) => tree(page).getByRole('treeitem').filter({ has: page.getByText(name, { exact: true }) });
const names = (page: Page) => tree(page).locator('.tree-name').allTextContents();
const current = (page: Page) => tree(page).getByRole('treeitem', { selected: true });
const connect = (page: Page) => tree(page).getByRole('button', { name: '연결', exact: true });
const login = (page: Page) => page.getByRole('dialog', { name: 'test-server에 로그인' });
async function go(page: Page, path: string) {
  await address(page).fill(path);
  await address(page).press('Enter');
}
async function logIn(page: Page) {
  await login(page).getByLabel('비밀번호', { exact: true }).fill('right');
  await login(page).getByRole('button', { name: '접속', exact: true }).click();
}

test.afterEach(nothingRefused);

test('a folder on a server is shown below the name of its server, and others open from there', async ({ page }) => {
  await start(page);
  await expect(current(page)).toHaveText('site');
  expect(await names(page)).toEqual(['Alpha', 'docs', 'test-server', 'etc', 'srv', 'Site', 'site']);
  // Names that differ only in case are two folders there.
  await item(page, 'Site').click();
  await expect(address(page)).toHaveValue(`${TOP}srv/Site`);
  await expect(current(page)).toHaveText('Site');
  await item(page, 'site').locator('.tree-arrow').click();
  await item(page, 'a\\b').click();
  await expect(address(page)).toHaveValue(`${SITE}/a\\b`);
  await expect(row(page, 'c.txt')).toBeVisible();
  // The server goes away again with the tab.
  await go(page, 'C:\\Alpha\\docs');
  await expect.poll(() => names(page)).toEqual(['Alpha', 'docs']);
});

test('a server that waits for the person can be connected from the tree, and asks for nothing before', async ({ page }) => {
  await startWaiting(page);
  expect(await names(page)).toEqual(['Alpha', 'docs', 'test-server']);
  await expect(item(page, 'test-server')).toContainText('로그인이 필요합니다');
  await nothingComes(page);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  expect(await callsOf(page, 'connect_server')).toEqual([]);
  await connect(page).click();
  await logIn(page);
  // The tree goes on to the folder of the tab, which is read as well.
  await expect(current(page)).toHaveText('site');
  await expect(row(page, 'index.html')).toBeVisible();
  await expect(connect(page)).toHaveCount(0);
  await expect(address(page)).toHaveValue(SITE);
});

test('a login in the pane is one for the tree too', async ({ page }) => {
  await startWaiting(page);
  await pane(page).getByRole('button', { name: '연결', exact: true }).click();
  await logIn(page);
  await expect(row(page, 'index.html')).toBeVisible();
  await expect(current(page)).toHaveText('site');
  await expect(connect(page)).toHaveCount(0);
});

test('Enter on a server that waits connects it once, and the row says so meanwhile', async ({ page }) => {
  await startWaiting(page);
  await nextLogin(page, { late: true });
  await expect(tree(page)).toBeFocused();
  const cursor = page.locator(`[id="${await tree(page).getAttribute('aria-activedescendant')}"]`);
  await expect(cursor.locator('.tree-name')).toHaveText('test-server');
  await page.keyboard.press('Enter');
  await expect(item(page, 'test-server')).toContainText('연결하는 중…');
  await expect(connect(page)).toHaveCount(0);
  await page.keyboard.press('Enter');
  await endLogin(page);
  await expect(current(page)).toHaveText('site');
  expect(await callsOf(page, 'connect_server')).toEqual([{ name: 'test-server', how: 'ask' }]);
  await expect(tree(page)).toBeFocused();
  // From now on Enter opens the folder again.
  await page.keyboard.press('Home'); await page.keyboard.press('ArrowDown'); await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  await expect(address(page)).toHaveValue(TOP);
});

test('the tree says why a login did not work, and it can be tried again', async ({ page }) => {
  await startWaiting(page);
  await nextLogin(page, { fault: 'host_unreachable' });
  await connect(page).click();
  const why = item(page, 'test-server').locator('.tree-note');
  await expect(why).toContainText('서버가 응답하지 않습니다');
  await expect(connect(page)).toBeVisible();
  // The person closes the question.
  await nextLogin(page, { asks: [{ kind: 'password' }] });
  await connect(page).click();
  await login(page).getByRole('button', { name: '취소', exact: true }).click();
  await expect(why).toContainText('로그인이 필요합니다');
  await expect(connect(page)).toBeVisible();
});

test('a lost connection is told at the folder that is opened next', async ({ page }) => {
  await start(page);
  await expect(current(page)).toHaveText('site');
  await silentLogin(page, 'test-server', 'login_needed');
  await loseServer(page, 'test-server');
  await item(page, 'etc').locator('.tree-arrow').click();
  await expect(item(page, 'etc').getByRole('button', { name: '연결', exact: true })).toBeVisible();
  await expect.poll(() => names(page)).toEqual(['Alpha', 'docs', 'test-server', 'etc', 'srv', 'Site', 'site']);
  await nextLogin(page, {});
  await silentLogin(page, 'test-server');
  await item(page, 'etc').getByRole('button', { name: '연결', exact: true }).click();
  await expect(connect(page)).toHaveCount(0);
  await expect(item(page, 'etc').locator('.tree-note')).toHaveCount(0);
  expect((await treeReads(page)).filter(path => path === `${TOP}etc`)).toHaveLength(2);
});

test('a folder at which the server is stuck is read again only when somebody asks for it', async ({ page }) => {
  await start(page);
  await expect(current(page)).toHaveText('site');
  await remoteFault(page, 'read_tree_folder', 'timeout');
  await item(page, 'etc').locator('.tree-arrow').click();
  const again = item(page, 'etc').getByRole('button', { name: '다시 시도', exact: true });
  await expect(again).toBeVisible();
  const reads = async () => (await treeReads(page)).filter(path => path === `${TOP}etc`).length;
  await loseServer(page, 'test-server');
  await expect(item(page, 'etc').getByRole('button', { name: '연결', exact: true })).toBeVisible();
  await serverIsBack(page, 'test-server');
  await expect(again).toBeVisible();
  await nothingComes(page);
  expect(await reads()).toBe(1);
  await remoteFault(page, 'read_tree_folder');
  await again.click();
  await expect(again).toHaveCount(0);
  await expect(item(page, 'etc').locator('.tree-note')).toHaveCount(0);
  expect(await reads()).toBe(2);
});

test('a folder that may not be read says so, and a server that was removed has no button', async ({ page }) => {
  await start(page, { faults: { read_tree_folder: 'access_denied' } });
  await expect(item(page, 'test-server').locator('.tree-note')).toContainText('권한이 없');
  await expect(connect(page)).toHaveCount(0);
  await go(page, 'sftp://old-server/srv');
  await expect(item(page, 'old-server').locator('.tree-note')).toBeVisible();
  await expect(connect(page)).toHaveCount(0);
});

test('the folder of the tab is shown below one that may only be entered', async ({ page }) => {
  await start(page, { closed: [`${TOP}srv`] });
  await expect(current(page)).toHaveText('site');
  expect(await names(page)).toEqual(['Alpha', 'docs', 'test-server', 'etc', 'srv', 'site']);
  await expect(item(page, 'srv').locator('.tree-note')).toContainText('권한이 없');
  // A folder that the pane could not list either is not made up.
  await go(page, `${TOP}srv/gone`);
  await expect(pane(page).getByRole('alert')).toBeVisible();
  expect(await names(page)).not.toContain('gone');
});

test('a folder whose links were not all told says that not everything is there', async ({ page }) => {
  await start(page, { partly: [`${TOP}srv`] });
  await expect(item(page, 'srv').locator('.tree-note')).toHaveText('일부만 표시');
  await expect(item(page, 'test-server').locator('.tree-note')).toHaveCount(0);
});

test('a folder of which nothing was told in time does not count as empty', async ({ page }) => {
  await start(page, { partly: [`${TOP}etc`] });
  const arrow = item(page, 'etc').locator('.tree-arrow');
  await arrow.click();
  await expect(item(page, 'etc').locator('.tree-note')).toHaveText('일부만 표시');
  await expect(item(page, 'etc')).toHaveAttribute('aria-expanded', 'true');
  // To open it again reads it again.
  await arrow.click();
  await expect(item(page, 'etc')).toHaveAttribute('aria-expanded', 'false');
  await changeFolder(page, `${TOP}etc`, [remoteFolder('nginx')]);
  await arrow.click();
  await expect.poll(() => names(page)).toEqual(['Alpha', 'docs', 'test-server', 'etc', 'nginx', 'srv', 'Site', 'site']);
});

test('nothing is read any more for a tree that has no root', async ({ page }) => {
  // Without a project the tree begins where the tab is.
  await installProjects(page, true);
  await installFeatures(page, { folders: FOLDERS });
  await installRemote(page, WORLD);
  await page.goto('/');
  await go(page, TOP);
  await expect(row(page, 'motd')).toBeVisible();
  await page.keyboard.press('Control+Shift+E');
  await expect.poll(() => names(page)).toEqual(['test-server', 'etc', 'srv']);
  await nothingComes(page);
  await holdReadings(page);
  await item(page, 'srv').locator('.tree-arrow').click();
  await expect.poll(async () => (await treeReads(page)).at(-1)).toBe(`${TOP}srv`);
  expect(await featureCalls(page, 'cancel_tree_read')).toEqual([]);
  // At This PC.
  await address(page).press('Alt+ArrowUp');
  await expect(tree(page)).toHaveCount(0);
  await expect.poll(async () => (await featureCalls(page, 'cancel_tree_read')).length).toBe(1);
  await goOn(page);
});

test('the button stays in a narrow tree', async ({ page }) => {
  await startWaiting(page);
  const splitter = page.getByRole('separator', { name: '폴더 트리 폭' });
  await splitter.focus();
  for (let step = 0; step < 40; step++) await page.keyboard.press('ArrowLeft');
  const outer = (await page.locator('.folder-tree').boundingBox())!, button = (await connect(page).boundingBox())!;
  expect(outer.width).toBeLessThan(200);
  expect(button.x + button.width).toBeLessThanOrEqual(outer.x + outer.width);
  expect(button.width).toBeGreaterThan(30);
});
