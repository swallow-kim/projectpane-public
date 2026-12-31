import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { installRemote, nothingRefused, remoteFile, remoteFolder, remoteReads, serversInUse, type RemoteWorld } from './remote-fixture';
import { projectAction } from './v2-ui-fixture';

// Server tabs belong to their project. The project's document cannot name a
// folder on a server, so it holds an empty tab and the folder is kept beside it.
const SITE = 'sftp://test-server/srv/site', OTHER = 'sftp://other-server/';
const WORLD: RemoteWorld = {
  list: [{ name: 'other-server' }, { name: 'test-server' }],
  folders: { 'sftp://test-server/': [remoteFolder('srv')], [SITE]: [remoteFile('index.html')], [OTHER]: [remoteFile('other.txt')] },
};

async function start(page: Page, { ephemeral = false, ...world }: { readonly ephemeral?: boolean } & Parameters<typeof installRemote>[1] = {}) {
  await page.addInitScript(() => Reflect.set(window, 'p3PersistSessions', true));
  await installProjects(page, ephemeral);
  await installRemote(page, { ...WORLD, ...world });
  await page.goto('/');
  await expect(pane(page)).toBeVisible();
}
const pane = (page: Page) => page.getByRole('region', { name: '패널 1', exact: true });
const address = (page: Page) => page.getByRole('textbox', { name: '패널 1 주소', exact: true });
const tabs = (page: Page) => pane(page).getByRole('tab');
const project = (page: Page, name: string) => page.getByRole('tablist', { name: '프로젝트', exact: true }).getByRole('tab', { name, exact: true });
const row = (page: Page, name: string) => pane(page).getByTitle(name, { exact: true });
const inUse = async (page: Page) => (await serversInUse(page)).at(-1);
/** The folders kept beside the documents, by the name of the entry. */
const kept = (page: Page) => page.evaluate(() => Object.fromEntries(Object.entries(localStorage).filter(([key]) => key.startsWith('projectpane.remote')).map(([key, value]) => [key.replace('projectpane.', ''), Object.values(JSON.parse(value))])));
/** What the project's documents hold now. */
const documents = (page: Page) => page.evaluate(() => JSON.stringify([...Reflect.get(window, 'p3Sessions')]));
async function go(page: Page, path: string) {
  await address(page).fill(path);
  await address(page).press('Enter');
}
async function showSite(page: Page) {
  await go(page, SITE);
  await expect(row(page, 'index.html')).toBeVisible();
}

test.afterEach(nothingRefused);

test('after a restart the server tabs are there again, and only the visible one logs in', async ({ page }) => {
  await start(page);
  await showSite(page);
  await pane(page).getByRole('button', { name: '새 탭', exact: true }).click();
  await go(page, OTHER);
  await expect(row(page, 'other.txt')).toBeVisible();
  await tabs(page).first().click();
  await expect(address(page)).toHaveValue(SITE);
  await expect.poll(async () => (await documents(page)).split('"kind":"empty"').length).toBe(3);
  expect(await documents(page)).not.toContain('sftp:');

  await page.reload();
  await expect(row(page, 'index.html')).toBeVisible();
  await expect(address(page)).toHaveValue(SITE);
  await expect(tabs(page)).toHaveCount(2);
  expect((await remoteReads(page)).map(([path]) => path)).toEqual([SITE]);
  await expect.poll(() => inUse(page)).toEqual([['other-server', 'test-server'], []]);
  await tabs(page).nth(1).click();
  await expect(row(page, 'other.txt')).toBeVisible();
});

test('a project keeps its server tab while another one is open', async ({ page }) => {
  await start(page);
  expect(await serversInUse(page)).toEqual([]);
  await showSite(page);
  await expect.poll(() => inUse(page)).toEqual([['test-server'], []]);
  await project(page, 'Beta').click();
  await expect(address(page)).not.toHaveValue(SITE);
  await expect.poll(() => inUse(page)).toEqual([[], ['test-server']]);
  await project(page, 'Alpha').click();
  await expect(address(page)).toHaveValue(SITE);
  await expect(row(page, 'index.html')).toBeVisible();
  await expect.poll(() => inUse(page)).toEqual([['test-server'], []]);
  await go(page, 'C:\\Temporary');
  await expect.poll(() => inUse(page)).toEqual([[], []]);
});

