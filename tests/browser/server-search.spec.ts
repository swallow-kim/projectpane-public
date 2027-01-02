import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { answerNext, callsOf, endLogin, endSearch, goOn, holdAnswers, holdReadings, installRemote, loseServer, nextLogin, nothingComes, nothingRefused, remoteFault, remoteFile, remoteFolder, searches, serverIsBack, type RemoteWorld } from './remote-fixture';
import { installFeatures } from './v2-feature-fixture';

// "Find files" while a tab shows a folder on a server.
const SRV = 'sftp://test-server/srv', SITE = `${SRV}/site`;
const WORLD: RemoteWorld = { list: [{ name: 'test-server' }], folders: {
  [SRV]: [remoteFolder('node_modules'), remoteFolder('site'), remoteFile('report.txt')], [`${SRV}/node_modules`]: [remoteFile('report.js')],
  [SITE]: [remoteFolder('reports'), remoteFile('index.html')], [`${SITE}/reports`]: [remoteFile('a\\report.pdf')],
} };

async function start(page: Page, { isTemporary = false, ...world }: RemoteWorld & { readonly isTemporary?: boolean } = {}, folder = SRV) {
  await installProjects(page, isTemporary);
  await installFeatures(page, { folders: { 'C:\\Alpha': [{ name: 'report.md' }] } });
  await installRemote(page, { ...WORLD, ...world });
  await page.goto('/');
  await address(page).fill(folder);
  await address(page).press('Enter');
}
/** Opens the palette at the search and types. */
async function find(page: Page, text: string) {
  await page.keyboard.press('Control+Shift+F');
  await field(page).fill(text);
}
const pane = (page: Page) => page.getByRole('region', { name: '패널 1', exact: true });
const address = (page: Page) => page.getByRole('textbox', { name: '패널 1 주소', exact: true });
const row = (page: Page, name: string) => pane(page).getByRole('option').filter({ has: page.getByTitle(name, { exact: true }) });
const palette = (page: Page) => page.getByRole('dialog', { name: '빠른 이동과 명령' });
const field = (page: Page) => palette(page).getByRole('combobox', { name: '파일 이름 검색' });
const found = (page: Page) => palette(page).getByRole('option');
const status = (page: Page) => palette(page).locator('.find-status');
const connect = (page: Page) => palette(page).getByRole('button', { name: '연결', exact: true });

test.afterEach(nothingRefused);

test('the folder that the tab shows is searched, and what is found opens there', async ({ page }) => {
  await start(page);
  await expect(row(page, 'report.txt')).toBeVisible();
  await page.keyboard.press('Control+Shift+F');
  await expect(field(page)).toHaveAttribute('placeholder', '지금 보는 서버 폴더에서 찾을 파일 이름');
  await expect(palette(page).locator('p')).toContainText(SRV);
  await field(page).fill('report');
  await expect(status(page)).toHaveText('3개 찾음');
  expect(await found(page).locator('.find-name').allTextContents()).toEqual(['report.txt', 'reports', 'a\\report.pdf']);
  expect(await found(page).locator('.find-folder').allTextContents()).toEqual(['서버 폴더', 'site', 'site/reports']);
  expect(await searches(page)).toEqual([[SRV, 'report']]);
  await found(page).nth(2).click();
  await expect(address(page)).toHaveValue(`${SITE}/reports`);
  await expect(row(page, 'a\\report.pdf')).toHaveAttribute('aria-selected', 'true');
  // With Ctrl a folder opens itself.
  await find(page, 'index');
  await expect(status(page)).toHaveText('0개 찾음');
  await page.keyboard.press('Escape');
  await address(page).fill(SRV); await address(page).press('Enter');
  await expect(row(page, 'report.txt')).toBeVisible();
  await find(page, 'reports');
  await found(page).first().click({ modifiers: ['Control'] });
  await expect(address(page)).toHaveValue(`${SITE}/reports`);
});

