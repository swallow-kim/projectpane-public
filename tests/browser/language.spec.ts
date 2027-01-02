import { expect, test } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { installOperations } from './p4-operation-fixture';
import { closeSettings, findButton, languageSelect, openSettings } from './v2-ui-fixture';

test('language switches immediately, persists after reload and preserves file content', async ({ page }) => {
  await installOperations(page, 3); await page.goto('/');
  // The language selector is in Settings.
  await openSettings(page);
  await expect(languageSelect(page)).toHaveValue('ko');
  const row = page.getByRole('listbox').first().getByRole('option').first();
  await expect(row).toBeVisible();
  const filename = await row.locator('.file-name').textContent();
  await languageSelect(page).selectOption('en');
  await expect(page.locator('html')).toHaveAttribute('lang', 'en');
  await closeSettings(page);
  await expect(findButton(page)).toHaveAccessibleName(/^Find projects/);
  await expect(page.getByRole('region', { name: 'Pane 1', exact: true })).toBeVisible();
  await expect(page.locator('.column-label').filter({ hasText: /^Name$/ }).first()).toBeVisible();
  expect(await row.locator('.file-name').textContent()).toBe(filename);
  await page.reload();
  await openSettings(page);
  await expect(languageSelect(page)).toHaveValue('en');
  await expect(findButton(page)).toHaveAccessibleName(/^Find projects/);
  await languageSelect(page).selectOption('ko');
  await closeSettings(page);
  await expect(findButton(page)).toHaveAccessibleName(/^프로젝트, 폴더, 명령 찾기/);
  await expect(page.locator('html')).toHaveAttribute('lang', 'ko');
});
test('invalid saved language falls back to Korean', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('projectpane.language.v1', 'unsupported'));
  await page.goto('/'); await openSettings(page); await expect(languageSelect(page)).toHaveValue('ko');
});
test('storage failure is visible and does not block switching', async ({ page }) => {
  await page.addInitScript(() => { Storage.prototype.setItem = () => { throw new Error('storage blocked'); }; });
  await page.goto('/'); await openSettings(page); await languageSelect(page).selectOption('en');
  await expect(page.getByRole('alert').filter({ hasText: 'The language preference could not be saved.' })).toBeVisible();
  await closeSettings(page);
  await expect(findButton(page)).toHaveAccessibleName(/^Find projects/);
});
test('the first start is in the language of Windows, and the next ones stay in it', async ({ page }) => {
  await installProjects(page);
  await page.addInitScript(() => {
    if (sessionStorage.getItem('started')) return;
    sessionStorage.setItem('started', 'yes');
    Reflect.set(window, 'p3FirstLanguage', 'en');
  });
  await page.goto('/');
  await expect(findButton(page)).toHaveAccessibleName(/^Find projects/);
  await expect(page.locator('html')).toHaveAttribute('lang', 'en');
  await page.reload();
  await expect(findButton(page)).toHaveAccessibleName(/^Find projects/);
  await openSettings(page);
  await expect(languageSelect(page)).toHaveValue('en');
});
