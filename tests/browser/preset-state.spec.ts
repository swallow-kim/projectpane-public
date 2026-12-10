import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';

const projectTabs = (page: Page) => page.getByRole('tablist', { name: '프로젝트', exact: true });
const activeProject = (page: Page) => projectTabs(page).getByRole('tab', { selected: true });
const layoutButton = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const pane = (page: Page, number: number) => page.getByRole('region', { name: `패널 ${number}`, exact: true });
const address = (page: Page, number: number) => page.getByRole('textbox', { name: `패널 ${number} 주소` });
const manager = (page: Page) => page.locator('.project-manager > summary');
const action = (page: Page, name: string) => page.locator('.project-manager').getByRole('button', { name, exact: true });
async function projectAction(page: Page, name: string) {
  await manager(page).click();
  await action(page, name).click();
}
async function createProject(page: Page, name: string, rootPath: string) {
  await projectAction(page, '새 프로젝트');
  await page.getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill(name);
  await page.getByRole('textbox', { name: '루트 경로', exact: true }).fill(rootPath);
  await page.getByRole('button', { name: '만들기', exact: true }).click();
}
const requests = (page: Page, command: string) => page.evaluate(command => Reflect.get(window, 'p3Calls')
  .filter((call: { command: string }) => call.command === command).map((call: { args: { request: unknown } }) => call.args.request), command);
// The preset actions with the menu open, then the menu closed again.
async function presetActions(page: Page, check: (restore: ReturnType<typeof action>, remove: ReturnType<typeof action>) => Promise<void>) {
  await manager(page).click();
  await check(action(page, '프리셋 복원'), action(page, '프리셋 삭제'));
  await manager(page).click();
}
const missing = '저장된 프리셋이 없습니다';

const runtimeErrors = new WeakMap<Page, string[]>();
test.beforeEach(async ({ page }) => {
  await page.route('**/favicon.ico', route => route.fulfill({ status: 204 }));
  const errors: string[] = [];
  runtimeErrors.set(page, errors);
  page.on('pageerror', error => errors.push(error.message));
  page.on('console', message => { if (message.type() === 'error') errors.push(message.text()); });
  await installProjects(page);
  await page.goto('/');
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'alpha');
});
test.afterEach(({ page }) => { expect(runtimeErrors.get(page)).toEqual([]); });

test('a new project starts as two clean panes at its root and copies nothing from the previous project', async ({ page }) => {
  await layoutButton(page, '4패널').click();
  for (const number of [1, 2, 4]) await pane(page, number).getByRole('button', { name: '새 탭', exact: true }).click();
  await expect(pane(page, 1).getByRole('tab')).toHaveCount(2);
  await createProject(page, 'Fresh', 'C:\\Fresh');
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'created-2');
  // Only the name and the root are sent: the workspace on screen is not.
  expect(await requests(page, 'create_project')).toEqual([{ name: 'Fresh', rootPath: 'C:\\Fresh' }]);
  await expect(layoutButton(page, '2패널')).toHaveAttribute('aria-pressed', 'true');
  await expect(page.getByRole('region', { name: /^패널 \d$/ })).toHaveCount(2);
  for (const number of [1, 2]) {
    await expect(pane(page, number).getByRole('tab')).toHaveCount(1);
    await expect(address(page, number)).toHaveValue('C:\\Fresh');
  }
  // The panes the layout hides are clean as well.
  await layoutButton(page, '4패널').click();
  for (const number of [3, 4]) {
    await expect(pane(page, number).getByRole('tab')).toHaveCount(1);
    await expect(address(page, number)).toHaveValue('C:\\Fresh');
  }
  // The previous project keeps its own tabs.
  await projectTabs(page).getByRole('tab', { name: 'Alpha', exact: true }).click();
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'alpha');
  await expect(layoutButton(page, '4패널')).toHaveAttribute('aria-pressed', 'true');
  await expect(pane(page, 4).getByRole('tab')).toHaveCount(2);
});