test('of two files that are shown with the same name the one that was found is selected', async ({ page }) => {
  // No path can hold a line break: `\x0A` is shown for it, and the other file has those letters in its name.
  const broken = { ...remoteFile('a\\x0Ab.txt', 0o644, { locked: true }), id: 'r-610a622e747874' }, literal = remoteFile('a\\x0Ab.txt');
  const first = (page: Page) => pane(page).getByRole('option').first(), second = (page: Page) => pane(page).getByRole('option').nth(1);
  await start(page, { folders: { [SRV]: [remoteFolder('in')], [`${SRV}/in`]: [broken, literal] } });
  await expect(row(page, 'in')).toBeVisible();
  await find(page, 'x0a');
  await expect(status(page)).toHaveText('2개 찾음');
  await found(page).first().click();
  await expect(address(page)).toHaveValue(`${SRV}/in`);
  await expect(first(page)).toHaveAttribute('aria-selected', 'true');
  await expect(second(page)).toHaveAttribute('aria-selected', 'false');
  // The same where the folder is on the screen already.
  await find(page, 'x0a');
  await found(page).nth(1).click();
  await expect(second(page)).toHaveAttribute('aria-selected', 'true');
  await expect(first(page)).toHaveAttribute('aria-selected', 'false');
  await find(page, 'x0a');
  await found(page).first().click();
  await expect(first(page)).toHaveAttribute('aria-selected', 'true');
  await expect(second(page)).toHaveAttribute('aria-selected', 'false');
});

test('with a tab on this PC the folder of the project is searched as before', async ({ page }) => {
  await start(page, {}, 'C:\\Alpha');
  await expect(row(page, 'report.md')).toBeVisible();
  await find(page, 'report');
  await expect(found(page).locator('.find-folder')).toHaveText('프로젝트 폴더');
  await expect(field(page)).toHaveAttribute('placeholder', '프로젝트 폴더에서 찾을 파일 이름');
  expect(await searches(page)).toEqual([]);
});

test('a folder on a server can be searched without a project', async ({ page }) => {
  await start(page, { isTemporary: true });
  await expect(row(page, 'report.txt')).toBeVisible();
  await page.keyboard.press('Control+Shift+F');
  await expect(field(page)).toHaveAttribute('placeholder', '지금 보는 서버 폴더에서 찾을 파일 이름');
  await field(page).fill('report');
  await expect(status(page)).toHaveText('3개 찾음');
  expect(await searches(page)).toEqual([[SRV, 'report']]);
  await found(page).nth(1).click();
  await expect(address(page)).toHaveValue(SITE);
  await expect(row(page, 'reports')).toHaveAttribute('aria-selected', 'true');
  // For a folder of this PC there is still no place to search in.
  await address(page).fill('C:\\Alpha'); await address(page).press('Enter');
  await expect(address(page)).toHaveValue('C:\\Alpha');
  await page.keyboard.press('Control+Shift+F');
  await expect(field(page)).toBeDisabled();
  await expect(palette(page)).toContainText('열린 프로젝트가 없어');
});

test('a server that waits for the person can be connected from the search, which goes on then', async ({ page }) => {
  await start(page, { silent: { 'test-server': 'login_needed' } });
  await expect(pane(page).getByRole('button', { name: '연결', exact: true })).toBeVisible();
  await find(page, 'index');
  await expect(status(page)).toContainText('로그인이 필요합니다');
  await expect(page.getByRole('dialog')).toHaveCount(1);
  await nextLogin(page, { asks: [{ kind: 'password' }] });
  await connect(page).click();
  const login = page.getByRole('dialog', { name: 'test-server에 로그인' });
  await login.getByLabel('비밀번호', { exact: true }).fill('right');
  await login.getByRole('button', { name: '접속', exact: true }).click();
  await expect(status(page)).toHaveText('1개 찾음');
  await expect(connect(page)).toHaveCount(0);
  await expect(field(page)).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(address(page)).toHaveValue(SITE);
  expect(await callsOf(page, 'connect_server')).toHaveLength(1);
});

test('a login asks nothing any more once the palette that wanted it is closed', async ({ page }) => {
  await start(page, { silent: { 'test-server': 'login_needed' } });
  await find(page, 'index');
  await nextLogin(page, { asks: [{ kind: 'password' }] });
  await holdAnswers(page, 'login_prompts');
  const held = () => page.evaluate(() => Reflect.get(window, 'heldBack')() as number);
  await connect(page).click();
  await expect.poll(held).toBe(1);
  await answerNext(page);
  await expect.poll(held).toBe(1);
  await page.keyboard.press('Escape');
  await expect(palette(page)).toHaveCount(0);
  await answerNext(page);
  await expect.poll(() => callsOf(page, 'answer_login_prompt')).toEqual([{ id: 'question-1', answer: null, save: false }]);
  await nothingComes(page);
  await expect(page.getByRole('dialog')).toHaveCount(0);
});

