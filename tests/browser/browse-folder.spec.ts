import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { openMore, projectAction } from './v2-ui-fixture';

// `pick_folder` shows the Windows dialog in the app; here it answers with `window.pickAnswer`
// (a path, null for a cancelled dialog, or a fault to throw) and records what it was asked.
async function install(page: Page) {
  await installProjects(page);
  await page.addInitScript(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'), previous = bridge.invoke;
    const calls: unknown[] = [];
    Object.assign(window, { pickCalls: calls, pickAnswer: 'D:\\Chosen folder' });
    bridge.invoke = async (command: string, args: unknown) => {
      if (command === 'list_favorites') return { schemaVersion: 1, revision: 0, folders: [] };
      if (command !== 'pick_folder') return previous(command, args);
      calls.push(args);
      const answer = Reflect.get(window, 'pickAnswer');
      if (typeof answer === 'object' && answer !== null) throw answer;
      return answer;
    };
  });
  await page.goto('/');
}
const answer = (page: Page, value: unknown) => page.evaluate(next => { Reflect.set(window, 'pickAnswer', next); }, value);
const calls = (page: Page) => page.evaluate(() => Reflect.get(window, 'pickCalls') as { start: string | null; title: string }[]);
const browse = (page: Page) => page.getByRole('button', { name: '찾아보기…', exact: true });

test('Browse fills the root path of a new project and saves nothing by itself', async ({ page }) => {
  await install(page);
  await projectAction(page, '새 프로젝트');
  const root = page.getByRole('textbox', { name: '루트 경로', exact: true });
  await browse(page).click();
  await expect(root).toHaveValue('D:\\Chosen folder');
  expect(await calls(page)).toEqual([{ start: null, title: '폴더 선택' }]);
  // The dialog opens at the folder already typed; a cancelled dialog leaves the field as it is.
  await answer(page, null);
  await browse(page).click();
  await expect(root).toHaveValue('D:\\Chosen folder');
  expect((await calls(page))[1]).toEqual({ start: 'D:\\Chosen folder', title: '폴더 선택' });
  await expect(page.getByRole('dialog', { name: '새 프로젝트' })).toBeVisible();
});

test('Browse changes the root path when a project is edited', async ({ page }) => {
  await install(page);
  await projectAction(page, '프로젝트 편집');
  const root = page.getByRole('textbox', { name: '루트 경로', exact: true });
  const before = await root.inputValue();
  await browse(page).click();
  await expect(root).toHaveValue('D:\\Chosen folder');
  expect((await calls(page))[0].start).toBe(before);
});

test('Browse fills a favorite folder path, and a dialog that cannot open says so', async ({ page }) => {
  await install(page);
  await openMore(page, 'favorites');
  const manager = page.getByRole('dialog', { name: '폴더 즐겨찾기', exact: true });
  await manager.getByRole('button', { name: '즐겨찾기 추가' }).click();
  await browse(page).click();
  await expect(manager.getByLabel('폴더 경로', { exact: true })).toHaveValue('D:\\Chosen folder');
  await answer(page, { code: 'worker_unavailable' });
  await browse(page).click();
  await expect(manager.getByRole('alert')).toContainText('폴더 선택 창을 열지 못했습니다');
  await expect(manager.getByLabel('폴더 경로', { exact: true })).toHaveValue('D:\\Chosen folder');
});
