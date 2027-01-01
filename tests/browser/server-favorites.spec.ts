import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { installRemote, nothingRefused, remoteCalls, remoteFault, remoteFile, remoteFolder, showList, type RemoteWorld } from './remote-fixture';
import { openMore, openTransferDialog } from './v2-ui-fixture';

// Favorite folders on servers. They are in one list with those of this PC, but
// kept with the servers: older versions refuse a list with an address they do not know.
const WORLD: RemoteWorld = {
  list: [{ name: 'test-server' }],
  folders: { 'sftp://test-server/': [remoteFolder('srv')], 'sftp://test-server/srv': [remoteFolder('site')], 'sftp://test-server/srv/site': [remoteFile('index.html')] },
};
type Folder = { readonly name: string; readonly path: string };
const HERE: Folder = { name: '문서', path: 'C:\\Documents' }, SITE: Folder = { name: '사이트', path: 'sftp://test-server/srv/site' };

async function start(page: Page, favorites: readonly Folder[] = [], world: Parameters<typeof installRemote>[1] = {}) {
  await installOperations(page);
  await page.addInitScript(here => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'), previous = bridge.invoke;
    let saved = { schemaVersion: 1, revision: 0, folders: [here] };
    Object.assign(window, { savedHere: () => saved.folders });
    bridge.invoke = async (command: string, args?: { request: { folders: { name: string; path: string }[] } }) => {
      if (command === 'save_favorites') saved = { ...saved, revision: saved.revision + 1, folders: args!.request.folders };
      return command === 'save_favorites' || command === 'list_favorites' ? saved : previous(command, args);
    };
  }, HERE);
  await installRemote(page, { ...WORLD, favorites, ...world });
  await page.goto('/');
  await expect(star(page, '등록')).toBeEnabled();
}
const pane = (page: Page) => page.getByRole('region', { name: '패널 1', exact: true });
const star = (page: Page, does: '등록' | '해제') => pane(page).getByRole('button', { name: `현재 폴더 즐겨찾기 ${does}`, exact: true });
const address = (page: Page) => page.getByRole('textbox', { name: '패널 1 주소', exact: true });
const manager = (page: Page) => page.getByRole('dialog', { name: '폴더 즐겨찾기', exact: true });
const shown = (page: Page) => manager(page).locator('.favorite-description');
const found = (page: Page) => page.getByRole('listbox', { name: '빠른 이동 결과', exact: true }).getByRole('option');
const button = (page: Page, name: string) => manager(page).getByRole('button', { name, exact: true });
/** What is kept for this PC, and what was asked of the core for the servers. */
const kept = (page: Page): Promise<Folder[]> => page.evaluate(() => Reflect.get(window, 'savedHere')());
const changes = async (page: Page) => (await remoteCalls(page)).filter(([command]) => command.endsWith('_favorite'));
async function go(page: Page, path: string) {
  await address(page).fill(path);
  await address(page).press('Enter');
}

test.afterEach(nothingRefused);

test('the star keeps a folder on a server with the servers', async ({ page }) => {
  await start(page);
  await go(page, SITE.path);
  await star(page, '등록').click();
  await expect(star(page, '해제')).toHaveAttribute('aria-pressed', 'true');
  await go(page, 'sftp://test-server/');
  await star(page, '등록').click();
  await go(page, SITE.path);
  await star(page, '해제').click();
  await expect(star(page, '등록')).toBeEnabled();
  expect(await changes(page)).toEqual([
    ['save_server_favorite', { favorite: { name: 'site', path: SITE.path }, replaces: null }],
    ['save_server_favorite', { favorite: { name: 'test-server', path: 'sftp://test-server/' }, replaces: null }],
    ['remove_server_favorite', { path: SITE.path }],
  ]);
  expect(await kept(page)).toEqual([HERE]);
});

test('both kinds are one list, and open alike', async ({ page }) => {
  await start(page, [SITE]);
  await openMore(page, 'favorites');
  await expect(shown(page)).toHaveText([HERE, SITE].map(({ name, path }) => `${name}${path}`));
  await button(page, '닫기').click();
  await pane(page).getByRole('button', { name: '폴더 즐겨찾기 열기', exact: true }).click();
  await button(page, '새 탭').nth(1).click();
  await expect(address(page)).toHaveValue(SITE.path);
  await expect(pane(page).getByTitle('index.html', { exact: true })).toBeVisible();
  await expect(star(page, '해제')).toBeEnabled();
});

test('a favorite can be renamed, and moved between this PC and a server', async ({ page }) => {
  await start(page, [SITE]);
  await openMore(page, 'favorites');
  const change = async (index: number, name: string, path: string) => {
    await button(page, '수정').nth(index).click();
    await manager(page).getByLabel('즐겨찾기 이름', { exact: true }).fill(name);
    await manager(page).getByLabel('폴더 경로', { exact: true }).fill(path);
    await button(page, '저장').click();
  };
  await change(1, '웹', SITE.path);
  await expect(shown(page)).toHaveText([`문서${HERE.path}`, `웹${SITE.path}`]);
  // The same folder is refused, and one that only differs in case is another one.
  await change(0, '문서', 'sftp://test-server/srv//site/');
  await expect(manager(page).getByRole('alert')).toContainText('이미 등록');
  await manager(page).getByLabel('폴더 경로', { exact: true }).fill('sftp://test-server/srv/Site');
  await button(page, '저장').click();
  await expect(shown(page)).toHaveText([`웹${SITE.path}`, '문서sftp://test-server/srv/Site']);
  expect(await kept(page)).toEqual([]);
  await change(0, '웹', 'C:\\Web');
  await expect(shown(page)).toHaveText(['웹C:\\Web', '문서sftp://test-server/srv/Site']);
  expect(await kept(page)).toEqual([{ name: '웹', path: 'C:\\Web' }]);
  await button(page, '해제').nth(1).click();
  await expect(shown(page)).toHaveText(['웹C:\\Web']);
  expect((await changes(page)).map(([command, args]) => [command, args?.replaces ?? args?.path])).toEqual([
    ['save_server_favorite', SITE.path], ['save_server_favorite', undefined], ['remove_server_favorite', SITE.path], ['remove_server_favorite', 'sftp://test-server/srv/Site'],
  ]);
});

