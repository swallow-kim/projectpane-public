import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { callsOf, copiedTexts, endLogin, installRemote, nextLogin, nothingComes, nothingRefused, remoteFile, remoteFolder, searches, serversInUse, treeReads, type RemoteWorld } from './remote-fixture';
import { installFeatures } from './v2-feature-fixture';
import { projectAction } from './v2-ui-fixture';

// A project whose root is a folder on a server. Its document names a drive of
// this PC, and the folder is kept beside it.
const SITE = 'sftp://test-server/srv/site', HOME = 'sftp://other-server/home/deploy';
const WORLD: RemoteWorld = {
  list: [{ name: 'other-server' }, { name: 'test-server' }], starts: { 'other-server': HOME, 'test-server': SITE },
  folders: { 'sftp://test-server/': [remoteFolder('srv')], 'sftp://test-server/srv': [remoteFolder('site')],
    [SITE]: [remoteFolder('css'), remoteFile('index.html')], [`${SITE}/css`]: [remoteFile('main.css')], [HOME]: [remoteFile('notes.txt')] },
};
type Kept = { readonly root: string; readonly fileRoot: string };

/** With a `root` the project Alpha has it already. */
async function start(page: Page, { root, ...world }: { readonly root?: Kept } & Parameters<typeof installRemote>[1] = {}) {
  await page.addInitScript(root => { if (root && !sessionStorage.getItem('begun')) localStorage.setItem('projectpane.remoteRoot.v1.alpha', JSON.stringify(root)); sessionStorage.setItem('begun', 'yes'); }, root);
  await installProjects(page);
  await installFeatures(page, { folders: { 'C:\\': [{ name: 'Alpha', kind: 'folder' }], 'C:\\Alpha': [{ name: 'docs', kind: 'folder' }, { name: 'readme.txt' }], 'C:\\Alpha\\docs': [] } });
  await installRemote(page, { ...WORLD, ...world });
  await page.goto('/');
  await expect(pane(page)).toBeVisible();
}
const pane = (page: Page, number = 1) => page.getByRole('region', { name: `패널 ${number}`, exact: true });
const address = (page: Page, number = 1) => page.getByRole('textbox', { name: `패널 ${number} 주소`, exact: true });
const row = (page: Page, name: string) => pane(page).getByRole('option').filter({ has: page.getByTitle(name, { exact: true }) });
const project = (page: Page, name: string) => page.getByRole('tablist', { name: '프로젝트', exact: true }).getByRole('tab', { name, exact: true });
const badge = (page: Page, name: string) => project(page, name).locator('.project-tab-kind');
const dialog = (page: Page) => page.getByRole('dialog', { name: /^(새 프로젝트|프로젝트 편집)$/ });
const field = (page: Page) => dialog(page).getByRole('textbox', { name: '루트 경로', exact: true });
const choose = (page: Page) => dialog(page).getByRole('button', { name: '서버 폴더 고르기', exact: true });
const button = (page: Page, name: string) => dialog(page).getByRole('button', { name, exact: true });
const newTab = (page: Page) => pane(page).getByRole('button', { name: '새 탭', exact: true });
const kept = (page: Page) => page.evaluate(() => Object.fromEntries(Object.entries(localStorage).filter(([key]) => key.startsWith('projectpane.remoteRoot')).map(([key, value]) => [key.replace('projectpane.remoteRoot.v1.', ''), JSON.parse(value)])));
const requests = (page: Page, command: string) => page.evaluate(command => (Reflect.get(window, 'p3Calls') as { command: string; args: { request: Record<string, unknown> } }[]).filter(call => call.command === command).map(call => call.args.request), command);
async function go(page: Page, path: string) {
  await address(page).fill(path);
  await address(page).press('Enter');
}
async function pick(page: Page, item: string) {
  await choose(page).click();
  await page.getByRole('menuitem', { name: item, exact: true }).click();
}

test.afterEach(nothingRefused);

