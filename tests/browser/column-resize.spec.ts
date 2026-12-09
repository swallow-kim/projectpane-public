import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';

test.beforeEach(async ({ page }) => { await installOperations(page, 3); await page.goto('/'); });

const viewCalls = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p3Calls') as { command: string; args: { view?: unknown } }[])
  .filter(call => call.command === 'set_listing_view').map(call => call.args.view));
async function readyPane(page: Page) {
  const pane = page.getByRole('region', { name: '패널 1', exact: true });
  const list = pane.getByRole('listbox');
  await expect(list.getByRole('option').first()).toBeVisible();
  await expect(list).toHaveAttribute('aria-busy', 'false');
  // The watch-unavailable notice moves the panes down; wait for it before
  // measuring the handles.
  await expect(page.getByText('자동 갱신을 사용할 수 없습니다.', { exact: false })).toBeVisible();
  return { pane, list, header: (index: number) => pane.getByRole('columnheader').nth(index) };
}

test('clicking a column title sorts by it and flips direction', async ({ page }) => {
  const { pane, list, header } = await readyPane(page);
  await expect(pane.getByRole('columnheader')).toHaveCount(4);
  await expect(header(0)).toHaveAttribute('aria-sort', 'ascending');
  for (const index of [1, 2, 3]) await expect(header(index)).not.toHaveAttribute('aria-sort');
  await header(2).getByRole('button', { name: '크기', exact: true }).click();
  await expect.poll(() => viewCalls(page)).toEqual([{ sort: 'size', direction: 'asc', foldersFirst: true, filter: '' }]);
  await expect(header(2)).toHaveAttribute('aria-sort', 'ascending');
  await expect(header(0)).not.toHaveAttribute('aria-sort');
  await expect(pane.getByRole('combobox', { name: '정렬 기준', exact: true })).toHaveValue('size');
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await header(2).getByRole('button', { name: '크기', exact: true }).click();
  await expect.poll(() => viewCalls(page)).toEqual([
    { sort: 'size', direction: 'asc', foldersFirst: true, filter: '' },
    { sort: 'size', direction: 'desc', foldersFirst: true, filter: '' },
  ]);
  await expect(header(2)).toHaveAttribute('aria-sort', 'descending');
  // The type column sorts too, and starts ascending again.
  await expect(list).toHaveAttribute('aria-busy', 'false');
  await header(1).getByRole('button', { name: '유형', exact: true }).click();
  await expect(header(1)).toHaveAttribute('aria-sort', 'ascending');
  await expect.poll(async () => (await viewCalls(page)).at(-1)).toEqual({ sort: 'type', direction: 'asc', foldersFirst: true, filter: '' });
});

test('dragging the resize handle does not sort', async ({ page }) => {
  const { pane, header } = await readyPane(page);
  await expect(header(0)).toHaveAttribute('aria-sort', 'ascending');
  for (const index of [1, 2]) {
    const handle = header(index).getByRole('separator');
    const box = await handle.boundingBox(); if (!box) throw new Error('resize handle required');
    // Ends over the title of the column, where a click would sort.
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2); await page.mouse.down();
    await page.mouse.move(box.x - 30, box.y + box.height / 2, { steps: 5 }); await page.mouse.up();
    // Double-clicking the handle resets the width and does not sort either.
    await handle.dblclick();
  }
  await expect(pane.getByRole('separator', { name: '크기 열 너비', exact: true })).toHaveAttribute('aria-valuenow', '96');
  await page.waitForTimeout(300);
  expect(await viewCalls(page)).toEqual([]);
  await expect(header(0)).toHaveAttribute('aria-sort', 'ascending');
  for (const index of [1, 2, 3]) await expect(header(index)).not.toHaveAttribute('aria-sort');
});

test('all four columns resize, align with rows and persist without changing selection', async ({ page }) => {
  const pane = page.getByRole('region', { name: '패널 1', exact: true });
  const list = pane.getByRole('listbox');
  await expect(list.getByRole('option').first()).toBeVisible();
  // The watch-unavailable notice moves the panes down; wait for it before
  // measuring the handles.
  await expect(page.getByText('자동 갱신을 사용할 수 없습니다.', { exact: false })).toBeVisible();
  const selected = await list.getByRole('option', { selected: true }).count();
  for (const label of ['이름', '유형', '크기', '수정한 날짜']) {
    const handle = pane.getByRole('separator', { name: `${label} 열 너비`, exact: true });
    await handle.scrollIntoViewIfNeeded();
    const box = await handle.boundingBox(); if (!box) throw new Error('resize handle required');
    const before = await handle.locator('..').evaluate(el => el.getBoundingClientRect().width);
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2); await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2 + 50, box.y + box.height / 2, { steps: 5 }); await page.mouse.up();
    await expect(handle).toHaveAttribute('aria-valuenow', String(Math.round(before + 50)));
  }
  const saved = await page.evaluate(() => localStorage.getItem('projectpane.columns.v1.0'));
  expect(saved).not.toBeNull();
  expect(await list.getByRole('option', { selected: true }).count()).toBe(selected);
  const aligned = await pane.evaluate(el => {
    const headings = [...el.querySelectorAll('.column-label')];
    const cells = [...el.querySelector('.file-row')!.children];
    return headings.every((heading, i) => Math.abs(heading.getBoundingClientRect().x - cells[i].getBoundingClientRect().x) <= 1);
  });
  expect(aligned).toBe(true);
  await page.reload();
  await expect(pane.getByRole('separator', { name: '유형 열 너비', exact: true })).toHaveAttribute('aria-valuenow', '130');
  expect(await page.evaluate(() => localStorage.getItem('projectpane.columns.v1.0'))).toBe(saved);
});

test('keyboard bounds, reset, Escape and pointer cancellation retain usable columns', async ({ page }) => {
  const pane = page.getByRole('region', { name: '패널 1', exact: true });
  const handle = pane.getByRole('separator', { name: '유형 열 너비', exact: true });
  await handle.focus(); await handle.press('ArrowRight'); await expect(handle).toHaveAttribute('aria-valuenow', '90');
  await handle.press('Shift+ArrowLeft'); await expect(handle).toHaveAttribute('aria-valuenow', '89');
  await handle.press('Home'); await expect(handle).toHaveAttribute('aria-valuenow', '56');
  await handle.dblclick(); await expect(handle).toHaveAttribute('aria-valuenow', '80');
  for (const cancel of ['Escape', 'pointercancel']) {
    const box = await handle.boundingBox(); if (!box) throw new Error('handle required');
    await page.mouse.move(box.x + 5, box.y + 5); await page.mouse.down(); await page.mouse.move(box.x + 60, box.y + 5);
    if (cancel === 'Escape') await page.keyboard.press('Escape'); else await handle.dispatchEvent('pointercancel', { pointerId: 1 });
    await page.mouse.up(); await expect(handle).toHaveAttribute('aria-valuenow', '80');
  }
  await expect(pane.getByRole('listbox').getByRole('option').first()).toBeVisible();
});
