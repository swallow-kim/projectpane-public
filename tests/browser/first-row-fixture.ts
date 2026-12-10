import { expect, type Page } from '@playwright/test';
// A newly listed folder focuses its first row without selecting it. Tests that
// act on the first row select it the way a user does: with a click.
export async function selectFirstRow(page: Page, pane = 1) {
  const row = page.getByRole('listbox', { name: `패널 ${pane} 파일 목록`, exact: true }).getByRole('option').first();
  await row.click();
  await expect(row).toHaveAttribute('aria-selected', 'true');
}
