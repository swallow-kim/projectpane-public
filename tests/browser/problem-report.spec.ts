import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { openSettings } from './v2-ui-fixture';

// Settings shows where the diagnostic log is and opens that folder; failures the window
// meets go to the log as redacted lines. The log location here is the fixture's own.

async function install(page: Page, log: { directory: string | null }, openFails = false) {
  await installProjects(page, false, false, true);
  await page.addInitScript(({ log, openFails }) => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'), base = bridge.invoke;
    const events: unknown[] = [], opened: string[] = [];
    Object.assign(window, { logEvents: events, logOpened: opened });
    bridge.invoke = async (command: string, args: { event?: unknown }) => {
      if (command === 'log_location') return log;
      if (command === 'open_log_folder') { opened.push(command); if (openFails) throw { code: 'io_error' }; return null; }
      if (command === 'record_client_event') { events.push(args.event); return null; }
      return base(command, args);
    };
  }, { log, openFails });
  await page.goto('/');
  await expect(page.getByRole('tablist', { name: '프로젝트', exact: true }).getByRole('tab', { name: 'Alpha', exact: true })).toBeEnabled();
}

test('Settings shows the log folder and opens it', async ({ page }) => {
  await install(page, { directory: 'C:\\Data\\foundation\\logs' });
  const dialog = await openSettings(page);
  const group = dialog.getByRole('group', { name: '문제 보고', exact: true });
  await expect(group).toContainText('C:\\Data\\foundation\\logs');
  await expect(group).toContainText('current.jsonl');
  await group.getByRole('button', { name: '로그 폴더 열기', exact: true }).click();
  expect(await page.evaluate(() => Reflect.get(window, 'logOpened'))).toEqual(['open_log_folder']);
  await expect(group.getByRole('alert')).toHaveCount(0);
});

test('a log folder that cannot be opened says so, and the failure is written to the log', async ({ page }) => {
  await install(page, { directory: 'C:\\Data\\foundation\\logs' }, true);
  const group = (await openSettings(page)).getByRole('group', { name: '문제 보고', exact: true });
  await group.getByRole('button', { name: '로그 폴더 열기', exact: true }).click();
  await expect(group.getByRole('alert')).toContainText('탐색기 주소창');
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'logEvents'))).toContainEqual({ kind: 'command_failed', command: 'open_log_folder', code: 'io_error' });
});

test('without a log there is no problem-report section', async ({ page }) => {
  await install(page, { directory: null });
  const dialog = await openSettings(page);
  await expect(dialog.getByRole('button', { name: '닫기', exact: true })).toBeVisible();
  await expect(dialog.getByRole('group', { name: '문제 보고', exact: true })).toHaveCount(0);
});

test('an error nothing handled is written to the log without its path', async ({ page }) => {
  await install(page, { directory: 'C:\\Data\\foundation\\logs' });
  await page.evaluate(() => { setTimeout(() => { throw new TypeError('cannot read C:\\Users\\someone\\secret.txt: x'); }, 0); });
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'logEvents'))).toContainEqual({ kind: 'client_error', detail: 'TypeError: cannot read <path>: x' });
});