test('a new project opens at the folder of the server that was chosen, and its file names a drive', async ({ page }) => {
  await start(page);
  await projectAction(page, '새 프로젝트');
  await dialog(page).getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill('Shop');
  await pick(page, 'test-server');
  await expect(field(page)).toHaveValue(SITE);
  expect(await callsOf(page, 'connect_server')).toEqual([{ name: 'test-server', how: 'ask' }]);
  await button(page, '만들기').click();

  await expect(project(page, 'Shop')).toHaveAttribute('aria-selected', 'true');
  await expect(address(page)).toHaveValue(SITE);
  await expect(row(page, 'index.html')).toBeVisible();
  // The address begins with the project, and the tab of the project says that it is on a server.
  await expect(pane(page).locator('.address-path')).toHaveText('Shop');
  await expect(pane(page).locator('.address-root svg')).toBeVisible();
  await expect(badge(page, 'Shop')).toBeVisible();
  await expect(badge(page, 'Shop')).toHaveText('SSH');
  await expect(project(page, 'Shop')).toHaveAttribute('title', `Shop\nSSH · ${SITE}`);
  await expect(badge(page, 'Alpha')).toBeHidden();
  expect(await requests(page, 'create_project')).toEqual([expect.objectContaining({ name: 'Shop', rootPath: 'C:\\' })]);
  expect(await kept(page)).toEqual({ 'created-2': { root: SITE, fileRoot: 'C:\\' } });

  // A new tab opens there too, and the document has empty tabs for both.
  await row(page, 'css').dblclick();
  await expect(pane(page).locator('.address-path')).toHaveText('Shop›css');
  await newTab(page).click();
  await expect(address(page)).toHaveValue(SITE);
  await expect.poll(async () => JSON.stringify(((await requests(page, 'save_project_session')).at(-1)?.workspace as { panes: { tabs: { path: unknown }[] }[] })?.panes[0]!.tabs.map(tab => tab.path)))
    .toBe(JSON.stringify([{ kind: 'empty', value: '' }, { kind: 'empty', value: '' }]));
  // So do the other panes.
  await page.getByRole('button', { name: '2패널', exact: true }).click();
  await expect(address(page, 2)).toHaveValue(SITE);
  await expect(pane(page, 2).getByTitle('index.html', { exact: true })).toBeVisible();
});

test('the address of the folder can be typed, and a wrong one is not taken', async ({ page }) => {
  await start(page);
  await projectAction(page, '새 프로젝트');
  await dialog(page).getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill('Typed');
  for (const wrong of ['sftp://', 'sftp://test server/srv', 'sftp:///srv']) {
    await field(page).fill(wrong);
    await expect(dialog(page).getByRole('status')).toContainText('sftp://');
    await expect(button(page, '만들기')).toBeDisabled();
  }
  await field(page).fill('sftp://old-server/srv');
  await expect(dialog(page).getByRole('status')).toContainText('목록에 없');
  await field(page).fill(' sftp://test-server//srv/./site/ ');
  await expect(dialog(page).getByRole('status')).toHaveCount(0);
  await field(page).press('Enter');
  await expect(address(page)).toHaveValue(SITE);
  expect(await kept(page)).toEqual({ 'created-2': { root: SITE, fileRoot: 'C:\\' } });
});

test('a project moves from this PC to the folder of a server tab and on to This PC', async ({ page }) => {
  await start(page);
  await go(page, `${SITE}/css`);
  await expect(row(page, 'main.css')).toBeVisible();
  await projectAction(page, '프로젝트 편집');
  await expect(field(page)).toHaveValue('C:\\Alpha');
  await pick(page, `${SITE}/css`);
  await expect(field(page)).toHaveValue(`${SITE}/css`);
  // Nothing had to be asked for that.
  expect(await callsOf(page, 'connect_server')).toEqual([]);
  await button(page, '변경하기').click();
  await expect(badge(page, 'Alpha')).toHaveText('SSH');
  await expect(address(page)).toHaveValue(`${SITE}/css`);
  await expect(pane(page).locator('.address-path')).toHaveText('Alpha');

  // Another name alone changes nothing about the root.
  await projectAction(page, '프로젝트 편집');
  await expect(field(page)).toHaveValue(`${SITE}/css`);
  await dialog(page).getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill('Styles');
  await button(page, '변경하기').click();
  await expect(badge(page, 'Styles')).toHaveText('SSH');
  expect(await kept(page)).toEqual({ alpha: { root: `${SITE}/css`, fileRoot: 'C:\\' } });

  await projectAction(page, '프로젝트 편집');
  const all = dialog(page).getByRole('checkbox', { name: /내 PC를 루트로 사용/ });
  await all.check();
  await expect(choose(page)).toBeDisabled();
  await button(page, '변경하기').click();
  await expect(badge(page, 'Styles')).toBeHidden();
  await expect(project(page, 'Styles')).toHaveAttribute('title', /내 PC$/);
  expect(await kept(page)).toEqual({});
  await projectAction(page, '프로젝트 편집');
  await all.uncheck();
  await field(page).fill('D:\\Work');
  await button(page, '변경하기').click();
  await newTab(page).click();
  await expect(address(page)).toHaveValue('D:\\Work');
});

