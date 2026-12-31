import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { projectAction } from './v2-ui-fixture';

// "This PC" answers from `window.placeList`; a drive in `window.placeSilent`
// never gives its name and space, like a network drive that does not answer.
// Every folder lists three folders named Item-0 to Item-2.
function places() {
  type Args = { identity?: { requestId: string }; path?: string; offset?: number | null; entryId?: string };
  const api = Reflect.get(window, '__TAURI_INTERNALS__'), invoke = api.invoke;
  const listed = new Map<string, string>();
  Object.assign(window, { placeCalls: [] as string[], placeSilent: ['Z:\\'], placeList: [
    { path: 'C:\\', name: 'C:', kind: 'fixed', target: null },
    { path: 'D:\\', name: 'D:', kind: 'fixed', target: null },
    { path: 'E:\\', name: 'E:', kind: 'removable', target: null },
    { path: 'Z:\\', name: 'Z:', kind: 'network_drive', target: '\\\\nas\\work' },
    { path: '\\\\nas\\media', name: '미디어 서버', kind: 'network_location', target: null },
    { path: '\\\\wsl$\\Ubuntu', name: 'Ubuntu', kind: 'wsl', target: null },
  ] });
  const details: Record<string, unknown> = {
    'C:\\': { label: null, freeBytes: 64 * 2 ** 30, totalBytes: 256 * 2 ** 30 },
    'D:\\': { label: 'Data', freeBytes: 2 ** 40, totalBytes: 2 * 2 ** 40 },
    'E:\\': null,
  };
  const rows = (path: string) => [0, 1, 2].map(index => ({ id: `${path}#${index}`, name: `Item-${index}`, kind: 'folder', sizeBytes: null, modifiedAtMs: 0 }));
  api.invoke = async (command: string, args: Args) => {
    if (command === 'list_places') { (Reflect.get(window, 'placeCalls') as string[]).push('list'); return Reflect.get(window, 'placeList'); }
    if (command === 'place_details') {
      if ((Reflect.get(window, 'placeSilent') as string[]).includes(args.path!)) return new Promise(() => {});
      return details[args.path!] ?? null;
    }
    if (!['start_listing', 'read_listing', 'locate_entry', 'activate_entry'].includes(command)) return invoke(command, args);
    const identity = args.identity!;
    if (command === 'start_listing') listed.set(identity.requestId, args.path!);
    const path = listed.get(identity.requestId) ?? '', entries = rows(path);
    if (command === 'locate_entry') return { identity, revision: 0, index: null };
    if (command === 'activate_entry') return { identity, kind: 'folder', path: `${path.replace(/\\$/, '')}\\${entries.find(entry => entry.id === args.entryId)?.name}` };
    return { identity, batch: { offset: 0, entries, total: entries.length, complete: true, capped: false, snapshotBytes: 128, capReason: null, revision: 0 } };
  };
}
async function install(page: Page) {
  await installProjects(page);
  await page.addInitScript(places);
  await page.goto('/');
  // The watch-unavailable notice moves the panes; wait for it before pointer steps.
  await expect(page.getByText('자동 갱신을 사용할 수 없습니다', { exact: false })).toBeVisible();
}
const pane1 = (page: Page) => page.getByRole('region', { name: '패널 1', exact: true });
const files = (page: Page) => page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
const home = (page: Page) => page.getByRole('listbox', { name: '패널 1 내 PC', exact: true });
const address = (page: Page) => page.getByRole('textbox', { name: '패널 1 주소', exact: true });
const place = (page: Page, name: string | RegExp) => home(page).getByRole('option', { name });
const up = (page: Page) => pane1(page).getByRole('button', { name: '상위 폴더', exact: true });
async function openDrive(page: Page, path: string) {
  await address(page).fill(path);
  await address(page).press('Enter');
  await expect(files(page).getByTitle('Item-0', { exact: true })).toBeVisible();
}

test('Up from a drive shows This PC with drives, network locations and WSL, and the keyboard stays in the list', async ({ page }) => {
  await install(page);
  await openDrive(page, 'D:\\');
  await files(page).getByTitle('Item-0', { exact: true }).click();
  await page.keyboard.press('Alt+ArrowUp');
  await expect(home(page)).toBeFocused();
  // The drive that was left is the focused place; names and space arrive per drive.
  await expect(place(page, /^Data \(D:\)/)).toHaveAttribute('aria-selected', 'true');
  await expect(place(page, /^로컬 디스크 \(C:\)/)).toContainText('64 GiB 남음 / 256 GiB');
  await expect(place(page, /^이동식 디스크 \(E:\)/)).toBeVisible();
  // A drive that never answers is listed all the same, with the share it is connected to.
  await expect(place(page, /^네트워크 드라이브 \(Z:\)/)).toContainText('\\\\nas\\work');
  await expect(place(page, /^미디어 서버/)).toContainText('\\\\nas\\media');
  await expect(place(page, /^Ubuntu/)).toContainText('WSL');
  await expect(home(page).getByRole('group')).toHaveCount(3);
  await expect(pane1(page).locator('.address-path')).toHaveText('내 PC');
  await expect(pane1(page).getByRole('tab', { name: '내 PC', exact: true })).toBeVisible();
  await expect(pane1(page).locator('footer')).toContainText('내 PC · 6개');
  // Nothing above This PC, and nothing here to copy, move or delete.
  await expect(up(page)).toBeDisabled();
  await expect(pane1(page).getByRole('button', { name: '붙여넣기', exact: true })).toBeDisabled();
  // Arrow keys and Enter open a place; Backspace comes back to the same place.
  for (let step = 0; step < 3; step++) await page.keyboard.press('ArrowDown');
  await expect(place(page, /^미디어 서버/)).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Enter');
  await expect(address(page)).toHaveValue('\\\\nas\\media');
  await expect(files(page)).toBeFocused();
  await page.keyboard.press('Backspace');
  await expect(home(page)).toBeFocused();
  await expect(place(page, /^미디어 서버/)).toHaveAttribute('aria-selected', 'true');
  // From a share root too.
  await page.keyboard.press('End');
  await page.keyboard.press('Enter');
  await expect(address(page)).toHaveValue('\\\\wsl$\\Ubuntu');
  await page.keyboard.press('Alt+ArrowUp');
  await expect(place(page, /^Ubuntu/)).toHaveAttribute('aria-selected', 'true');
});

