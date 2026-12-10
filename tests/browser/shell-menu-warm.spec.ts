import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { installPausedClock, runUntil } from './paused-clock';

type MenuResult = 'accepted' | 'cancelled' | 'failed';

const list = (page: Page) => page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
const warmCalls = (page: Page) => page.evaluate(() => Reflect.get(window, 'warmCalls') as number);
const stored = (page: Page, key: string) => page.evaluate(key => localStorage.getItem(`projectpane.pref.${key}`), key);

// Answers warm_shell_menu (counting calls) and the Windows menu export with `menu`.
async function setup(page: Page, preferences: Record<string, boolean>, options: { clock?: boolean; menu?: MenuResult } = {}) {
  // With a clock, time stands still from the first script on and moves only when the test moves it: the 3 s
  // warm-up timer starts with the first listing and must not run while the page loads.
  if (options.clock) await installPausedClock(page);
  await installOperations(page, 3);
  await page.addInitScript(({ preferences, menu }) => {
    for (const [key, value] of Object.entries(preferences)) localStorage.setItem(`projectpane.pref.${key}`, JSON.stringify(value));
    Reflect.set(window, 'warmCalls', 0);
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__');
    const previous = bridge.invoke;
    bridge.invoke = async (command: string, args: { action?: string }) => {
      if (command === 'warm_shell_menu') { Reflect.set(window, 'warmCalls', Reflect.get(window, 'warmCalls') + 1); return null; }
      const response = await previous(command, args);
      if (command === 'export_to_explorer' && args.action === 'context_menu') {
        if (menu === 'failed') throw { code: 'io_error' };
        return menu === 'accepted';
      }
      return response;
    };
  }, { preferences, menu: options.menu ?? 'accepted' });
  await page.goto('/');
  if (options.clock) {
    // Steps small enough that loading never comes near the warm-up time.
    await runUntil(page, async () => await list(page).getByRole('option').count() === 3);
  }
  await expect(list(page).getByRole('option')).toHaveCount(3);
  // Ready without a click: the warm-up timer counts from the last input.
  await expect(page.getByRole('button', { name: '패널 1 새 폴더', exact: true })).toBeEnabled();
}


test('warms the Windows menu once, 3 s after the last input, for someone who has used it', async ({ page }) => {
  await setup(page, { shellMenuUsed: true }, { clock: true });
  await list(page).getByRole('option').first().click();
  await page.clock.runFor(2900);
  expect(await warmCalls(page)).toBe(0);
  await list(page).press('ArrowDown');
  await page.clock.runFor(2900);
  expect(await warmCalls(page)).toBe(0);
  await page.clock.runFor(200);
  await expect.poll(() => warmCalls(page)).toBe(1);
  await page.mouse.wheel(0, 40);
  await page.clock.runFor(10_000);
  expect(await warmCalls(page)).toBe(1);
});

test('never warms the Windows menu for someone who has not used it', async ({ page }) => {
  await setup(page, { shellMenuUsed: false }, { clock: true });
  await page.clock.runFor(10_000);
  expect(await warmCalls(page)).toBe(0);
});

for (const [menu, used] of [['accepted', 'true'], ['cancelled', 'true'], ['failed', null]] as const) {
  test(`a Windows menu that ends ${menu} ${used ? 'marks' : 'does not mark'} the menu as used`, async ({ page }) => {
    await setup(page, {}, { menu });
    expect(await stored(page, 'shellMenuUsed')).toBeNull();
    await list(page).getByRole('option').first().click({ button: 'right', modifiers: ['Shift'] });
    if (menu === 'failed') await expect(page.getByRole('alert')).toContainText('명령이 실행됐는지 확인');
    else await expect(page.locator('.transfer-status')).toContainText(menu === 'accepted' ? 'Windows 메뉴의 명령을 전달했습니다' : 'Windows 메뉴를 취소했습니다');
    expect(await stored(page, 'shellMenuUsed')).toBe(used);
  });
}

test('diagnostics logs the time from the Windows menu request to tracking, read when it logs', async ({ page }) => {
  const logged: string[] = [];
  page.on('console', message => { if (message.text().includes('[diagnostics] Windows menu')) logged.push(message.text()); });
  await setup(page, { diagnostics: false });
  const track = async () => {
    await list(page).getByRole('option').first().click({ button: 'right', modifiers: ['Shift'] });
    await expect(page.locator('.transfer-status')).toContainText('Windows 메뉴의 명령을 전달했습니다');
    await page.evaluate(() => Reflect.get(window, 'p3Emit')('projectpane-shell-menu', 'tracking'));
  };
  await track();
  await page.evaluate(() => new Promise(requestAnimationFrame));
  expect(logged).toEqual([]);
  await page.evaluate(() => localStorage.setItem('projectpane.pref.diagnostics', 'true'));
  await track();
  await expect.poll(() => logged.length).toBe(1);
  expect(logged[0]).toMatch(/request to tracking \d+\.\d ms$/);
});