test('a login for the chosen server is asked over the dialog, and why it did not work is told there', async ({ page }) => {
  await start(page);
  await projectAction(page, '프로젝트 편집');
  await nextLogin(page, { fault: 'host_unreachable' });
  await pick(page, 'other-server');
  await expect(dialog(page).getByRole('alert')).toContainText('서버가 응답하지 않습니다');
  await expect(field(page)).toHaveValue('C:\\Alpha');
  await nextLogin(page, { asks: [{ kind: 'password' }] });
  await pick(page, 'other-server');
  const login = page.getByRole('dialog', { name: 'other-server에 로그인' });
  await login.getByLabel('비밀번호', { exact: true }).fill('right');
  await login.getByRole('button', { name: '접속', exact: true }).click();
  await expect(field(page)).toHaveValue(HOME);
  await expect(dialog(page).getByRole('alert')).toHaveCount(0);
  // Whoever closes the question knows why nothing was chosen.
  await pick(page, 'test-server');
  await page.getByRole('dialog', { name: 'test-server에 로그인' }).getByRole('button', { name: '취소', exact: true }).click();
  await expect(dialog(page).getByRole('status')).toHaveCount(0);
  await expect(dialog(page).getByRole('alert')).toHaveCount(0);
  await expect(field(page)).toHaveValue(HOME);
});

test('the list of servers closes alone', async ({ page }) => {
  await start(page);
  await projectAction(page, '프로젝트 편집');
  await choose(page).focus();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('menuitem')).toHaveText(['other-server', 'test-server']);
  await expect(page.getByRole('menuitem').first()).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('menu')).toHaveCount(0);
  await expect(dialog(page)).toBeVisible();
  await expect(choose(page)).toBeFocused();
});

test('without a server the button says where to add one', async ({ page }) => {
  await start(page, { list: [] });
  await projectAction(page, '프로젝트 편집');
  await expect(choose(page)).toBeDisabled();
  await expect(choose(page)).toHaveAttribute('title', /서버 추가…/);
});

test('what is typed while the chosen server connects is kept', async ({ page }) => {
  await start(page);
  await projectAction(page, '프로젝트 편집');
  await nextLogin(page, { late: true });
  await pick(page, 'other-server');
  await expect(dialog(page).getByRole('status')).toContainText('other-server');
  await field(page).fill('D:\\Typed');
  await endLogin(page);
  await nothingComes(page);
  await expect(field(page)).toHaveValue('D:\\Typed');
});

test('after a restart the project is at the server again, and only while its file has the same root', async ({ page }) => {
  await start(page, { root: { root: SITE, fileRoot: 'C:\\Alpha' } });
  await expect(badge(page, 'Alpha')).toHaveText('SSH');
  await newTab(page).click();
  await expect(address(page)).toHaveValue(SITE);
  // A version before 2.4 has given the project another folder since.
  await page.evaluate(root => localStorage.setItem('projectpane.remoteRoot.v1.alpha', root), JSON.stringify({ root: SITE, fileRoot: 'D:\\Before' }));
  await page.reload();
  await expect(project(page, 'Alpha')).toHaveAttribute('title', 'Alpha\nWindows · C:\\Alpha');
  await expect(badge(page, 'Alpha')).toBeHidden();
  await newTab(page).click();
  await expect(address(page)).toHaveValue('C:\\Alpha');
});

test('a copy of the project has the same root, and it goes with the project', async ({ page }) => {
  await start(page, { root: { root: SITE, fileRoot: 'C:\\Alpha' } });
  await projectAction(page, '복제');
  await page.getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill('Copy');
  await page.getByRole('button', { name: '복제하기', exact: true }).click();
  await expect(badge(page, 'Copy')).toHaveText('SSH');
  await newTab(page).click();
  await expect(address(page)).toHaveValue(SITE);
  await projectAction(page, '목록에서 제거');
  await page.getByRole('button', { name: '제거하기', exact: true }).click();
  await expect(project(page, 'Copy')).toHaveCount(0);
  expect(await kept(page)).toEqual({ alpha: { root: SITE, fileRoot: 'C:\\Alpha' } });
});

test('the server of the root stays in use with the project, whatever the tabs show', async ({ page }) => {
  await start(page, { root: { root: SITE, fileRoot: 'C:\\Alpha' } });
  await go(page, 'C:\\Alpha\\docs');
  // No tab shows the server, but the project is there.
  await expect.poll(async () => (await serversInUse(page)).at(-1)).toEqual([['test-server'], []]);
  await project(page, 'Beta').click();
  await expect.poll(async () => (await serversInUse(page)).at(-1)).toEqual([[], ['test-server']]);
  await project(page, 'Alpha').click();
  await expect.poll(async () => (await serversInUse(page)).at(-1)).toEqual([['test-server'], []]);
  await projectAction(page, '프로젝트 편집');
  await dialog(page).getByRole('checkbox', { name: /내 PC를 루트로 사용/ }).check();
  await button(page, '변경하기').click();
  await expect.poll(async () => (await serversInUse(page)).at(-1)).toEqual([[], []]);
});