test('F5 reads the places again and a double click opens one', async ({ page }) => {
  await install(page);
  await openDrive(page, 'C:\\');
  await up(page).click();
  await expect(place(page, /\(C:\)/)).toBeVisible();
  await page.evaluate(() => { (Reflect.get(window, 'placeList') as unknown[]).push({ path: 'F:\\', name: 'F:', kind: 'removable', target: null }); });
  await home(page).focus();
  await page.keyboard.press('F5');
  await expect(place(page, /\(F:\)/)).toBeVisible();
  await expect(pane1(page).locator('footer')).toContainText('내 PC · 7개');
  await place(page, /\(F:\)/).dblclick();
  await expect(address(page)).toHaveValue('F:\\');
  await expect(files(page).getByTitle('Item-0', { exact: true })).toBeVisible();
});

test('the first place takes the keyboard from one that is gone', async ({ page }) => {
  await install(page);
  await openDrive(page, 'E:\\');
  await up(page).click();
  await expect(place(page, /\(E:\)/)).toHaveAttribute('aria-selected', 'true');
  await home(page).press('ArrowUp');
  await expect(place(page, /\(D:\)/)).toHaveAttribute('aria-selected', 'true');
  await page.evaluate(() => { (Reflect.get(window, 'placeList') as unknown[]).splice(1, 1); });
  await page.keyboard.press('F5');
  await expect(place(page, /\(D:\)/)).toHaveCount(0);
  await expect(place(page, /\(C:\)/)).toHaveAttribute('aria-selected', 'true');
});

test('a project can take This PC as its root, and the project file still names a drive', async ({ page }) => {
  await install(page);
  await projectAction(page, '새 프로젝트');
  await page.getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill('모든 드라이브');
  const root = page.getByRole('textbox', { name: '루트 경로', exact: true });
  const choice = page.getByRole('checkbox', { name: /내 PC를 루트로 사용/ });
  await choice.check();
  await expect(root).toBeDisabled();
  await expect(page.getByRole('button', { name: '찾아보기…', exact: true })).toBeDisabled();
  await page.getByRole('button', { name: '만들기', exact: true }).click();
  // Older versions read this project as rooted at C:\: the request holds nothing new.
  const created = await page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string; args: { request: Record<string, unknown> } }[]).find(call => call.command === 'create_project')!.args.request);
  expect(created).toMatchObject({ name: '모든 드라이브', rootPath: 'C:\\' });
  expect(Object.keys(created).some(key => /home/i.test(key))).toBe(false);
  await expect(home(page)).toBeVisible();
  await expect(pane1(page).locator('.address-path')).toHaveText('모든 드라이브');
  // The project tab names This PC, not the drive kept in the file.
  // Only a full path is taken in the address box: anything else could not be saved with the project.
  await address(page).fill('Users'); await address(page).press('Enter');
  await expect(pane1(page).getByRole('alert')).toBeVisible();
  await expect(home(page)).toBeVisible();
  await expect(page.locator('[role="tab"][data-project-id="created-2"]')).toHaveAttribute('title', /내 PC$/);
  // A drive is shown from the project's name; the name goes back to This PC.
  await place(page, /\(D:\)/).dblclick();
  await expect(address(page)).toHaveValue('D:\\');
  await expect(pane1(page).locator('.address-path')).toHaveText('모든 드라이브›D:');
  await pane1(page).locator('.address-root').click();
  await expect(home(page)).toBeVisible();
  // A new tab starts at This PC.
  await pane1(page).getByRole('button', { name: '새 탭', exact: true }).click();
  await expect(pane1(page).getByRole('tab', { name: '내 PC', exact: true })).toHaveCount(2);
  // The saved tabs are the empty tabs older versions already know.
  await expect.poll(() => page.evaluate(() => {
    const saved = (Reflect.get(window, 'p3Calls') as { command: string; args: { request: { workspace: { panes: { tabs: { path: { kind: string } }[] }[] } } } }[]).filter(call => call.command === 'save_project_session').at(-1);
    return saved?.args.request.workspace.panes[0]!.tabs.map(tab => tab.path.kind).join();
  })).toBe('empty,empty');
  // Editing shows the choice; turning it off asks for a folder again.
  await projectAction(page, '프로젝트 편집');
  await expect(choice).toBeChecked();
  await choice.uncheck();
  await expect(root).toBeEnabled();
  await root.fill('D:\\Work');
  await page.getByRole('button', { name: '변경하기', exact: true }).click();
  await pane1(page).getByRole('button', { name: '새 탭', exact: true }).click();
  await expect(address(page)).toHaveValue('D:\\Work');
});
