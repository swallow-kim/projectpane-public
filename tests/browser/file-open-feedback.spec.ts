import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';

const list = (page: Page) => page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
const address = (page: Page) => page.getByRole('textbox', { name: '패널 1 주소', exact: true });

async function fixture(page: Page, code: string) {
  await installProjects(page, false, false, true, 1);
  await page.addInitScript(fault => {
    const api = Reflect.get(window, '__TAURI_INTERNALS__'), invoke = api.invoke;
    api.invoke = async (command: string, args: Record<string, any>) => {
      if (command === 'activate_entry') throw { code: fault };
      const result = await invoke(command, args);
      if (command !== 'load_project') return result;
      const workspace = structuredClone(result.workspace);
      for (const pane of workspace.panes) for (const tab of pane.tabs) tab.path = { kind: 'absolute', value: 'C:\\Alpha' };
      return { ...result, workspace };
    };
  }, code);
  await page.goto('/');
  await expect(address(page)).toHaveValue('C:\\Alpha');
  await expect(list(page).getByRole('option').first()).toBeVisible();
}

test('a file type without an associated app explains the launch failure', async ({ page }) => {
  await fixture(page, 'no_association');
  await list(page).getByRole('option').first().dblclick();
  await expect(page.getByRole('alert').filter({ hasText: '이 파일 형식에 연결된 프로그램이 없습니다.' })).toBeVisible();
});

test('a failed launch says the file could not be opened, not that the folder failed', async ({ page }) => {
  await fixture(page, 'io_error');
  await list(page).getByRole('option').first().dblclick();
  await expect(page.getByRole('alert').filter({ hasText: '파일을 열지 못했습니다.' })).toBeVisible();
  await expect(page.getByText('폴더를 읽는 중 오류')).toHaveCount(0);
});

test('an invalid address keeps its own message', async ({ page }) => {
  await fixture(page, 'io_error');
  await address(page).fill('\\relative');
  await address(page).press('Enter');
  await expect(page.getByRole('alert').filter({ hasText: '올바른 절대 경로를 입력하세요.' })).toBeVisible();
});
