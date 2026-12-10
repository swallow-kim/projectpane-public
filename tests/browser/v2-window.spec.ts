import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { featureCalls, installFeatures, type FeatureOptions } from './v2-feature-fixture';
import { closeSettings, openSettings } from './v2-ui-fixture';

// What the page tells the native window (title, title bar theme) and what it
// shows of the release information, plus the pane's bottom row at narrow widths.

async function open(page: Page, options: FeatureOptions = {}, entries = 0) {
  await installProjects(page, false, false, entries > 0, entries);
  await installFeatures(page, options);
  await page.goto('/');
  await expect(page.getByRole('tablist', { name: /^(프로젝트|Projects)$/ }).getByRole('tab', { name: 'Alpha', exact: true })).toBeEnabled();
}
const bar = (page: Page) => page.getByRole('group', { name: /^(상태 표시줄|Status bar)$/ });

test('the window title is told the open project at startup and whenever it changes', async ({ page }) => {
  await open(page);
  await expect.poll(() => featureCalls(page, 'set_window_project')).toEqual([{ name: 'Alpha' }]);
  const tabs = page.getByRole('tablist', { name: '프로젝트', exact: true });
  await tabs.getByRole('tab', { name: 'Beta', exact: true }).click();
  await expect.poll(() => featureCalls(page, 'set_window_project')).toEqual([{ name: 'Alpha' }, { name: 'Beta' }]);
  await tabs.getByRole('tab', { name: 'Alpha', exact: true }).click();
  await expect.poll(async () => (await featureCalls(page, 'set_window_project')).at(-1)).toEqual({ name: 'Alpha' });
});

test('a window opened on a folder, with no project, tells the title so', async ({ page }) => {
  await installProjects(page, true);
  await installFeatures(page);
  await page.goto('/');
  await expect.poll(() => featureCalls(page, 'set_window_project')).toEqual([{ name: null }]);
});

test('the status bar and Settings show the version with its release date', async ({ page }) => {
  await open(page, { release: { version: '2.0.0', releaseDate: '2026-12-10' } });
  await expect(bar(page).locator('.app-version')).toHaveText('버전 2.0.0 · 2026-12-10');
  const settings = await openSettings(page);
  await expect(settings.locator('.preferences-version')).toHaveText('ProjectPane 버전 2.0.0 · 2026-12-10');
  await closeSettings(page);
  expect(await featureCalls(page, 'release_info')).toHaveLength(1);
});

test('a build without a release date shows the version alone', async ({ page }) => {
  await open(page, { release: { version: '2.0.0', releaseDate: null } });
  await expect(bar(page).locator('.app-version')).toHaveText('버전 2.0.0');
});

test('without release information and window commands the page keeps its earlier version text and works', async ({ page }) => {
  const errors: string[] = [];
  page.on('pageerror', error => errors.push(error.message));
  await open(page, { release: 'unavailable', windowCommands: false });
  await expect(bar(page).locator('.app-version')).toHaveText(/^버전 \d+\.\d+\.\d+$/);
  const settings = await openSettings(page);
  await expect(settings.locator('.preferences-version')).toHaveText(/^ProjectPane 버전 \d+\.\d+\.\d+$/);
  await settings.getByRole('radio', { name: '어둡게', exact: true }).check();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await closeSettings(page);
  expect(errors).toEqual([]);
});

test('the title bar theme is set at startup and when Settings changes the theme', async ({ page }) => {
  await open(page);
  await expect.poll(() => featureCalls(page, 'set_window_theme')).toEqual([{ theme: 'system' }]);
  const settings = await openSettings(page);
  await settings.getByRole('radio', { name: '어둡게', exact: true }).check();
  await expect.poll(() => featureCalls(page, 'set_window_theme')).toEqual([{ theme: 'system' }, { theme: 'dark' }]);
  await settings.getByRole('radio', { name: '밝게', exact: true }).check();
  await expect.poll(async () => (await featureCalls(page, 'set_window_theme')).at(-1)).toEqual({ theme: 'light' });
  await closeSettings(page);
  // The stored choice is sent again at the next start.
  await page.reload();
  await expect.poll(() => featureCalls(page, 'set_window_theme')).toEqual([{ theme: 'light' }]);
});

test('the status bar says nothing while nothing is happening', async ({ page }) => {
  await open(page);
  await expect(bar(page)).toBeVisible();
  await expect(bar(page)).not.toContainText('준비됨');
  await expect(page.locator('.transfer-status')).toHaveText('');
});

for (const [language, layout, selected] of [['ko', '4패널', /^1개 선택/], ['en', '4 panes', /^1 selected/], ['en', '3 panes (tall left)', /^1 selected/], ['ko', '3패널 (긴 패널 오른쪽)', /^1개 선택/]] as const) {
  test(`at 800px the selection count of a narrow pane is whole or ends in an ellipsis (${language}, ${layout})`, async ({ page }) => {
    await page.setViewportSize({ width: 800, height: 560 });
    await page.addInitScript(language => localStorage.setItem('projectpane.language.v1', language), language);
    await open(page, {}, 12);
    await page.getByRole('button', { name: layout, exact: true }).click();
    const panes = page.locator('.pane:visible');
    const count = await panes.count();
    for (let index = 0; index < count; index++) {
      const address = panes.nth(index).locator('input.address, .address input, [role=textbox]').first();
      await address.fill('C:\\Alpha'); await address.press('Enter');
      await panes.nth(index).locator('.file-row').first().click();
      const status = panes.nth(index).locator('.selection-status');
      await expect(status).toHaveText(selected);
      const fit = await status.evaluate(element => {
        const style = getComputedStyle(element), box = element.getBoundingClientRect();
        const actions = element.closest('footer')!.querySelector('.file-actions')!.getBoundingClientRect();
        const parent = element.parentElement!.getBoundingClientRect();
        return { whole: element.scrollWidth <= element.clientWidth, ellipsis: style.textOverflow === 'ellipsis' && style.overflow === 'hidden' && style.whiteSpace === 'nowrap',
          inside: box.right <= Math.min(actions.left, parent.right) + 0.5, width: box.width };
      });
      // Never cut mid-letter: the text fits, or it is shortened with an ellipsis inside its own box.
      expect(fit.whole || fit.ellipsis, JSON.stringify(fit)).toBe(true);
      expect(fit.inside, JSON.stringify(fit)).toBe(true);
      expect(fit.width).toBeGreaterThan(20);
      // The whole text stays available.
      await expect(status).toHaveAttribute('title', selected);
    }
  });
}
