import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { projectAction } from './v2-ui-fixture';

// A project with no session file (created without a workspace and not saved yet, or written by 1.11.0 and never
// saved) opens its preset or initial workspace quietly. A damaged session still shows the recovery notice.
const projectTabs = (page: Page) => page.getByRole('tablist', { name: '프로젝트', exact: true });
const activeProject = (page: Page) => projectTabs(page).getByRole('tab', { selected: true });
const recoveryNotice = (page: Page) => page.locator('.status-bar .notice[data-level=alert]').filter({ hasText: '저장된 상태를 복구하거나 일부 상태를 적용하지 못했습니다' });
const loads = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string; args: { request: { projectId: string; source: string } } }[])
  .filter(call => call.command === 'load_project').map(call => call.args.request));
const switchTo = async (page: Page, name: string, id: string) => {
  await projectTabs(page).getByRole('tab', { name, exact: true }).click();
  await expect(activeProject(page)).toHaveAttribute('data-project-id', id);
  await expect(page.locator('[data-pane="0"] [role="listbox"]')).toHaveAttribute('aria-busy', 'false');
};

test('projects without a session open and switch back and forth without the recovery notice', async ({ page }) => {
  await installProjects(page);
  await page.goto('/');
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'alpha');
  await projectAction(page, '새 프로젝트');
  await page.getByRole('textbox', { name: '프로젝트 이름', exact: true }).fill('Fresh');
  await page.getByRole('textbox', { name: '루트 경로', exact: true }).fill('C:\\Fresh');
  await page.getByRole('button', { name: '만들기', exact: true }).click();
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'created-2');
  await switchTo(page, 'Beta', 'beta');
  await switchTo(page, 'Fresh', 'created-2');
  await switchTo(page, 'Alpha', 'alpha');
  // Each switch asked for the session, and some had none to give.
  const asked = await loads(page);
  expect(asked.filter(request => request.source === 'session').map(request => request.projectId)).toEqual(expect.arrayContaining(['alpha', 'beta', 'created-2']));
  await expect(recoveryNotice(page)).toHaveCount(0);
});

test('a damaged session still shows the recovery notice', async ({ page }) => {
  await installProjects(page);
  await page.addInitScript(() => Reflect.set(window, 'p3SessionFaults', { beta: 'invalid_document' }));
  await page.goto('/');
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'alpha');
  await expect(recoveryNotice(page)).toHaveCount(0);
  await switchTo(page, 'Beta', 'beta');
  await expect(recoveryNotice(page)).toBeVisible();
});
