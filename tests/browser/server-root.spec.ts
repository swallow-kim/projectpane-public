import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { answerNext, callsOf, changeFolder, copiedTexts, endLogin, goOn, holdAnswers, holdReadings, installRemote, nextLogin, nothingComes, nothingRefused, remoteFault, remoteFile, remoteFolder, searches, serversInUse, treeReads, type RemoteWorld } from './remote-fixture';
import { installFeatures, setFeatureFolder } from './v2-feature-fixture';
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

/** With a `root` the project Alpha has it already. What is saved is there after a reload, as after a restart of the app. */
async function start(page: Page, { root, readOnly = false, ...world }: { readonly root?: Kept; readonly readOnly?: boolean } & Parameters<typeof installRemote>[1] = {}) {
  await page.addInitScript(root => {
    for (const name of ['p3PersistSessions', 'p3PersistProjects']) Reflect.set(window, name, true);
    if (root && !sessionStorage.getItem('begun')) localStorage.setItem('projectpane.remoteRoot.v1.alpha', JSON.stringify(root));
    sessionStorage.setItem('begun', 'yes');
  }, root);
  await installProjects(page, false, readOnly);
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
async function go(page: Page, path: string, number = 1) {
  await address(page, number).fill(path);
  await address(page, number).press('Enter');
}
async function pick(page: Page, item: string) {
  await choose(page).click();
  await page.getByRole('menuitem', { name: item, exact: true }).click();
}
async function create(page: Page, name: string, root = SITE) {
  await projectAction(page, '새 프로젝트');
  await dialog(page).getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill(name);
  await field(page).fill(root);
  await button(page, '만들기').click();
  await expect(project(page, name)).toHaveAttribute('aria-selected', 'true');
}
async function copy(page: Page, name: string) {
  await projectAction(page, '복제');
  await page.getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill(name);
  await page.getByRole('button', { name: '복제하기', exact: true }).click();
  await expect(project(page, name)).toHaveAttribute('aria-selected', 'true');
}
/** The ids of the projects with a saved session. */
const saved = (page: Page) => page.evaluate(() => [...(Reflect.get(window, 'p3Sessions') as Map<string, unknown>).keys()]);
/** What an older version does to a project, which knows nothing of servers. */
const byOlderVersion = (page: Page, id: string, { rootPath, homeRoot }: { readonly rootPath?: string; readonly homeRoot?: boolean }) => page.evaluate(({ id, rootPath, homeRoot }) => {
  const stored = JSON.parse(sessionStorage.getItem('projectpane.test.sessions')!) as { projects: [string, { rootPath: string }][] };
  if (rootPath) stored.projects.find(([other]) => other === id)![1].rootPath = rootPath;
  sessionStorage.setItem('projectpane.test.sessions', JSON.stringify(stored));
  if (homeRoot) localStorage.setItem(`projectpane.homeRoot.v1.${id}`, '1');
}, { id, rootPath, homeRoot });
/** The app ends without saving anything more, and starts again. */
async function crash(page: Page) {
  await page.evaluate(() => Reflect.set(window, 'p3FailSave', true));
  await page.reload();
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

test('a folder that was chosen is the root exactly as it is called', async ({ page }) => {
  // A typed address would name the other one.
  const [strange, plain] = [`${SITE}/ docs `, `${SITE}/docs`];
  await start(page, { folders: { [SITE]: [remoteFolder(' docs '), remoteFolder('docs')], [strange]: [remoteFile('strange.txt')], [plain]: [remoteFile('plain.txt')] } });
  await go(page, SITE);
  await pane(page).getByRole('option').first().dblclick();
  await expect(row(page, 'strange.txt')).toBeVisible();
  await projectAction(page, '새 프로젝트');
  await dialog(page).getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill('Strange');
  await pick(page, strange);
  await button(page, '만들기').click();
  await expect(badge(page, 'Strange')).toHaveText('SSH');
  await expect(row(page, 'strange.txt')).toBeVisible();
  expect(await kept(page)).toEqual({ 'created-2': { root: strange, fileRoot: 'C:\\' } });
  // Also when only the name is changed after that.
  await projectAction(page, '프로젝트 편집');
  await dialog(page).getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill('Renamed');
  await button(page, '변경하기').click();
  await expect(badge(page, 'Renamed')).toHaveText('SSH');
  expect(await kept(page)).toEqual({ 'created-2': { root: strange, fileRoot: 'C:\\' } });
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

test('nobody asks about servers before the button is pressed, and without one it says where to add one', async ({ page }) => {
  await start(page, { list: [] });
  for (const [action, submit] of [['새 프로젝트', '취소'], ['프로젝트 편집', '변경하기']] as const) {
    await projectAction(page, action);
    await dialog(page).getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill('Alpha');
    await button(page, submit).click();
    await expect(dialog(page)).toHaveCount(0);
  }
  await projectAction(page, '프로젝트 편집');
  await nothingComes(page);
  expect(await callsOf(page, 'list_servers')).toEqual([]);
  await choose(page).click();
  await expect(dialog(page).getByRole('status')).toContainText('서버 추가…');
  await expect(page.getByRole('menu')).toHaveCount(0);
  await expect(choose(page)).toBeFocused();
});

test('a list of servers that cannot be read is told at the button, and can be tried again', async ({ page }) => {
  await start(page);
  await projectAction(page, '프로젝트 편집');
  await remoteFault(page, 'list_servers', 'io_error');
  await choose(page).click();
  await expect(dialog(page).getByRole('status')).toContainText('서버 목록을 읽지 못했습니다');
  await expect(page.getByRole('menu')).toHaveCount(0);
  await remoteFault(page, 'list_servers');
  await choose(page).click();
  await expect(page.getByRole('menuitem')).toHaveText(['other-server', 'test-server']);
  await expect(dialog(page).getByRole('status')).toHaveCount(0);
});

test('what is typed while the chosen server connects is kept', async ({ page }) => {
  await start(page);
  await projectAction(page, '프로젝트 편집');
  await nextLogin(page, { late: true });
  await pick(page, 'other-server');
  await expect(dialog(page).getByRole('status')).toContainText('other-server');
  await field(page).fill('D:\\Typed');
  // That is chosen now, and nobody waits for the server.
  await expect(dialog(page).getByRole('status')).toHaveCount(0);
  await expect(button(page, '변경하기')).toBeEnabled();
  await endLogin(page);
  await nothingComes(page);
  await expect(field(page)).toHaveValue('D:\\Typed');
});

test('nothing is saved while the chosen server connects', async ({ page }) => {
  await start(page);
  await projectAction(page, '프로젝트 편집');
  await nextLogin(page, { late: true });
  await pick(page, 'other-server');
  await expect(dialog(page).getByRole('status')).toContainText('other-server');
  // What was there before is not what the person has chosen.
  await expect(field(page)).toHaveValue('C:\\Alpha');
  await expect(button(page, '변경하기')).toBeDisabled();
  await field(page).press('Enter');
  await nothingComes(page);
  await expect(dialog(page)).toBeVisible();
  await endLogin(page);
  await expect(field(page)).toHaveValue(HOME);
  await button(page, '변경하기').click();
  await expect(project(page, 'Alpha')).toHaveAttribute('title', `Alpha\nSSH · ${HOME}`);
});

test('This PC can be chosen while the chosen server connects', async ({ page }) => {
  await start(page);
  await projectAction(page, '프로젝트 편집');
  await nextLogin(page, { late: true });
  await pick(page, 'other-server');
  await expect(button(page, '변경하기')).toBeDisabled();
  await dialog(page).getByRole('checkbox', { name: /내 PC를 루트로 사용/ }).check();
  await expect(dialog(page).getByRole('status')).toHaveCount(0);
  await button(page, '변경하기').click();
  await endLogin(page);
  await expect(project(page, 'Alpha')).toHaveAttribute('title', /내 PC$/);
  expect(await kept(page)).toEqual({});
});

test('a login asks nothing any more once the dialog that wanted it is closed', async ({ page }) => {
  await start(page);
  await projectAction(page, '프로젝트 편집');
  await nextLogin(page, { asks: [{ kind: 'password' }] });
  await holdAnswers(page, 'login_prompts');
  const held = () => page.evaluate(() => Reflect.get(window, 'heldBack')() as number);
  await pick(page, 'other-server');
  await expect.poll(held).toBe(1);
  await answerNext(page);
  // The question is there, and the window does not know of it yet.
  await expect.poll(held).toBe(1);
  await page.keyboard.press('Escape');
  await expect(dialog(page)).toHaveCount(0);
  await answerNext(page);
  await expect.poll(() => callsOf(page, 'answer_login_prompt')).toEqual([{ id: 'question-1', answer: null, save: false }]);
  await nothingComes(page);
  await expect(page.getByRole('dialog')).toHaveCount(0);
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

test('a new project opens at the server also when the app ended before its tabs were saved', async ({ page }) => {
  await start(page);
  // Not even the first save works.
  await page.evaluate(() => Reflect.set(window, 'p3FailSave', true));
  await create(page, 'Shop');
  await expect(address(page)).toHaveValue(SITE);
  expect(await saved(page)).toEqual([]);
  await page.reload();
  await expect(badge(page, 'Shop')).toHaveText('SSH');
  for (const number of [1, 2]) await expect(address(page, number)).toHaveValue(SITE);
  // The panes that come later open there, too.
  await page.getByRole('button', { name: '4패널', exact: true }).click();
  for (const number of [3, 4]) await expect(address(page, number)).toHaveValue(SITE);
  // From its first save on it opens as it was left.
  await go(page, `${SITE}/css`);
  await expect.poll(() => saved(page)).toEqual(['created-2']);
  await expect.poll(async () => JSON.stringify(await page.evaluate(() => localStorage.getItem('projectpane.remoteTabs.v1.created-2')))).toContain('/css');
  await crash(page);
  await expect(address(page)).toHaveValue(`${SITE}/css`);
  await expect(address(page, 4)).toHaveValue(SITE);
  await newTab(page).click();
  await expect(address(page)).toHaveValue(SITE);
});

test('a project that an older version has changed is where that one has put it, and so are its copies', async ({ page }) => {
  await start(page);
  await create(page, 'Shop');
  await expect.poll(() => saved(page)).toEqual(['created-2']);
  // It knows This PC as a root. The folder on the server is still kept, and does not count any more.
  await byOlderVersion(page, 'created-2', { homeRoot: true });
  await crash(page);
  await expect(project(page, 'Shop')).toHaveAttribute('title', /내 PC$/);
  await copy(page, 'Copy');
  await expect(project(page, 'Copy')).toHaveAttribute('title', /내 PC$/);
  await expect(badge(page, 'Copy')).toBeHidden();
  await newTab(page).click();
  await expect(address(page)).toHaveValue('');

  await create(page, 'Other');
  await expect.poll(() => saved(page)).toContain('created-4');
  await byOlderVersion(page, 'created-4', { rootPath: 'D:\\Before' });
  await crash(page);
  await expect(project(page, 'Other')).toHaveAttribute('title', 'Other\nWindows · D:\\Before');
  await copy(page, 'Second');
  await expect(project(page, 'Second')).toHaveAttribute('title', 'Second\nWindows · D:\\Before');
  await newTab(page).click();
  await expect(address(page)).toHaveValue('D:\\Before');
});

test('what is recovered as a new project has the root that counted', async ({ page }) => {
  await start(page, { root: { root: SITE, fileRoot: 'C:\\Alpha' }, readOnly: true });
  await go(page, `${SITE}/css`);
  await page.getByRole('button', { name: '현재 상태를 새 프로젝트로 저장', exact: true }).click();
  await expect(badge(page, '복구한 프로젝트')).toHaveText('SSH');
  await expect(address(page)).toHaveValue(`${SITE}/css`);
  // The older version has chosen This PC for the other one since.
  await project(page, 'Alpha').click();
  await byOlderVersion(page, 'alpha', { homeRoot: true });
  await crash(page);
  await expect(project(page, 'Alpha')).toHaveAttribute('title', /내 PC$/);
  await page.getByRole('button', { name: '현재 상태를 새 프로젝트로 저장', exact: true }).click();
  await expect(project(page, '복구한 프로젝트')).toHaveCount(2);
  await expect(project(page, '복구한 프로젝트').last()).toHaveAttribute('title', /내 PC$/);
  await expect(project(page, '복구한 프로젝트').last().locator('.project-tab-kind')).toBeHidden();
});

test('a root that could not be stored is told and stored with the next try', async ({ page }) => {
  await start(page, { root: { root: SITE, fileRoot: 'C:\\' } });
  await page.evaluate(() => {
    const set = Storage.prototype.setItem;
    Reflect.set(window, 'storeAgain', () => { Storage.prototype.setItem = set; });
    Storage.prototype.setItem = function (key: string, value: string) { if (key.startsWith('projectpane.remoteRoot')) throw new Error('full'); set.call(this, key, value); };
  });
  await projectAction(page, '프로젝트 편집');
  await field(page).fill(HOME);
  await button(page, '변경하기').click();
  // It counts as long as the app runs.
  await expect(project(page, 'Alpha')).toHaveAttribute('title', `Alpha\nSSH · ${HOME}`);
  const told = page.getByRole('alert').filter({ hasText: '루트' });
  await expect(told).toContainText('저장하지 못했습니다');
  const again = told.getByRole('button', { name: '다시 시도', exact: true });
  await again.click();
  await expect(told).toBeVisible();
  expect(await kept(page)).toEqual({ alpha: { root: SITE, fileRoot: 'C:\\' } });

  await page.evaluate(() => (Reflect.get(window, 'storeAgain') as () => void)());
  await again.click();
  await expect(told).toHaveCount(0);
  expect(await kept(page)).toEqual({ alpha: { root: HOME, fileRoot: 'C:\\' } });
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

test('a server is in use as soon as it is the root, without a tab there and before the list of projects says so', async ({ page }) => {
  await start(page);
  await projectAction(page, '프로젝트 편집');
  await field(page).fill(SITE);
  await holdAnswers(page, 'list_projects');
  await button(page, '변경하기').click();
  await expect.poll(async () => (await serversInUse(page)).at(-1)).toEqual([['test-server'], []]);
  await answerNext(page);
  await expect(badge(page, 'Alpha')).toHaveText('SSH');
  await nothingComes(page);
  expect((await serversInUse(page)).at(-1)).toEqual([['test-server'], []]);
});

test('the server of a root that was just chosen is kept for the project while another one is open', async ({ page }) => {
  await start(page);
  await projectAction(page, '프로젝트 편집');
  await field(page).fill(SITE);
  await button(page, '변경하기').click();
  await expect(badge(page, 'Alpha')).toHaveText('SSH');
  await project(page, 'Beta').click();
  await expect(project(page, 'Beta')).toHaveAttribute('aria-selected', 'true');
  await expect.poll(async () => (await serversInUse(page)).at(-1)).toEqual([[], ['test-server']]);
});

test('a pane that was taken to This PC is still there when it comes back', async ({ page }) => {
  await start(page, { root: { root: SITE, fileRoot: 'C:\\Alpha' } });
  await page.getByRole('button', { name: '2패널', exact: true }).click();
  await go(page, 'sftp://test-server/', 2);
  await expect(pane(page, 2).getByTitle('srv', { exact: true })).toBeVisible();
  await address(page, 2).press('Alt+ArrowUp');
  await expect(address(page, 2)).toHaveValue('');
  const tabs = pane(page, 2).getByRole('tab');
  const before = await tabs.count();
  await page.getByRole('button', { name: '1패널', exact: true }).click();
  await expect(pane(page, 2)).toBeHidden();
  await page.getByRole('button', { name: '2패널', exact: true }).click();
  await expect(address(page, 2)).toHaveValue('');
  await expect(tabs).toHaveCount(before);
  // Back leads to where it was before.
  await pane(page, 2).getByRole('button', { name: '뒤로', exact: true }).click();
  await expect(address(page, 2)).toHaveValue('sftp://test-server/');
});

test('the server of the root is not in use any more when the project is gone', async ({ page }) => {
  await start(page, { root: { root: SITE, fileRoot: 'C:\\Alpha' } });
  await go(page, HOME);
  await expect(row(page, 'notes.txt')).toBeVisible();
  await expect.poll(async () => (await serversInUse(page)).at(-1)).toEqual([['other-server', 'test-server'], []]);
  await projectAction(page, '목록에서 제거');
  await page.getByRole('button', { name: '제거하기', exact: true }).click();
  await expect(project(page, 'Alpha')).toHaveCount(0);
  // The folders on the screen stay.
  await expect.poll(async () => (await serversInUse(page)).at(-1)).toEqual([['other-server'], []]);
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

/** Opens the tree of a project that is on the server. Its tab shows a folder of this PC. */
async function startTree(page: Page, world: RemoteWorld = {}) {
  await start(page, { root: { root: SITE, fileRoot: 'C:\\Alpha' }, ...world });
  await go(page, 'C:\\Alpha\\docs');
  await page.keyboard.press('Control+Shift+E');
}
const branches = (page: Page) => page.getByRole('tree', { name: '폴더 트리' }).locator('.tree-name').allTextContents();
const branch = (page: Page, name: string) => page.getByRole('tree', { name: '폴더 트리' }).getByRole('treeitem').filter({ has: page.getByText(name, { exact: true }) });

test('each folder on the way to the one that is shown is read once', async ({ page }) => {
  await start(page, { root: { root: 'sftp://test-server/srv', fileRoot: 'C:\\Alpha' } });
  await go(page, `${SITE}/css`);
  await expect(row(page, 'main.css')).toBeVisible();
  await page.keyboard.press('Control+Shift+E');
  await expect.poll(() => branches(page)).toEqual(['Alpha', 'site', 'css']);
  await nothingComes(page);
  expect(await treeReads(page)).toEqual(['sftp://test-server/srv', SITE]);
});

test('a server that says nothing does not keep the tree from following this PC', async ({ page }) => {
  await startTree(page);
  await expect.poll(() => branches(page)).toEqual(['Alpha', 'css', 'C:\\', 'Alpha', 'docs']);
  await setFeatureFolder(page, 'C:\\Alpha\\docs', [{ name: 'new', kind: 'folder' }]);
  await setFeatureFolder(page, 'C:\\Alpha\\docs\\new', []);
  await holdReadings(page);
  await branch(page, 'css').locator('.tree-arrow').click();
  await expect.poll(async () => (await treeReads(page)).at(-1)).toBe(`${SITE}/css`);
  await go(page, 'C:\\Alpha\\docs\\new');
  await expect.poll(() => branches(page)).toEqual(['Alpha', 'css', 'C:\\', 'Alpha', 'docs', 'new']);
  // What had to wait for that is read afterwards.
  await goOn(page);
  await expect(branch(page, 'css')).not.toHaveAttribute('aria-expanded');
});

test('the tree goes on reading when the project comes back before its server has answered', async ({ page }) => {
  await start(page, { root: { root: SITE, fileRoot: 'C:\\Alpha' } });
  await go(page, 'C:\\Alpha\\docs');
  await holdReadings(page);
  await page.keyboard.press('Control+Shift+E');
  await expect.poll(() => treeReads(page)).toEqual([SITE]);
  await project(page, 'Beta').click();
  await expect(project(page, 'Beta')).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Control+Shift+E');
  await expect.poll(() => branches(page)).toContain('Beta');
  // One tree shows both from now on.
  await project(page, 'Alpha').click();
  await expect.poll(async () => (await treeReads(page)).length).toBe(2);
  await project(page, 'Beta').click();
  await expect.poll(() => branches(page)).toContain('Beta');
  await project(page, 'Alpha').click();
  await expect.poll(async () => (await treeReads(page)).length).toBe(3);
  await goOn(page);
  await expect.poll(() => branches(page)).toEqual(['Alpha', 'css', 'C:\\', 'Alpha', 'docs']);
});

test('the tree begins anew when another server has the name of the one that it shows', async ({ page }) => {
  await page.addInitScript(() => {
    const api = Reflect.get(window, '__TAURI_INTERNALS__'), invoke = api?.invoke;
    if (invoke) api.invoke = async (command: string, args: unknown) => command === 'list_places' ? [] : invoke(command, args);
  });
  await startTree(page, { list: [{ name: 'test-server', state: 'connected', saved: { name: 'test-server', host: 'old.example.com', port: 22, user: 'deploy', startPath: '', auth: { kind: 'auto' } } }] });
  await expect.poll(() => branches(page)).toEqual(['Alpha', 'css', 'C:\\', 'Alpha', 'docs']);
  await branch(page, 'css').locator('.tree-arrow').click();
  await changeFolder(page, SITE, [remoteFolder('css'), remoteFolder('new')]);
  await changeFolder(page, `${SITE}/css`, [remoteFolder('print')]);
  await go(page, 'C:\\');
  await address(page).press('Alt+ArrowUp');
  await pane(page).getByRole('listbox', { name: '패널 1 내 PC' }).getByRole('option', { name: /^test-server/ }).click({ button: 'right' });
  await page.getByRole('menuitem', { name: '서버 정보…', exact: true }).click();
  await page.getByRole('dialog').getByLabel('주소', { exact: true }).fill('new.example.com');
  await page.getByRole('dialog').getByRole('button', { name: '저장', exact: true }).click();
  await expect.poll(() => branches(page)).toEqual(['Alpha', 'css', 'new']);
  await branch(page, 'css').locator('.tree-arrow').click();
  await expect.poll(() => branches(page)).toEqual(['Alpha', 'css', 'print', 'new']);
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
