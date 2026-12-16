import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';

const list = (page: Page, pane = 1) => page.getByRole('listbox', { name: `패널 ${pane} 파일 목록`, exact: true });
const projectTabs = (page: Page) => page.getByRole('tablist', { name: '프로젝트', exact: true });
const activeProject = (page: Page) => projectTabs(page).getByRole('tab', { selected: true });
const row = (page: Page, name: string) => list(page).getByTitle(name, { exact: true });

// Every tab opens its project's root. C:\Alpha holds 300 folders, C:\Beta 5; row
// names start with the folder's name. `holdStart` keeps start_listing until `releaseStart()`.
async function fixture(page: Page) {
  await installProjects(page, false, false, true, 5);
  await page.addInitScript(() => {
    type Args = { identity?: { requestId: string }; path?: string; offset?: number | null; entryId?: string };
    const api = Reflect.get(window, '__TAURI_INTERNALS__'), invoke = api.invoke;
    const held: (() => void)[] = [];
    const listed = new Map<string, string>();
    Object.assign(window, { releaseStart: () => { Reflect.set(window, 'holdStart', false); for (const release of held.splice(0)) release(); } });
    const rows = (path: string) => Array.from({ length: path === 'C:\\Alpha' ? 300 : 5 }, (_, index) => ({
      id: `${path}#${index}`, name: `${path.split('\\').at(-1)}-${String(index).padStart(3, '0')}`, kind: 'folder', sizeBytes: null, modifiedAtMs: 0 }));
    api.invoke = async (command: string, args: Args & Record<string, unknown>) => {
      if (command === 'load_project') {
        const result = await invoke(command, args), workspace = structuredClone(result.workspace);
        for (const pane of workspace.panes) for (const tab of pane.tabs) if (tab.path.value === 'missing') tab.path = { kind: 'relative', value: '' };
        return { ...result, workspace };
      }
      if (!['start_listing', 'read_listing', 'locate_entry'].includes(command)) return invoke(command, args);
      const identity = args.identity!;
      if (command === 'start_listing') {
        listed.set(identity.requestId, args.path!);
        if (Reflect.get(window, 'holdStart')) await new Promise<void>(resolve => held.push(resolve));
      }
      const entries = rows(listed.get(identity.requestId) ?? '');
      if (command === 'locate_entry') {
        const index = entries.findIndex(entry => entry.id === args.entryId);
        return { identity, revision: 0, index: index < 0 ? null : index };
      }
      const offset = args.offset ?? 0;
      return { identity, batch: { offset, entries: entries.slice(offset, offset + 64), total: entries.length, complete: true, capped: false, snapshotBytes: 128, capReason: null, revision: 0 } };
    };
  });
  await page.goto('/');
  await expect(row(page, 'Alpha-000')).toBeVisible();
}
const switchTo = async (page: Page, name: string) => {
  await projectTabs(page).getByRole('tab', { name, exact: true }).click();
  await expect(activeProject(page)).toHaveAttribute('data-project-id', name.toLowerCase());
};

test('a newly listed folder focuses its first row without selecting it', async ({ page }) => {
  await fixture(page);
  await expect(list(page).locator('[data-focused="true"]')).toContainText('Alpha-000');
  await expect(list(page).locator('[aria-selected="true"]')).toHaveCount(0);
  await switchTo(page, 'Beta');
  await expect(row(page, 'Beta-000')).toBeVisible();
  await expect(list(page).locator('[aria-selected="true"]')).toHaveCount(0);
});

test('coming back to a project shows its rows at once, at the place it was left', async ({ page }) => {
  await fixture(page);
  await list(page).evaluate(element => { element.scrollTop = 150 * 26; });
  await expect(row(page, 'Alpha-150')).toBeVisible();
  await switchTo(page, 'Beta');
  await expect(row(page, 'Beta-000')).toBeVisible();
  await page.evaluate(() => Reflect.set(window, 'holdStart', true));
  await switchTo(page, 'Alpha');
  // The folder has not been read again yet: these are the remembered rows.
  await expect(row(page, 'Alpha-150')).toBeVisible();
  await expect(row(page, 'Beta-000')).toHaveCount(0);
  await expect(list(page).locator('[aria-selected="true"]')).toHaveCount(0);
  await page.evaluate(() => Reflect.get(window, 'releaseStart')());
  await expect(row(page, 'Alpha-150')).toBeVisible();
  await expect.poll(() => list(page).evaluate(element => element.scrollTop)).toBe(150 * 26);
  await expect(list(page).locator('[aria-selected="true"]')).toHaveCount(0);
});

test('clicking the project on screen while another one is still loading stays on it', async ({ page }) => {
  await fixture(page);
  await page.evaluate(() => {
    const api = Reflect.get(window, '__TAURI_INTERNALS__'), invoke = api.invoke;
    api.invoke = async (command: string, args: { request?: { projectId?: string } }) => {
      if (command === 'load_project' && args.request?.projectId === 'beta') await new Promise<void>(resolve => { Reflect.set(window, 'releaseBeta', resolve); });
      return invoke(command, args);
    };
  });
  await projectTabs(page).getByRole('tab', { name: 'Beta', exact: true }).click();
  await expect.poll(() => page.evaluate(() => typeof Reflect.get(window, 'releaseBeta'))).toBe('function');
  await projectTabs(page).getByRole('tab', { name: 'Alpha', exact: true }).click();
  await page.evaluate(() => Reflect.get(window, 'releaseBeta')());
  await expect(page.locator('main')).not.toHaveAttribute('data-switching', 'true');
  await page.waitForTimeout(600);
  await expect(activeProject(page)).toHaveAttribute('data-project-id', 'alpha');
  await expect(row(page, 'Alpha-000')).toBeVisible();
});
