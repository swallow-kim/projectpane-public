import { expect, test, type Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import { findButton, moreButton, openMore } from './v2-ui-fixture';

const list = (page: Page, pane = 1) => page.getByRole('listbox', { name: `패널 ${pane} 파일 목록`, exact: true });
const filter = (page: Page, pane = 1) => page.getByRole('searchbox', { name: `패널 ${pane} 이름 필터`, exact: true });
async function fixture(page: Page) {
  await installProjects(page, false, false, true, 140);
  await page.addInitScript(() => {
    const api = Reflect.get(window, '__TAURI_INTERNALS__'), invoke = api.invoke;
    const entries = Array.from({ length: 140 }, (_, i) => ({ id: `entry-${i}`, name: i === 0 ? 'Alpha.txt' : i === 1 ? 'alpine.txt' : i === 2 ? 'Beta.txt' : i === 100 ? 'Bravo.txt' : i === 130 ? '한글.txt' : `item-${i}.txt`, kind: 'file', sizeBytes: 12, modifiedAtMs: 0 }));
    const views = new Map<string, { filter: string; revision: number }>();
    const calls: { pane: number; filter: string }[] = [];
    const finds: { prefix: string; after: number | null; index: number | null }[] = [];
    // `dropEntry(id)` removes an entry from the folder for every later read.
    const dropped = new Set<string>();
    const rowsOf = (filter: string) => entries.filter(e => !dropped.has(e.id) && e.name.toLowerCase().includes(filter.toLowerCase()));
    Object.assign(window, { filterCalls: calls, findCalls: finds, filterWaiting: false, filterRelease: () => {}, dropEntry: (id: string) => dropped.add(id) });
    api.invoke = async (command: string, args: Record<string, any>) => {
      if (command === 'load_project') {
        const result = await invoke(command, args);
        result.workspace = structuredClone(result.workspace);
        result.workspace.panes[0].tabs[0].path = { kind: 'relative', value: '' };
        return result;
      }
      if (['start_listing', 'read_listing', 'set_listing_view'].includes(command)) {
        const key = JSON.stringify(args.identity);
        const previous = views.get(key) ?? { filter: '', revision: 0 };
        const view = command === 'read_listing' ? previous : { filter: args.view.filter, revision: previous.revision + (command === 'set_listing_view' ? 1 : 0) };
        views.set(key, view);
        const rows = rowsOf(view.filter);
        const result = { identity: args.identity, batch: { offset: args.offset ?? 0, entries: rows.slice(args.offset ?? 0, (args.offset ?? 0) + 64), total: rows.length, complete: true, capped: false, snapshotBytes: 128, capReason: null, revision: view.revision } };
        if (command === 'set_listing_view') {
          calls.push({ pane: args.identity.pane, filter: view.filter });
          if (Reflect.get(window, 'filterHold')) {
            Reflect.set(window, 'filterWaiting', true);
            return new Promise(resolve => { Reflect.set(window, 'filterRelease', () => { Reflect.set(window, 'filterWaiting', false); resolve(result); }); });
          }
        }
        return result;
      }
      // Finds by name in the shown view like the worker: after `after`, wrapping around once.
      if (command === 'find_entry') {
        const view = views.get(JSON.stringify(args.identity)) ?? { filter: '', revision: 0 };
        const rows = rowsOf(view.filter);
        const start = args.after === null || args.after >= rows.length ? 0 : args.after + 1;
        let index: number | null = null;
        for (let step = 0; step < rows.length && index === null; step++) {
          const at = (start + step) % rows.length;
          if (rows[at].name.toLowerCase().startsWith(args.prefix.toLowerCase())) index = at;
        }
        finds.push({ prefix: args.prefix, after: args.after, index });
        return { identity: args.identity, revision: view.revision, index, entryId: index === null ? null : rows[index].id };
      }
      if (command === 'locate_entry' && dropped.size) {
        const view = views.get(JSON.stringify(args.identity)) ?? { filter: '', revision: 0 };
        const index = rowsOf(view.filter).findIndex(e => e.id === args.entryId);
        return { identity: args.identity, revision: view.revision, index: index < 0 ? null : index };
      }
      return invoke(command, args);
    };
  });
  const errors: string[] = [];
  page.on('pageerror', e => errors.push(e.message));
  await page.goto('/');
  await expect(list(page).getByRole('option').first()).toHaveAttribute('data-focused', 'true');
  await expect(list(page).getByRole('option').first()).toHaveAttribute('aria-selected', 'false');
  return errors;
}

test('first character enters the filter exactly once and subsequent typing edits it normally', async ({ page }) => {
  const errors = await fixture(page);
  await list(page).focus();
  await page.keyboard.type('Bravo');
  await expect(filter(page)).toBeFocused();
  await expect(filter(page)).toHaveValue('Bravo');
  await expect(list(page).getByRole('option')).toHaveCount(1);
  await expect(list(page).getByRole('option')).toContainText('Bravo.txt');
  await expect(list(page).locator('[aria-selected="true"]')).toHaveCount(0);
  await page.keyboard.press('Backspace'); await page.keyboard.type('o.txt');
  await expect(filter(page)).toHaveValue('Bravo.txt');
  expect(errors).toEqual([]);
});

test('typing from a filtered or empty list replaces the query; Escape clears and returns focus', async ({ page }) => {
  await fixture(page);
  await filter(page).fill('Alpha');
  await expect(list(page).getByRole('option')).toHaveCount(1);
  await list(page).press('B');
  await expect(filter(page)).toHaveValue('B');
  await expect(list(page).getByRole('option')).toHaveCount(2);
  await filter(page).fill('no-such-name');
  await expect(list(page).getByRole('option')).toHaveCount(0);
  await list(page).press('a');
  await expect(filter(page)).toHaveValue('a');
  await expect(list(page).getByRole('option')).toHaveCount(4);
  await filter(page).press('Escape');
  await expect(filter(page)).toHaveValue(''); await expect(list(page)).toBeFocused();
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await expect(list(page).getByRole('option').first()).toHaveAttribute('aria-setsize', '140');
  await filter(page).focus(); await page.keyboard.press('Escape');
  await expect(list(page)).toBeFocused();
});

test('only the focused panel changes and existing keyboard selection remains available', async ({ page }) => {
  await fixture(page);
  await page.getByRole('button', { name: '2패널', exact: true }).click();
  await expect(list(page, 2)).toHaveAttribute('aria-busy', 'false');
  await list(page, 2).press('b');
  await expect(filter(page, 2)).toBeFocused(); await expect(filter(page, 2)).toHaveValue('b');
  await expect(filter(page)).toHaveValue('');
  await filter(page, 2).press('Escape');
  await expect(list(page, 2)).toHaveAttribute('aria-busy', 'false');
  await list(page).press('ArrowDown');
  await expect(list(page).locator('[data-entry-id="entry-1"]')).toHaveAttribute('aria-selected', 'true');
  await list(page).press('Space');
  await expect(list(page)).toBeFocused(); await expect(filter(page)).toHaveValue('');
});

test('IME, modifiers, editable fields and modal input do not redirect to the panel filter', async ({ page }) => {
  const errors = await fixture(page);
  await list(page).focus();
  await list(page).dispatchEvent('compositionstart');
  await list(page).dispatchEvent('keydown', { key: 'b', isComposing: true, keyCode: 229 });
  await list(page).dispatchEvent('compositionend', { data: '한' });
  for (const shortcut of ['Control+b', 'Alt+b', 'Meta+b']) await list(page).press(shortcut);
  await list(page).dispatchEvent('keydown', { key: 'b', repeat: true });
  await expect(filter(page)).toHaveValue(''); await expect(list(page)).toBeFocused();
  const address = page.getByRole('textbox', { name: '패널 1 주소', exact: true });
  await address.fill('address draft'); await address.press('b');
  await expect(address).toHaveValue('address draftb');
  await findButton(page).click();
  await page.getByRole('dialog').getByRole('combobox').fill('Beta');
  await expect(filter(page)).toHaveValue('');
  expect(await page.evaluate(() => Reflect.get(window, 'filterCalls'))).toEqual([]);
  expect(errors).toEqual([]);
});

test('filter composition commits only after composition ends and Escape does not cancel composition', async ({ page }) => {
  await fixture(page);
  await filter(page).focus();
  await filter(page).dispatchEvent('compositionstart');
  await filter(page).fill('한글');
  await filter(page).dispatchEvent('keydown', { key: 'Escape', isComposing: true, keyCode: 229 });
  await expect(filter(page)).toBeFocused(); await expect(filter(page)).toHaveValue('한글');
  expect(await page.evaluate(() => Reflect.get(window, 'filterCalls'))).toEqual([]);
  await filter(page).dispatchEvent('compositionend', { data: '한글' });
  await expect(list(page).getByRole('option')).toHaveCount(1);
  await expect(list(page).getByRole('option')).toContainText('한글.txt');
  await filter(page).press('Escape');
  await expect(filter(page)).toHaveValue(''); await expect(list(page)).toBeFocused();
});

test('rapid typing then Escape cannot let an older pending filter replace the clear request', async ({ page }) => {
  await fixture(page);
  await page.evaluate(() => Reflect.set(window, 'filterHold', true));
  await list(page).press('b');
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'filterWaiting'))).toBe(true);
  await page.keyboard.type('ravo');
  await expect(filter(page)).toHaveValue('bravo');
  await page.keyboard.press('Escape');
  await expect(list(page)).toBeFocused(); await expect(filter(page)).toHaveValue('');
  await page.evaluate(() => { Reflect.set(window, 'filterHold', false); Reflect.get(window, 'filterRelease')(); });
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await expect(list(page).getByRole('option').first()).toHaveAttribute('aria-setsize', '140');
  expect(await page.evaluate(() => Reflect.get(window, 'filterCalls').map((c: { filter: string }) => c.filter))).toEqual(['b', '']);
});

