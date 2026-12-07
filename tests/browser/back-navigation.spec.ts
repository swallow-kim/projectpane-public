import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';

const list = (page: Page, pane = 1) => page.getByRole('listbox', { name: `패널 ${pane} 파일 목록`, exact: true });
const address = (page: Page, pane = 1) => page.getByRole('textbox', { name: `패널 ${pane} 주소`, exact: true });
const filter = (page: Page, pane = 1) => page.getByRole('searchbox', { name: `패널 ${pane} 이름 필터`, exact: true });
const starts = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string }[]).filter(call => call.command === 'start_listing').length);

async function fixture(page: Page) {
  await installProjects(page, false, false, true, 5);
  await page.addInitScript(() => {
    const api = Reflect.get(window, '__TAURI_INTERNALS__'), invoke = api.invoke;
    api.invoke = async (command: string, args: Record<string, any>) => {
      const result = await invoke(command, args);
      if (command !== 'load_project') return result;
      const workspace = structuredClone(result.workspace);
      workspace.layout = 2;
      for (const pane of workspace.panes) for (const tab of pane.tabs) tab.path = { kind: 'absolute', value: 'C:\\Alpha' };
      return { ...result, workspace };
    };
  });
  await page.goto('/');
  await expect(list(page).getByRole('option').first()).toBeVisible();
  await expect(list(page, 2).getByRole('option').first()).toBeVisible();
  await expect(address(page)).toHaveValue('C:\\Alpha');
}
async function enter(page: Page, pane: number, path: string) {
  const box = address(page, pane);
  await box.fill(path);
  await box.press('Enter');
  await expect(box).toHaveValue(path);
  await expect(list(page, pane).getByRole('option').first()).toBeVisible();
}
const mouse = (page: Page, pane: number, button: number) => list(page, pane).getByRole('option').first().evaluate((element, value) => {
  const box = element.getBoundingClientRect();
  element.dispatchEvent(new MouseEvent('mouseup', { button: value, clientX: box.x + 4, clientY: box.y + 4, bubbles: true, cancelable: true }));
}, button);

test('backspace in the list goes back', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\docs');
  await list(page).focus();
  await page.keyboard.press('Backspace');
  await expect(address(page)).toHaveValue('C:\\Alpha');
});

test('backspace in the address bar edits text', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\docs');
  const before = await starts(page);
  await address(page).focus();
  await page.keyboard.press('Backspace');
  await expect(address(page)).toHaveValue('C:\\Alpha\\doc');
  expect(await starts(page)).toBe(before);
});

test('backspace with a filter erases the filter first', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\docs');
  await filter(page).fill('ab');
  await list(page).focus();
  await page.keyboard.press('Backspace');
  await expect(filter(page)).toHaveValue('a');
  await expect(address(page)).toHaveValue('C:\\Alpha\\docs');
});

test('backspace during IME composition does not navigate', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\docs');
  await list(page).focus();
  await list(page).dispatchEvent('keydown', { key: 'Backspace', isComposing: true, keyCode: 229 });
  await expect(address(page)).toHaveValue('C:\\Alpha\\docs');
});

test('mouse back acts on the pane under the pointer, and forward returns', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\one');
  await enter(page, 2, 'C:\\Alpha\\two');
  await list(page, 1).getByRole('option').first().click();
  await mouse(page, 2, 3);
  await expect(address(page, 2)).toHaveValue('C:\\Alpha');
  await expect(address(page, 1)).toHaveValue('C:\\Alpha\\one');
  await mouse(page, 2, 4);
  await expect(address(page, 2)).toHaveValue('C:\\Alpha\\two');
  await expect(address(page, 1)).toHaveValue('C:\\Alpha\\one');
});

test('mouse back is ignored while a dialog is open', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\docs');
  await list(page).getByRole('option').first().click();
  await list(page).press('F2');
  await expect(page.getByRole('dialog')).toBeVisible();
  await mouse(page, 1, 3);
  await expect(address(page)).toHaveValue('C:\\Alpha\\docs');
});

test('mouse back is ignored while a project is loading', async ({ page }) => {
  await fixture(page);
  await enter(page, 1, 'C:\\Alpha\\docs');
  await page.evaluate(() => {
    const api = Reflect.get(window, '__TAURI_INTERNALS__'), invoke = api.invoke;
    api.invoke = async (command: string, args: unknown) => {
      if (command === 'load_project') await new Promise(resolve => Reflect.set(window, 'releaseLoad', resolve));
      return invoke(command, args);
    };
  });
  await page.getByRole('tablist', { name: '프로젝트', exact: true }).getByRole('tab', { name: 'Beta', exact: true }).click();
  await expect.poll(() => page.evaluate(() => typeof Reflect.get(window, 'releaseLoad'))).toBe('function');
  await mouse(page, 1, 3);
  await expect(address(page)).toHaveValue('C:\\Alpha\\docs');
  await page.evaluate(() => Reflect.get(window, 'releaseLoad')());
});

test('the history limit banner is gone', async ({ page }) => {
  await fixture(page);
  for (let index = 0; index < 33; index++) await enter(page, 1, `C:\\Alpha\\d${index}`);
  await expect(page.getByText('탐색 기록 최대 32개')).toHaveCount(0);
});