test('the server of the root is not in use any more when the project is gone', async ({ page }) => {
  await start(page, { root: { root: SITE, fileRoot: 'C:\\Alpha' } });
  await go(page, 'C:\\Alpha\\docs');
  await expect.poll(async () => (await serversInUse(page)).at(-1)).toEqual([['test-server'], []]);
  await projectAction(page, '목록에서 제거');
  await page.getByRole('button', { name: '제거하기', exact: true }).click();
  await expect(project(page, 'Alpha')).toHaveCount(0);
  await expect.poll(async () => (await serversInUse(page)).at(-1)).toEqual([[], []]);
});

test('the tree begins at the folder on the server under the name of the project, and can be connected there', async ({ page }) => {
  await start(page, { root: { root: SITE, fileRoot: 'C:\\Alpha' }, silent: { 'test-server': 'login_needed' } });
  await go(page, 'C:\\Alpha\\docs');
  await page.keyboard.press('Control+Shift+E');
  const tree = page.getByRole('tree', { name: '폴더 트리' }), names = () => tree.locator('.tree-name').allTextContents();
  await expect.poll(names).toEqual(['Alpha', 'C:\\', 'Alpha', 'docs']);
  await nextLogin(page, {});
  await tree.getByRole('button', { name: '연결', exact: true }).click();
  await expect.poll(names).toEqual(['Alpha', 'css', 'C:\\', 'Alpha', 'docs']);
  await tree.getByRole('treeitem').filter({ has: page.getByText('css', { exact: true }) }).click();
  await expect(address(page)).toHaveValue(`${SITE}/css`);
  // The drive goes with the next folder that is not chosen in the tree.
  await go(page, SITE);
  await expect.poll(names).toEqual(['Alpha', 'css']);
  expect(new Set(await treeReads(page))).toEqual(new Set([SITE]));
});

test('files are found below the root on the server whatever the tab shows, and open there', async ({ page }) => {
  await start(page, { root: { root: SITE, fileRoot: 'C:\\Alpha' } });
  await go(page, 'C:\\Alpha\\docs');
  await page.keyboard.press('Control+Shift+F');
  const palette = page.getByRole('dialog', { name: '빠른 이동과 명령' });
  await palette.getByRole('combobox', { name: '파일 이름 검색' }).fill('main');
  const found = palette.getByRole('option');
  await expect(found).toHaveCount(1);
  await expect(found.locator('.find-folder')).toHaveText('css');
  expect(await searches(page)).toEqual([[SITE, 'main']]);
  await page.keyboard.press('Enter');
  await expect(address(page)).toHaveValue(`${SITE}/css`);
  await expect(row(page, 'main.css')).toHaveAttribute('aria-selected', 'true');
});

test('relative paths of items on the server begin at the root, and those of this PC at their folder', async ({ page }) => {
  await start(page, { root: { root: SITE, fileRoot: 'C:\\Alpha' } });
  await go(page, `${SITE}/css`);
  await row(page, 'main.css').click({ button: 'right' });
  await page.getByRole('menuitem', { name: '상대경로 복사 (프로젝트 루트 기준)', exact: true }).click();
  await expect.poll(() => copiedTexts(page)).toEqual(['css/main.css']);
  // Outside the root there is nothing to begin at.
  await go(page, 'sftp://test-server/srv');
  await row(page, 'site').click({ button: 'right' });
  await expect(page.getByRole('menuitem', { name: '서버 경로 복사' })).toBeVisible();
  await expect(page.getByRole('menuitem', { name: /상대경로/ })).toHaveCount(0);
  await page.keyboard.press('Escape');
  await go(page, 'C:\\Alpha');
  await row(page, 'readme.txt').click({ button: 'right' });
  await expect(page.getByRole('menuitem', { name: '상대경로 복사 (현재 폴더 기준)', exact: true })).toBeVisible();
});

test('while servers are hidden the project shows the root of its file', async ({ page }) => {
  await start(page, { root: { root: SITE, fileRoot: 'C:\\Alpha' }, servers: false });
  await expect(badge(page, 'Alpha')).toBeHidden();
  await newTab(page).click();
  await expect(address(page)).toHaveValue('C:\\Alpha');
  await projectAction(page, '프로젝트 편집');
  await expect(field(page)).toHaveValue('C:\\Alpha');
  await expect(choose(page)).toHaveCount(0);
  await button(page, '변경하기').click();
  expect(await kept(page)).toEqual({ alpha: { root: SITE, fileRoot: 'C:\\Alpha' } });
});
