import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { projectAction, projectDialog } from './v2-ui-fixture';

// Project tabs that do not fit: a thin bar over the strip's bottom edge shows
// the position, its thumb can be dragged, and a plain mouse wheel scrolls.

const strip = (page: Page) => page.locator('.project-tabs');
const bar = (page: Page) => page.locator('.project-strip .tab-scrollbar');
const thumb = (page: Page) => page.locator('.project-strip .tab-scrollbar__thumb');
const scrolled = (page: Page) => strip(page).evaluate(element => element.scrollLeft);
const range = (page: Page) => strip(page).evaluate(element => element.scrollWidth - element.clientWidth);
const box = async (page: Page) => (await thumb(page).boundingBox())!;

async function open(page: Page, projects: number) {
  await installProjects(page, false, false, false, 1, projects);
  await page.goto('/');
  await expect(page.locator('.project-tabs [data-project-id="alpha"]')).toBeEnabled();
}

test('tabs that fit show no scroll bar, and the wheel does nothing', async ({ page }) => {
  await open(page, 2);
  await expect(bar(page)).toBeHidden();
  await strip(page).hover();
  await page.mouse.wheel(0, 120);
  expect(await scrolled(page)).toBe(0);
});

test('a vertical wheel scrolls tabs that do not fit, and the thumb follows to both ends', async ({ page }, info) => {
  await open(page, 14);
  await expect(bar(page)).toBeVisible();
  const height = await page.locator('.project-tabs [data-project-id="alpha"]').evaluate(element => element.getBoundingClientRect().height);
  const start = await box(page), area = (await strip(page).boundingBox())!;
  expect(start.x).toBeCloseTo(area.x, 0);
  // The bar lies over the strip's bottom edge and takes nothing from the tabs.
  expect(start.y + start.height).toBeCloseTo(area.y + area.height, 0);
  expect(height).toBe(await strip(page).evaluate(element => element.clientHeight - parseFloat(getComputedStyle(element).paddingTop)));
  await page.screenshot({ path: info.outputPath('rest.png'), clip: { x: 0, y: 0, width: 1280, height: 80 } });
  await strip(page).hover();
  await page.mouse.wheel(0, 120);
  await expect.poll(() => scrolled(page)).toBe(120);
  await page.mouse.wheel(0, 20_000);
  await expect.poll(async () => Math.abs(await scrolled(page) - await range(page))).toBeLessThanOrEqual(1);
  await expect.poll(async () => { const end = await box(page); return Math.round(end.x + end.width); }).toBe(Math.round(area.x + area.width));
  await page.mouse.wheel(0, -20_000);
  await expect.poll(() => scrolled(page)).toBe(0);
});

test('dragging the thumb scrolls without selecting, reordering or opening anything', async ({ page }, info) => {
  await open(page, 14);
  const start = await box(page), area = (await strip(page).boundingBox())!;
  const y = start.y + start.height - 2;
  await page.mouse.move(start.x + 10, y);
  await page.mouse.down();
  await page.mouse.move(start.x + 10 + (area.width - start.width) / 2, y, { steps: 4 });
  await page.screenshot({ path: info.outputPath('dragging.png'), clip: { x: 0, y: 0, width: 1280, height: 80 } });
  await expect.poll(async () => Math.abs(await scrolled(page) - await range(page) / 2)).toBeLessThan(6);
  // The pointer may leave the strip while it holds the thumb.
  await page.mouse.move(area.x + area.width + 200, y + 300, { steps: 4 });
  await expect.poll(async () => Math.abs(await scrolled(page) - await range(page))).toBeLessThanOrEqual(1);
  await page.mouse.up();
  await page.mouse.move(start.x, y + 200);
  expect(Math.abs(await scrolled(page) - await range(page))).toBeLessThanOrEqual(1);
  await expect(page.locator('.project-tabs [data-project-id="alpha"]')).toHaveAttribute('aria-selected', 'true');
  expect(await page.evaluate(() => Reflect.get(window, 'p3Calls').filter((call: { command: string }) => /reorder|open_project|select/.test(call.command)).length)).toBeLessThanOrEqual(1);
});

test('the bar comes and goes with the window width', async ({ page }) => {
  await page.setViewportSize({ width: 1920, height: 900 });
  await open(page, 5);
  await expect(bar(page)).toBeHidden();
  await page.setViewportSize({ width: 900, height: 700 });
  await expect(bar(page)).toBeVisible();
  await page.setViewportSize({ width: 1920, height: 900 });
  await expect(bar(page)).toBeHidden();
});

test('a project created while the tabs do not fit is scrolled into view', async ({ page }) => {
  await open(page, 14);
  await projectAction(page, '새 프로젝트');
  const dialog = projectDialog(page, '새 프로젝트');
  await dialog.getByRole('textbox', { name: '프로젝트 이름' }).fill('Created');
  await dialog.getByRole('textbox', { name: '루트 경로' }).fill('C:\\Created');
  await dialog.getByRole('button', { name: '만들기', exact: true }).click();
  const created = page.locator('.project-tabs [role=tab][aria-selected=true]');
  await expect(created).toContainText('Created');
  await expect.poll(async () => {
    const tab = (await created.boundingBox())!, area = (await strip(page).boundingBox())!;
    return tab.x >= area.x - 1 && tab.x + tab.width <= area.x + area.width + 1;
  }).toBe(true);
});
