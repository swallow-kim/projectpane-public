import { expect, type Page } from '@playwright/test';
import { openJobs } from './v2-ui-fixture';
// The file operation log is one of the two lists of the top bar's Jobs panel.
export async function expandOperations(page: Page) {
  await openJobs(page);
  const toggle = page.getByRole('button', { name: /파일 작업 \d+개/ });
  await expect(toggle).toBeVisible();
  if (await toggle.getAttribute('aria-expanded') === 'false') await toggle.click();
  await expect(toggle).toHaveAttribute('aria-expanded', 'true');
}
