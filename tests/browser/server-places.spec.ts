import { expect, test, type Page } from '@playwright/test';
import type { SavedServer } from '../../src/shared/remote-ipc';
import { installProjects } from './p3-project-fixture';
import { endLogin, installRemote, nextLogin, nothingRefused, remoteCalls, remoteFault, remoteFile, remoteFolder, type RemoteWorld } from './remote-fixture';

// The servers in "This PC". The core is a mock: nothing here connects to anything.
const web: SavedServer = { name: 'web', host: 'web.example.com', port: 2222, user: 'deploy', startPath: '/var/www', auth: { kind: 'password' } };
const WORLD: RemoteWorld = {
  list: [{ name: 'web', saved: web, state: 'connected' }, { name: 'test-server' }],
  folders: {
    'sftp://web/': [remoteFolder('var')],
    'sftp://web/var': [remoteFolder('www')],
    'sftp://web/var/www': [remoteFile('index.html')],
    'sftp://test-server/': [remoteFolder('etc')],
  },
  starts: { web: 'sftp://web/var/www' },
};
async function start(page: Page, world: Parameters<typeof installRemote>[1] = {}) {
  await installProjects(page);
  await page.addInitScript(() => {
    const api = Reflect.get(window, '__TAURI_INTERNALS__'), invoke = api.invoke;
    api.invoke = async (command: string, args: unknown) => {
      if (command === 'list_places') await Reflect.get(window, 'placesHeld');
      return command === 'list_places' ? [{ path: 'C:\\', name: 'C:', kind: 'fixed', target: null }] : command === 'place_details' ? null : invoke(command, args);
    };
  });
  await installRemote(page, { ...WORLD, ...world });
  await page.goto('/');
  await expect(page.getByText('자동 갱신을 사용할 수 없습니다', { exact: false })).toBeVisible();
  await address(page).fill('C:\\');
  await address(page).press('Enter');
  await expect(files(page)).toHaveAttribute('aria-busy', 'false');
  await files(page).press('Alt+ArrowUp');
  await expect(place(page, /^로컬 디스크/)).toBeVisible();
}
const pane = (page: Page) => page.getByRole('region', { name: '패널 1', exact: true });
const home = (page: Page) => page.getByRole('listbox', { name: '패널 1 내 PC', exact: true });
const place = (page: Page, name: string | RegExp) => home(page).getByRole('option', { name });
const files = (page: Page) => page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
const address = (page: Page) => page.getByRole('textbox', { name: '패널 1 주소', exact: true });
const dialog = (page: Page) => page.getByRole('dialog');
const item = (page: Page, name: string) => page.getByRole('menuitem', { name, exact: true });
const called = async (page: Page, command: string) => (await remoteCalls(page)).filter(([name]) => name === command).map(([, args]) => args);

/** The state of a server changes without anything that was done here. */
const become = (page: Page, name: string, state: string) => page.evaluate(([name, state]) => { const remote = Reflect.get(window, 'remote'); remote.rows.find((row: { name: string }) => row.name === name).state = state; remote.changed(); }, [name, state]);
test.afterEach(nothingRefused);

test('servers are listed after the drives and open with the keyboard', async ({ page }) => {
  await start(page);
  const group = home(page).getByRole('group', { name: 'SSH 서버', exact: true });
  await expect(group.getByRole('option')).toHaveCount(3);
  await expect(place(page, /^web/)).toHaveText(/deploy@web\.example\.com:2222.*연결됨/);
  await expect(place(page, /^test-server/)).toContainText('SSH 설정 파일');
  await expect(pane(page).locator('.pane-status')).toContainText('내 PC · 3개');

  await home(page).press('End');
  await expect(place(page, '서버 추가…')).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('ArrowUp');
  await expect(place(page, /^test-server/)).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('Enter');
  // At the folder that was chosen for it.
  await expect(files(page).getByTitle('index.html', { exact: true })).toBeVisible();
  await expect(address(page)).toHaveValue('sftp://web/var/www');
  await expect(files(page)).toBeFocused();
  for (const parent of ['sftp://web/var', 'sftp://web/']) {
    await page.keyboard.press('Alt+ArrowUp');
    await expect(address(page)).toHaveValue(parent);
  }
  await page.keyboard.press('Alt+ArrowUp');
  await expect(place(page, /^web/)).toHaveAttribute('aria-selected', 'true');
  await expect(home(page)).toBeFocused();
});

