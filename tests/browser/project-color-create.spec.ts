import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { chooseLanguage, projectAction, projectDialog } from './v2-ui-fixture';

// The project color is chosen while creating a project and saved with it in the create request.

const root = (page: Page) => page.locator('html');
const tabs = (page: Page) => page.getByRole('tablist', { name: '프로젝트', exact: true });
const token = (page: Page, name: string) => page.evaluate(name => getComputedStyle(document.documentElement).getPropertyValue(name).trim().toLowerCase(), name);
const calls = (page: Page, command: string) => page.evaluate(command =>
  (Reflect.get(window, 'p3Calls') as { command: string; args: { request?: unknown } }[]).filter(call => call.command === command).map(call => call.args.request), command);
const evidence = process.env.PROJECTPANE_COLOR_EVIDENCE;

async function open(page: Page) {
  await installProjects(page);
  await page.goto('/');
  await expect(tabs(page).getByRole('tab', { name: 'Alpha', exact: true })).toBeEnabled();
}
async function fill(page: Page, name: string, rootPath: string) {
  const dialog = projectDialog(page, '새 프로젝트');
  await dialog.getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill(name);
  await dialog.getByRole('textbox', { name: '루트 경로', exact: true }).fill(rootPath);
  return dialog;
}

test('a project created with a chosen color has that color on its tab and as the accent at once', async ({ page }) => {
  await open(page);
  await expect(root(page)).toHaveAttribute('data-accent', 'windows');
  await projectAction(page, '새 프로젝트');
  const dialog = await fill(page, 'Colored', 'C:\\Colored');
  const colors = dialog.getByRole('radiogroup', { name: '프로젝트 색', exact: true });
  await expect(colors.getByRole('radio')).toHaveCount(9);
  await expect(colors.getByRole('radio', { name: 'Windows 강조색', exact: true })).toBeChecked();
  await colors.getByRole('radio', { name: '초록', exact: true }).check();
  // The arrow keys move the choice; nothing is saved and the window keeps its accent until the project exists.
  await page.keyboard.press('ArrowRight');
  await expect(colors.getByRole('radio', { name: '청회색', exact: true })).toBeChecked();
  await page.keyboard.press('ArrowLeft');
  await expect(colors.getByRole('radio', { name: '초록', exact: true })).toBeChecked();
  await expect(root(page)).toHaveAttribute('data-accent', 'windows');
  expect(await calls(page, 'set_project_color')).toEqual([]);
  expect(await calls(page, 'create_project')).toEqual([]);
  await dialog.getByRole('button', { name: '만들기', exact: true }).click();
  await expect(dialog).toBeHidden();
  // One create request carries the color; no separate color save follows.
  expect(await calls(page, 'create_project')).toEqual([{ name: 'Colored', rootPath: 'C:\\Colored', color: 'green' }]);
  const tab = tabs(page).getByRole('tab', { name: 'Colored', exact: true });
  await expect(tab).toHaveAttribute('aria-selected', 'true');
  await expect(tab).toHaveAttribute('data-project-color', 'green');
  await expect(root(page)).toHaveAttribute('data-accent', 'green');
  expect(await token(page, '--accent')).toBe(await token(page, '--c-green'));
  expect(await calls(page, 'set_project_color')).toEqual([]);
  // Editing shows the color chosen at creation.
  await projectAction(page, '프로젝트 편집');
  await expect(projectDialog(page, '프로젝트 편집').getByRole('radio', { name: '초록', exact: true })).toBeChecked();
  await projectDialog(page, '프로젝트 편집').getByRole('button', { name: '취소', exact: true }).click();
  // Another project keeps its own accent; coming back shows the new one's again.
  await tabs(page).getByRole('tab', { name: 'Alpha', exact: true }).click();
  await expect(root(page)).toHaveAttribute('data-accent', 'windows');
  await tab.click();
  await expect(root(page)).toHaveAttribute('data-accent', 'green');
});