test('a login that did not work is told, and a search in a folder that is gone says so without the button', async ({ page }) => {
  await start(page, { silent: { 'test-server': 'login_needed' } });
  await find(page, 'index');
  await nextLogin(page, { late: true });
  await connect(page).click();
  await expect(status(page)).toHaveText('test-server에 연결하는 중…');
  await expect(connect(page)).toHaveCount(0);
  await endLogin(page, { fault: 'auth_failed' });
  await expect(status(page)).toContainText('로그인을 받아들이지 않았습니다');
  await expect(connect(page)).toBeVisible();
  await nextLogin(page, {});
  await remoteFault(page, 'start_name_search', 'not_found');
  await connect(page).click();
  await expect(status(page)).toContainText('찾을 수 없습니다');
  await expect(connect(page)).toHaveCount(0);
});

test('a search at which the server was stuck begins again only when somebody asks for it', async ({ page }) => {
  await start(page);
  await expect(row(page, 'site')).toBeVisible();
  await remoteFault(page, 'start_name_search', 'timeout');
  await find(page, 'index');
  const again = palette(page).getByRole('button', { name: '다시 시도', exact: true });
  await expect(again).toBeVisible();
  await loseServer(page, 'test-server');
  await expect(connect(page)).toBeVisible();
  await serverIsBack(page, 'test-server');
  await expect(again).toBeVisible();
  await nothingComes(page);
  expect(await searches(page)).toHaveLength(1);
  await remoteFault(page, 'start_name_search');
  await again.click();
  await expect(status(page)).toHaveText('1개 찾음');
  expect(await searches(page)).toHaveLength(2);
});

test('matches come in while the search goes on, and a folder that could not be read is told at its end', async ({ page }) => {
  await start(page, { searchStep: 1 });
  await expect(row(page, 'report.txt')).toBeVisible();
  await find(page, 're');
  await expect(status(page)).toHaveText(/^찾는 중… \d+개 확인 · [1-3]개 찾음$/);
  await expect(found(page)).toHaveCount(3);
  await expect(status(page)).toHaveText(/^찾는 중…/);
  await endSearch(page, { skippedDirectories: 1 });
  await expect(status(page)).toHaveText('3개 찾음 · 읽지 못한 폴더 1개');
  expect(await found(page).locator('.find-name').allTextContents()).toEqual(['report.txt', 'reports', 'a\\report.pdf']);
});

test('what was found stays when the server is lost, and the search begins anew once it is back', async ({ page }) => {
  await start(page, { searchStep: 2 });
  await expect(row(page, 'report.txt')).toBeVisible();
  await find(page, 'report');
  await expect(found(page)).toHaveCount(3);
  await loseServer(page, 'test-server', 'login_needed');
  await endSearch(page, { status: 'error', fault: 'remote_disconnected' });
  await expect(status(page)).toContainText('3개 찾음');
  await expect(palette(page).getByRole('alert')).toBeVisible();
  await expect(connect(page)).toBeVisible();
  await found(page).first().hover();
  await connect(page).click();
  await expect.poll(async () => (await searches(page)).length).toBe(2);
  await expect(found(page)).toHaveCount(3);
  await endSearch(page);
  await expect(status(page)).toHaveText('3개 찾음');
});

test('a search that begins late does not show what was asked before', async ({ page }) => {
  await start(page);
  await expect(row(page, 'report.txt')).toBeVisible();
  await holdReadings(page);
  await find(page, 'report');
  await expect.poll(async () => (await searches(page)).length).toBe(1);
  await field(page).fill('index');
  await expect.poll(async () => (await searches(page)).length).toBe(2);
  await expect(status(page)).toHaveText('찾는 중…');
  await goOn(page);
  await expect(status(page)).toHaveText('1개 찾음');
  await nothingComes(page);
  expect(await found(page).locator('.find-name').allTextContents()).toEqual(['index.html']);
});

test('a search ends with its text, and with the palette', async ({ page }) => {
  await start(page, { searchStep: 1 });
  await expect(row(page, 'report.txt')).toBeVisible();
  await find(page, 'report');
  await expect(found(page)).toHaveCount(3);
  expect(await callsOf(page, 'cancel_name_search')).toEqual([]);
  await field(page).fill('r');
  await expect.poll(async () => (await callsOf(page, 'cancel_name_search')).length).toBe(1);
  await expect(found(page)).toHaveCount(0);
  await field(page).fill('site');
  await expect(found(page)).toHaveCount(1);
  await page.keyboard.press('Escape');
  await expect.poll(async () => (await callsOf(page, 'cancel_name_search')).length).toBe(2);
});