test('a server that asks opens after the login, and says when the password was not stored', async ({ page }) => {
  await start(page);
  await nextLogin(page, { asks: [{ kind: 'password' }], notStored: true });
  await place(page, /^test-server/).dblclick();
  await expect(dialog(page)).toBeVisible();
  await expect(place(page, /^test-server/)).toContainText('연결하는 중…');
  await dialog(page).getByLabel('비밀번호', { exact: true }).fill('secret');
  await page.keyboard.press('Enter');
  await expect(files(page).getByTitle('etc', { exact: true })).toBeVisible();
  await expect(address(page)).toHaveValue('sftp://test-server/');
  await expect(pane(page).getByText('입력한 비밀번호를 저장하지 못해', { exact: false })).toBeVisible();
});

test('a login that fails says why, and one that was closed says nothing', async ({ page }) => {
  await start(page);
  await nextLogin(page, { fault: 'auth_failed' });
  await place(page, /^test-server/).dblclick();
  await expect(pane(page).getByRole('alert')).toContainText('서버가 로그인을 받아들이지 않았습니다.');
  await expect(home(page)).toBeVisible();

  // The next try begins without the old message.
  await nextLogin(page, { asks: [{ kind: 'password' }] });
  await place(page, /^test-server/).dblclick();
  await expect(dialog(page)).toBeVisible();
  await expect(pane(page).getByRole('alert')).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(dialog(page)).toHaveCount(0);
  await expect(place(page, /^test-server/)).not.toContainText('연결하는 중…');
  await expect(pane(page).getByRole('alert')).toHaveCount(0);
  await expect(home(page)).toBeFocused();
});

test('why a server did not open is said until it is connected or gone', async ({ page }) => {
  await start(page);
  const said = pane(page).getByRole('alert');
  const refused = async (name: RegExp) => {
    await nextLogin(page, { fault: 'auth_failed' });
    await place(page, name).dblclick();
    await expect(said).toContainText('서버가 로그인을 받아들이지 않았습니다.');
  };
  await refused(/^test-server/);
  await become(page, 'test-server', 'connected');
  await expect(said).toHaveCount(0);
  await become(page, 'test-server', 'idle');
  await expect(place(page, /^test-server/)).not.toContainText('연결됨');
  await expect(said).toHaveCount(0);

  await become(page, 'web', 'idle');
  await refused(/^web/);
  await expect(pane(page).locator('.remote-banner')).toContainText('web');
  await place(page, /^web/).click({ button: 'right' });
  await item(page, '목록에서 제거…').click();
  await dialog(page).getByRole('button', { name: '제거', exact: true }).click();
  await expect(place(page, /^web/)).toHaveCount(0);
  await expect(said).toHaveCount(0);
});

test('a server that is connected says why it did not open', async ({ page }) => {
  await start(page);
  await remoteFault(page, 'server_start_folder', 'timeout');
  await place(page, /^web/).dblclick();
  await expect(pane(page).getByRole('alert')).toHaveText('서버가 제한 시간 안에 응답하지 않았습니다.');
  await remoteFault(page, 'server_start_folder');
  await pane(page).getByRole('button', { name: '다시 시도', exact: true }).click();
  await expect(files(page).getByTitle('index.html', { exact: true })).toBeVisible();
});

test('a server is only opened with the keyboard once it can be seen', async ({ page }) => {
  await start(page);
  await expect(place(page, /^web/)).toBeVisible();
  await place(page, /^로컬 디스크/).dblclick();
  await expect(files(page)).toBeVisible();
  await page.evaluate(() => { Reflect.set(window, 'placesHeld', new Promise(resolve => { Reflect.set(window, 'showPlaces', resolve); })); });
  await files(page).press('Alt+ArrowUp');
  await expect(home(page)).toBeFocused();
  await expect(home(page).getByRole('option')).toHaveCount(0);
  await page.keyboard.press('End');
  await page.keyboard.press('Enter');
  await page.keyboard.press('Shift+F10');
  await page.evaluate(() => Reflect.get(window, 'showPlaces')());
  await expect(place(page, /^web/)).toBeVisible();
  await expect(dialog(page)).toHaveCount(0);
  expect(await called(page, 'connect_server')).toEqual([]);
});

test('a login that ends after the tab went somewhere else opens nothing', async ({ page }) => {
  await start(page);
  await nextLogin(page, { late: true });
  await place(page, /^test-server/).dblclick();
  await expect(place(page, /^test-server/)).toContainText('연결하는 중…');
  await address(page).fill('C:\\Work');
  await address(page).press('Enter');
  await expect(files(page)).toBeVisible();
  await endLogin(page);
  await expect.poll(async () => page.evaluate(() => Reflect.get(window, 'remote').rows[1].state)).toBe('connected');
  await expect(address(page)).toHaveValue('C:\\Work');
  expect(await called(page, 'start_listing')).toEqual([]);
});