test('a project created without choosing a color follows the Windows accent and sends no color', async ({ page }) => {
  await open(page);
  // A choice made and then put back to the Windows accent sends no color either.
  await projectAction(page, '새 프로젝트');
  const dialog = await fill(page, 'Plain', 'C:\\Plain');
  await dialog.getByRole('radio', { name: '빨강', exact: true }).check();
  await dialog.getByRole('radio', { name: 'Windows 강조색', exact: true }).check();
  await dialog.getByRole('button', { name: '만들기', exact: true }).click();
  await expect(dialog).toBeHidden();
  const tab = tabs(page).getByRole('tab', { name: 'Plain', exact: true });
  await expect(tab).toHaveAttribute('aria-selected', 'true');
  // No stored color: the tab dot and the accent follow Windows.
  await expect(tab).not.toHaveAttribute('data-project-color');
  await expect(root(page)).toHaveAttribute('data-accent', 'windows');
  expect(await calls(page, 'create_project')).toEqual([{ name: 'Plain', rootPath: 'C:\\Plain' }]);
  // A new dialog starts at the Windows accent again, and Enter in the name field creates the project.
  await projectAction(page, '새 프로젝트');
  const again = await fill(page, 'Second', 'C:\\Second');
  await expect(again.getByRole('radio', { name: 'Windows 강조색', exact: true })).toBeChecked();
  await again.getByRole('textbox', { name: '프로젝트 이름', exact: true }).press('Enter');
  await expect(again).toBeHidden();
  await expect(tabs(page).getByRole('tab', { name: 'Second', exact: true })).not.toHaveAttribute('data-project-color');
  expect(await calls(page, 'create_project')).toHaveLength(2);
  expect(await calls(page, 'set_project_color')).toEqual([]);
});

test('duplicating keeps the original color', async ({ page }) => {
  await page.addInitScript(() => Reflect.set(window, 'p3ProjectColors', { alpha: 'amber' }));
  await open(page);
  await expect(root(page)).toHaveAttribute('data-accent', 'amber');
  await projectAction(page, '복제');
  const dialog = projectDialog(page, '복제');
  // Duplicating has no color choice: the copy keeps the original's.
  await expect(dialog.getByRole('radiogroup')).toHaveCount(0);
  await dialog.getByRole('button', { name: '복제하기', exact: true }).click();
  await expect(dialog).toBeHidden();
  const copy = tabs(page).getByRole('tab', { name: 'Alpha 복사본', exact: true });
  await expect(copy).toHaveAttribute('aria-selected', 'true');
  await expect(copy).toHaveAttribute('data-project-color', 'amber');
  await expect(root(page)).toHaveAttribute('data-accent', 'amber');
});

for (const language of ['ko', 'en'] as const) {
  test(`the create dialog fits the smallest window (800x560) without scrolling · ${language}`, async ({ page }) => {
    await page.setViewportSize({ width: 800, height: 560 });
    await open(page);
    if (language === 'en') await chooseLanguage(page, 'en');
    await projectAction(page, language === 'ko' ? '새 프로젝트' : 'New project');
    const dialog = projectDialog(page, language === 'ko' ? '새 프로젝트' : 'New project');
    await expect(dialog.getByRole('radio')).toHaveCount(9);
    const problems = await dialog.evaluate(element => {
      const found: string[] = [];
      const view = new DOMRect(0, 0, innerWidth, innerHeight);
      const inside = (inner: DOMRect, outer: DOMRect) => inner.left >= outer.left - 0.5 && inner.right <= outer.right + 0.5 && inner.top >= outer.top - 0.5 && inner.bottom <= outer.bottom + 0.5;
      const box = element.getBoundingClientRect();
      if (!inside(box, view)) found.push(`dialog ${box.width}x${box.height} at ${box.left},${box.top} leaves the window`);
      for (const scroller of [element, ...element.querySelectorAll('*')]) if (scroller.scrollHeight > scroller.clientHeight + 1 && getComputedStyle(scroller).overflowY !== 'visible') found.push(`${scroller.tagName}.${scroller.className} scrolls`);
      for (const control of element.querySelectorAll('input, button, legend, p, h2')) if (!inside(control.getBoundingClientRect(), box)) found.push(`dialog clips ${control.getAttribute('aria-label') ?? control.textContent}`);
      if (document.documentElement.scrollHeight > innerHeight) found.push('the page scrolls');
      return found;
    });
    expect(problems).toEqual([]);
    if (evidence) await page.screenshot({ path: `${evidence}/create-dialog-800x560-${language}.png` });
  });
}