test('rapid filter input is immediate but sends only the latest coalesced query', async ({ page }) => {
  await fixture(page);
  await filter(page).focus();
  await page.keyboard.type('Bravo', { delay: 0 });
  await expect(filter(page)).toHaveValue('Bravo');
  await expect(list(page).getByRole('option')).toHaveCount(1);
  expect(await page.evaluate(() => Reflect.get(window, 'filterCalls').map((call: { filter: string }) => call.filter))).toEqual(['Bravo']);
  await expect(filter(page)).toBeFocused();
});

test('jump typing moves focus instead of filtering', async ({ page }) => {
  const errors = await fixture(page);
  const settings = moreButton(page);
  await openMore(page, 'settings');
  const dialog = page.getByRole('dialog', { name: '설정', exact: true });
  await expect(dialog.getByRole('radio', { name: '필터 시작', exact: true })).toBeChecked();
  await dialog.getByRole('radio', { name: '해당 항목으로 이동', exact: true }).check();
  await dialog.getByRole('button', { name: '닫기', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(settings).toBeFocused();
  const finds = () => page.evaluate(() => Reflect.get(window, 'findCalls') as { prefix: string; after: number | null; index: number | null }[]);
  await list(page).focus();
  // Characters typed within a second search together from the top.
  await page.keyboard.type('br');
  const bravo = list(page).locator('[data-entry-id="entry-100"]');
  await expect(bravo).toHaveAttribute('aria-selected', 'true');
  await expect(bravo).toHaveAttribute('data-focused', 'true');
  await expect(bravo).toBeInViewport();
  await expect(list(page).locator('[aria-selected="true"]')).toHaveCount(1);
  expect((await finds()).at(-1)).toEqual({ prefix: 'br', after: null, index: 100 });
  await expect(list(page)).toBeFocused();
  await expect(filter(page)).toHaveValue('');
  await expect(list(page).getByRole('option').first()).toHaveAttribute('aria-setsize', '140');
  // After a pause a single letter moves to the next name starting with it.
  await list(page).press('Home');
  await expect(list(page).locator('[data-entry-id="entry-0"]')).toHaveAttribute('aria-selected', 'true');
  await page.waitForTimeout(1100);
  await page.keyboard.type('a');
  await expect(list(page).locator('[data-entry-id="entry-1"]')).toHaveAttribute('aria-selected', 'true');
  expect((await finds()).at(-1)).toEqual({ prefix: 'a', after: 0, index: 1 });
  // Typing it again keeps cycling through those names.
  await page.keyboard.type('a');
  await expect(list(page).locator('[data-entry-id="entry-0"]')).toHaveAttribute('aria-selected', 'true');
  expect((await finds()).at(-1)).toEqual({ prefix: 'a', after: 1, index: 0 });
  // Letters typed within a second move to the first name starting with them.
  await page.waitForTimeout(1100);
  await page.keyboard.type('al');
  await expect.poll(async () => (await finds()).at(-1)).toEqual({ prefix: 'al', after: null, index: 0 });
  await expect(list(page).locator('[data-entry-id="entry-0"]')).toHaveAttribute('aria-selected', 'true');
  // No match leaves the selection where it was.
  await page.waitForTimeout(1100);
  await page.keyboard.type('q');
  await expect.poll(async () => (await finds()).at(-1)).toEqual({ prefix: 'q', after: 0, index: null });
  await expect(list(page).locator('[data-entry-id="entry-0"]')).toHaveAttribute('aria-selected', 'true');
  // With no row focused, here because the focused row vanished in a refresh, a single letter
  // searches from the top, so a matching first row is not skipped.
  await list(page).press('ArrowDown'); await list(page).press('ArrowDown');
  await expect(list(page).locator('[data-entry-id="entry-2"]')).toHaveAttribute('data-focused', 'true');
  await page.evaluate(() => Reflect.get(window, 'dropEntry')('entry-2'));
  await list(page).press('F5');
  await expect(list(page).getByRole('option').first()).toHaveAttribute('aria-setsize', '139');
  await expect(list(page).locator('[data-focused="true"]')).toHaveCount(0);
  await expect(list(page).locator('[aria-selected="true"]')).toHaveCount(0);
  await page.waitForTimeout(1100);
  await page.keyboard.type('a');
  await expect.poll(async () => (await finds()).at(-1)).toEqual({ prefix: 'a', after: null, index: 0 });
  await expect(list(page).locator('[data-entry-id="entry-0"]')).toHaveAttribute('aria-selected', 'true');
  await expect(filter(page)).toHaveValue('');
  expect(await page.evaluate(() => Reflect.get(window, 'filterCalls'))).toEqual([]);
  expect(errors).toEqual([]);
});