test('the menu of a server disconnects it and shows its details', async ({ page }) => {
  await start(page);
  await place(page, /^web/).click({ button: 'right' });
  await expect(page.getByRole('menu').getByRole('menuitem')).toHaveText(['열기', '연결 끊기', '서버 정보…', '목록에서 제거…']);
  await item(page, '연결 끊기').click();
  await expect(place(page, /^web/)).not.toContainText('연결됨');
  expect(await called(page, 'disconnect_server')).toEqual([{ name: 'web' }]);
  await expect(home(page)).toBeFocused();

  // One of the ssh config is changed there, and there is nothing to disconnect.
  await home(page).press('ArrowDown');
  await home(page).press('Shift+F10');
  await expect(page.getByRole('menu').getByRole('menuitem')).toHaveText(['열기', '서버 정보…']);
  await item(page, '서버 정보…').click();
  await expect(dialog(page).getByRole('heading', { name: '서버 정보' })).toBeVisible();
  await expect(dialog(page)).toContainText('test-server');
  await page.keyboard.press('Escape');
  await expect(home(page)).toBeFocused();

  // A login that is on its way can be given up.
  await nextLogin(page, { late: true });
  await place(page, /^test-server/).dblclick();
  await place(page, /^test-server/).click({ button: 'right' });
  await item(page, '연결 취소').click();
  await expect(place(page, /^test-server/)).not.toContainText('연결하는 중…');
  await expect(pane(page).getByRole('alert')).toHaveCount(0);
});

test('a server is removed only after a question', async ({ page }) => {
  await start(page);
  await place(page, /^web/).click({ button: 'right' });
  await item(page, '목록에서 제거…').click();
  await expect(dialog(page)).toContainText('web');
  await expect(dialog(page)).toContainText('서버에 있는 파일은 지우지 않습니다.');
  await expect(dialog(page).getByRole('button', { name: '취소', exact: true })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(dialog(page)).toHaveCount(0);
  await expect(place(page, /^web/)).toBeVisible();
  expect(await called(page, 'remove_server')).toEqual([]);

  await home(page).press('Shift+F10');
  await item(page, '목록에서 제거…').click();
  await remoteFault(page, 'remove_server', 'io_error');
  await dialog(page).getByRole('button', { name: '제거', exact: true }).click();
  await expect(dialog(page).getByRole('alert')).toContainText('이 PC에서 문제가 생겨');
  await remoteFault(page, 'remove_server');
  await dialog(page).getByRole('button', { name: '제거', exact: true }).click();
  await expect(dialog(page)).toHaveCount(0);
  await expect(place(page, /^web/)).toHaveCount(0);
  await expect(home(page)).toBeFocused();
  // It goes on from the same place.
  await expect(place(page, /^test-server/)).toHaveAttribute('aria-selected', 'true');
});

test('a server is added from the list and can be opened at once', async ({ page }) => {
  await start(page, { folders: { 'sftp://new/': [remoteFolder('srv')] } });
  await place(page, '서버 추가…').click();
  await dialog(page).getByLabel('주소', { exact: true }).fill('new.example.com');
  await dialog(page).getByLabel('사용자', { exact: true }).fill('deploy');
  await dialog(page).getByRole('button', { name: '추가', exact: true }).click();
  await expect(place(page, /^new/)).toHaveAttribute('aria-selected', 'true');
  await expect(home(page)).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(files(page).getByTitle('srv', { exact: true })).toBeVisible();
});

test('a list that cannot be read says so and is read again with F5', async ({ page }) => {
  await start(page, { list: [] });
  await expect(place(page, '서버 추가…')).toBeVisible();
  await remoteFault(page, 'list_servers', 'io_error');
  await page.keyboard.press('F5');
  await expect(home(page).getByRole('status')).toContainText('서버 목록을 읽지 못했습니다.');
  await expect(place(page, /^로컬 디스크/)).toBeVisible();
  await remoteFault(page, 'list_servers');
  await page.keyboard.press('F5');
  await expect(home(page).getByRole('status')).toHaveCount(0);
});

test('without servers This PC is as before', async ({ page }) => {
  await start(page, { servers: false });
  await expect(home(page).getByRole('group')).toHaveCount(1);
  expect(await remoteCalls(page)).toEqual([]);
  const isTaken = (init: { readonly key: string; readonly shiftKey?: boolean; readonly repeat?: boolean }) => home(page).evaluate((list, init) => !list.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init })), init);
  expect([await isTaken({ key: 'ContextMenu' }), await isTaken({ key: 'F10', shiftKey: true })]).toEqual([false, false]);
  expect(await isTaken({ key: 'Enter', repeat: true })).toBe(true);
  await expect(address(page)).toHaveValue('C:\\');
});