test('the path of a favorite can be typed as Windows writes it, and one that nobody edits stays as it is', async ({ page }) => {
  const odd = 'sftp://test-server/C:\\Users';
  await start(page, [{ name: '이상한 이름', path: odd }]);
  await openMore(page, 'favorites');
  await button(page, '수정').nth(1).click();
  await manager(page).getByLabel('즐겨찾기 이름', { exact: true }).fill('사용자');
  await button(page, '저장').click();
  await expect(shown(page)).toHaveText([`문서${HERE.path}`, `사용자${odd}`]);
  await button(page, '즐겨찾기 추가').click();
  await manager(page).getByLabel('즐겨찾기 이름', { exact: true }).fill('배포');
  await manager(page).getByLabel('폴더 경로', { exact: true }).fill(`${odd}\\deploy`);
  await button(page, '저장').click();
  await expect(shown(page)).toHaveText([`문서${HERE.path}`, `사용자${odd}`, '배포sftp://test-server/C:/Users/deploy']);
  expect((await changes(page)).map(([, args]) => args?.replaces)).toEqual([odd, null]);
});

test('a favorite that is not taken stays where it is', async ({ page }) => {
  await start(page, [SITE]);
  await openMore(page, 'favorites');
  await expect(shown(page)).toHaveCount(2);
  await remoteFault(page, 'save_server_favorite', 'io_error');
  await button(page, '수정').first().click();
  await manager(page).getByLabel('폴더 경로', { exact: true }).fill('sftp://test-server/srv');
  await button(page, '저장').click();
  await expect(manager(page).getByRole('alert')).toContainText('즐겨찾기 저장을 확인하지 못했습니다');
  await button(page, '편집 취소').click();
  await expect(shown(page)).toHaveText([HERE, SITE].map(({ name, path }) => `${name}${path}`));
  expect(await kept(page)).toEqual([HERE]);
  await button(page, '다시 불러오기').click();
  await expect(manager(page).getByRole('alert')).toHaveCount(0);
});

test('the palette opens before the favorites on servers are there', async ({ page }) => {
  await start(page, [SITE], { slowList: true });
  await page.keyboard.press('Control+Shift+P');
  await expect(found(page).filter({ hasText: HERE.path })).toHaveCount(1);
  await expect(found(page).filter({ hasText: SITE.path })).toHaveCount(0);
  await showList(page);
  await page.getByRole('combobox', { name: '빠른 이동 검색', exact: true }).fill('사이트');
  await expect(found(page)).toHaveText([`즐겨찾기${SITE.name}${SITE.path}`]);
  await page.keyboard.press('Enter');
  await expect(address(page)).toHaveValue(SITE.path);
});

test('what is chosen in the palette stays chosen when the favorites on servers come', async ({ page }) => {
  await start(page, [SITE], { slowList: true });
  await page.keyboard.press('Control+Shift+P');
  const chosen = found(page).and(page.locator('[aria-selected=true]')), last = await found(page).last().textContent();
  await page.keyboard.press('ArrowUp');
  await expect(chosen).toHaveText(last!);
  const count = await found(page).count();
  await showList(page);
  await expect(found(page)).toHaveCount(count + 1);
  await expect(chosen).toHaveText(last!);
  await page.keyboard.press('ArrowDown');
  await expect(chosen).toHaveText((await found(page).first().textContent())!);
  // Another search begins at the top again.
  await page.keyboard.press('ArrowDown');
  await page.getByRole('combobox', { name: '빠른 이동 검색', exact: true }).fill('문서');
  await expect(chosen).toHaveText((await found(page).first().textContent())!);
});

test('a folder on a server is no destination for files yet', async ({ page }) => {
  await start(page, [SITE]);
  await openMore(page, 'favorites');
  await expect(shown(page)).toHaveCount(2);
  await button(page, '닫기').click();
  await page.locator('[data-pane="0"] .file-row').first().click();
  await openTransferDialog(page, 'copy');
  const folders = page.getByRole('dialog', { name: '파일 복사', exact: true }).getByLabel('즐겨찾는 대상 폴더').locator('option');
  await expect(folders).toHaveText(['폴더를 선택하여 경로 채우기', `${HERE.name} — ${HERE.path}`]);
});

test('without servers nothing is asked and their addresses are refused', async ({ page }) => {
  await start(page, [SITE], { servers: false });
  await page.keyboard.press('Control+Shift+P');
  await expect(found(page).filter({ hasText: HERE.path })).toHaveCount(1);
  await page.keyboard.press('Escape');
  await openMore(page, 'favorites');
  await expect(shown(page)).toHaveText([`${HERE.name}${HERE.path}`]);
  await button(page, '즐겨찾기 추가').click();
  await manager(page).getByLabel('즐겨찾기 이름', { exact: true }).fill('웹');
  await manager(page).getByLabel('폴더 경로', { exact: true }).fill(SITE.path);
  await button(page, '저장').click();
  await expect(manager(page).getByRole('alert')).toContainText('올바른 절대 폴더 경로');
  expect(await remoteCalls(page)).toEqual([]);
});