test('restoring is disabled with its reason on a new project, saving enables it and deleting disables it again', async ({ page }) => {
  await createProject(page, 'Fresh', 'C:\\Fresh');
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'created-2');
  await presetActions(page, async (restore, remove) => {
    for (const button of [restore, remove]) {
      await expect(button).toBeDisabled();
      await expect(button).toHaveAttribute('title', missing);
      await expect(button).toHaveAccessibleDescription(missing);
    }
    await expect(action(page, '현재 상태를 프리셋으로 저장')).toBeEnabled();
  });

  await layoutButton(page, '4패널').click();
  await projectAction(page, '현재 상태를 프리셋으로 저장');
  await page.getByRole('button', { name: '프리셋 저장하기', exact: true }).click();
  await presetActions(page, async (restore, remove) => {
    for (const button of [restore, remove]) {
      await expect(button).toBeEnabled();
      await expect(button).not.toHaveAttribute('title');
      await expect(button).toHaveAccessibleDescription('');
    }
  });
  // The saved preset is what restoring brings back.
  await layoutButton(page, '1패널').click();
  await projectAction(page, '프리셋 복원');
  await page.getByRole('button', { name: '복원하기', exact: true }).click();
  await expect(layoutButton(page, '4패널')).toHaveAttribute('aria-pressed', 'true');

  // Deleting asks first; cancelling keeps the preset.
  await projectAction(page, '프리셋 삭제');
  await expect(page.getByRole('form', { name: '프리셋 삭제' })).toContainText('Fresh');
  await page.getByRole('button', { name: '취소', exact: true }).click();
  expect(await requests(page, 'delete_project_preset')).toEqual([]);
  await projectAction(page, '프리셋 삭제');
  await page.getByRole('button', { name: '프리셋 삭제하기', exact: true }).click();
  await presetActions(page, async (restore, remove) => {
    for (const button of [restore, remove]) {
      await expect(button).toBeDisabled();
      await expect(button).toHaveAccessibleDescription(missing);
    }
  });
  // Deleting the preset leaves the working state alone.
  await expect(layoutButton(page, '4패널')).toHaveAttribute('aria-pressed', 'true');

  // Each change used the revision the one before it returned, with no reload of the project in between.
  await projectAction(page, '현재 상태를 프리셋으로 저장');
  await page.getByRole('button', { name: '프리셋 저장하기', exact: true }).click();
  await presetActions(page, async restore => { await expect(restore).toBeEnabled(); });
  expect((await requests(page, 'save_project_preset') as { expectedRevision: number }[]).map(request => request.expectedRevision)).toEqual([0, 2]);
  expect(await requests(page, 'delete_project_preset')).toEqual([{ projectId: 'created-2', expectedRevision: 1 }]);
  expect((await requests(page, 'load_project') as { projectId: string; source: string }[]).filter(request => request.projectId === 'created-2'))
    .toEqual([{ projectId: 'created-2', source: 'preset' }]);
  await expect(page.locator('.project-toolbar__error')).toHaveCount(0);
});

test('saving a preset in one project changes no other project', async ({ page }) => {
  await createProject(page, 'Fresh', 'C:\\Fresh');
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'created-2');
  await projectTabs(page).getByRole('tab', { name: 'Alpha', exact: true }).click();
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'alpha');
  await layoutButton(page, '4패널').click();
  await projectAction(page, '현재 상태를 프리셋으로 저장');
  await page.getByRole('button', { name: '프리셋 저장하기', exact: true }).click();
  await presetActions(page, async restore => { await expect(restore).toBeEnabled(); });

  // Beta still restores its own two-pane preset.
  await projectTabs(page).getByRole('tab', { name: 'Beta', exact: true }).click();
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'beta');
  await layoutButton(page, '1패널').click();
  await projectAction(page, '프리셋 복원');
  await page.getByRole('button', { name: '복원하기', exact: true }).click();
  await expect(layoutButton(page, '2패널')).toHaveAttribute('aria-pressed', 'true');
  await expect(address(page, 1)).toHaveValue('C:\\Beta\\missing');

  // The project without a preset still has none.
  await projectTabs(page).getByRole('tab', { name: 'Fresh', exact: true }).click();
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'created-2');
  await expect(layoutButton(page, '2패널')).toHaveAttribute('aria-pressed', 'true');
  await presetActions(page, async (restore, remove) => {
    await expect(restore).toBeDisabled();
    await expect(restore).toHaveAccessibleDescription(missing);
    await expect(remove).toBeDisabled();
  });

  // Alpha restores what was saved for it.
  await projectTabs(page).getByRole('tab', { name: 'Alpha', exact: true }).click();
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'alpha');
  await layoutButton(page, '1패널').click();
  await projectAction(page, '프리셋 복원');
  await page.getByRole('button', { name: '복원하기', exact: true }).click();
  await expect(layoutButton(page, '4패널')).toHaveAttribute('aria-pressed', 'true');
  expect((await requests(page, 'save_project_preset') as { projectId: string }[]).map(request => request.projectId)).toEqual(['alpha']);
  const listed: { id: string; revision: number; hasPreset: boolean }[] = await page.evaluate(() => Reflect.get(window, '__TAURI_INTERNALS__').invoke('list_projects').then((list: { projects: unknown }) => list.projects));
  expect(listed.map(({ id, revision, hasPreset }) => ({ id, revision, hasPreset }))).toEqual([
    { id: 'alpha', revision: 1, hasPreset: true }, { id: 'beta', revision: 0, hasPreset: true }, { id: 'created-2', revision: 0, hasPreset: false }]);
});

test('a project tab carries its color for styling', async ({ page }) => {
  await expect(projectTabs(page).getByRole('tab', { name: 'Beta', exact: true })).not.toHaveAttribute('data-project-color');
  await page.addInitScript(() => Reflect.set(window, 'p3ProjectColors', { beta: 'violet' }));
  await page.reload();
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'alpha');
  await expect(projectTabs(page).getByRole('tab', { name: 'Beta', exact: true })).toHaveAttribute('data-project-color', 'violet');
  await expect(activeProject(page)).not.toHaveAttribute('data-project-color');
  // Changing the color goes through the revision like the other metadata changes.
  const changed = await page.evaluate(() => Reflect.get(window, '__TAURI_INTERNALS__').invoke('set_project_color', { request: { projectId: 'beta', expectedRevision: 0, color: null } }));
  expect(changed).toMatchObject({ id: 'beta', revision: 1, color: null, hasPreset: true });
});