test('a copy of a project has its server tabs, and they go with it', async ({ page }) => {
  await start(page);
  await showSite(page);
  await projectAction(page, '복제');
  await page.getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill('Copy');
  await page.getByRole('button', { name: '복제하기', exact: true }).click();
  await expect(project(page, 'Copy')).toHaveAttribute('aria-selected', 'true');
  await expect(address(page)).toHaveValue(SITE);
  await expect(row(page, 'index.html')).toBeVisible();
  expect(await kept(page)).toEqual({ 'remoteTabs.v1.alpha': [SITE], 'remoteTabs.v1.copy-2': [SITE] });
  await projectAction(page, '목록에서 제거');
  await page.getByRole('button', { name: '제거하기', exact: true }).click();
  await expect(project(page, 'Copy')).toHaveCount(0);
  expect(await kept(page)).toEqual({ 'remoteTabs.v1.alpha': [SITE] });
});

test('a preset has the server tabs it was saved with', async ({ page }) => {
  await start(page);
  await showSite(page);
  await projectAction(page, '현재 상태를 프리셋으로 저장');
  await page.getByRole('button', { name: '프리셋 저장하기', exact: true }).click();
  await expect.poll(() => kept(page)).toEqual({ 'remoteTabs.v1.alpha': [SITE], 'remotePresetTabs.v1.alpha': [SITE] });
  await go(page, 'C:\\Temporary');
  await expect.poll(() => kept(page)).toEqual({ 'remotePresetTabs.v1.alpha': [SITE] });
  await projectAction(page, '프리셋 복원');
  await page.getByRole('button', { name: '복원하기', exact: true }).click();
  await expect(address(page)).toHaveValue(SITE);
  await expect(row(page, 'index.html')).toBeVisible();
  await projectAction(page, '프리셋 삭제');
  await page.getByRole('button', { name: '프리셋 삭제하기', exact: true }).click();
  await expect.poll(() => kept(page)).toEqual({ 'remoteTabs.v1.alpha': [SITE] });
});

test('a new project keeps a server tab that could not be read yet', async ({ page }) => {
  await start(page, { silent: { 'test-server': 'login_needed' } });
  await projectAction(page, '새 프로젝트');
  await page.getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill('Servers');
  await page.getByRole('checkbox', { name: /내 PC를 루트로 사용/ }).check();
  await page.getByRole('button', { name: '만들기', exact: true }).click();
  await expect(project(page, 'Servers')).toHaveAttribute('aria-selected', 'true');
  const saved = () => page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string; args: { request: { projectId: string } } }[]).filter(({ command, args }) => command === 'save_project_session' && args.request.projectId === 'created-2').length);
  expect(await saved()).toBe(0);
  await go(page, SITE);
  await expect(pane(page).getByRole('button', { name: '연결', exact: true })).toBeVisible();
  // Its document has not changed, but the tab is only found by the name that it has there.
  await expect.poll(saved).toBe(1);
  expect(await kept(page)).toEqual({ 'remoteTabs.v1.created-2': [SITE] });
});

test('a server is in use in a workspace that is no project as well', async ({ page }) => {
  await start(page, { ephemeral: true });
  await showSite(page);
  await expect.poll(() => inUse(page)).toEqual([['test-server'], []]);
  expect(await kept(page)).toEqual({});
});

test('while servers are hidden their tabs show this PC and stay kept', async ({ page }) => {
  await start(page);
  await showSite(page);
  await expect.poll(async () => (await documents(page)).split('"kind":"empty"').length).toBe(2);
  await page.unroute('**/src/shared/features.ts');
  await page.reload();
  await expect(address(page)).toHaveValue('');
  await project(page, 'Beta').click();
  await project(page, 'Alpha').click();
  await expect(address(page)).toHaveValue('');
  expect(await kept(page)).toEqual({ 'remoteTabs.v1.alpha': [SITE] });
  expect(await serversInUse(page)).toEqual([]);
});
