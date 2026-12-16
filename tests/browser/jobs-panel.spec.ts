import { expect, test } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { jobsPanel, moreButton, openJobs } from './v2-ui-fixture';

// The job lists open from the More menu, in a panel below the More button.

test('the job lists open from the More menu by keyboard and close with Escape or a press elsewhere', async ({ page }) => {
  await installOperations(page);
  await page.goto('/');
  await expect(page.getByRole('button', { name: '패널 1 새 폴더', exact: true })).toBeEnabled();
  await moreButton(page).focus();
  await page.keyboard.press('Enter');
  await page.getByRole('menuitem', { name: '작업 기록', exact: true }).focus();
  await page.keyboard.press('Enter');
  await expect(jobsPanel(page)).toHaveAttribute('data-open', 'true');
  await expect(jobsPanel(page)).toBeFocused();
  await expect(jobsPanel(page)).toContainText('진행 중이거나 기록된 작업이 없습니다.');
  await page.keyboard.press('Escape');
  await expect(jobsPanel(page)).toHaveAttribute('data-open', 'false');
  await expect(moreButton(page)).toBeFocused();
  await openJobs(page);
  // Pressing More again closes the panel and opens the menu in its place.
  await moreButton(page).click();
  await expect(jobsPanel(page)).toHaveAttribute('data-open', 'false');
  await expect(page.getByRole('menu', { name: '더 보기' })).toBeVisible();
});

test('a job that needs review puts a dot on the More button and on its menu item', async ({ page }) => {
  await installOperations(page);
  await page.goto('/');
  await expect(page.getByRole('button', { name: '패널 1 새 폴더', exact: true })).toBeEnabled();
  await expect(moreButton(page).locator('.attention-dot')).toHaveCount(0);
  await page.evaluate(() => Reflect.get(window, 'p4Operations').set('op-1', {
    id: 'op-1', projectId: null, status: 'failed', journalSaved: true, counts: { changed: 0, skipped: 0, failed: 1, unknown: 0 },
  }));
  await expect(moreButton(page).locator('.attention-dot')).toBeVisible({ timeout: 15_000 });
  await expect(moreButton(page)).toHaveAccessibleDescription('진행 중이거나 확인이 필요한 작업이 있습니다.');
  await moreButton(page).click();
  await expect(page.getByRole('menuitem', { name: '작업 기록', exact: true }).locator('.attention-dot')).toBeVisible();
});
