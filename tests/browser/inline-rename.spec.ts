import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { openMore } from './v2-ui-fixture';

const list = (page: Page) => page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
const row = (page: Page, name: string) => list(page).getByRole('option', { name: new RegExp(`^${name.replace(/[.()]/g, '\\$&')}`) });
const field = (page: Page) => page.getByRole('textbox', { name: '새 이름', exact: true });
const names = (page: Page): Promise<string[]> => page.evaluate(() => Reflect.get(window, 'p4Calls')
  .filter((item: { command: string }) => item.command === 'prepare_operation').map((item: { args: { request: { action: { name: string } } } }) => item.args.request.action.name));
const executed = (page: Page): Promise<number> => page.evaluate(() => Reflect.get(window, 'p4Calls').filter((item: { command: string }) => item.command === 'execute_operation').length);
const selectedText = (page: Page) => field(page).evaluate((input: HTMLInputElement) => input.value.slice(input.selectionStart ?? 0, input.selectionEnd ?? 0));

async function open(page: Page, { entryCount = 5, name = '한글.txt', setting }: { entryCount?: number; name?: string; setting?: 'list' | 'dialog' } = {}) {
  await installOperations(page, entryCount);
  await page.addInitScript(({ name, setting }) => {
    if (setting) localStorage.setItem('projectpane.pref.rename', JSON.stringify(setting));
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__');
    const previous = bridge.invoke;
    bridge.invoke = async (command: string, args: { request?: { action?: { kind?: string } } }) => {
      const value = await previous(command, args);
      if (['start_listing', 'read_listing', 'set_listing_view'].includes(command)) for (const entry of value.batch.entries) if (entry.id === 'entry-0') entry.name = name;
      if (command === 'prepare_operation' && args.request?.action?.kind === 'rename') value.sources = [`C:\\Temporary\\${name}`];
      return value;
    };
  }, { name, setting });
  await page.goto('/');
  await list(page).getByRole('option').first().click();
  await expect(page.getByRole('button', { name: '패널 1 이름 변경', exact: true })).toBeEnabled();
}
/** The service is done: the first entry has the new name `name` and is listed at `index`. */
async function finish(page: Page, name: string, index = 0) {
  await page.evaluate(({ name, index }) => {
    const id = 'w-' + [...name].map(char => char.charCodeAt(0).toString(16).padStart(4, '0')).join('');
    Reflect.get(window, 'p3ChangeRows')(0, 1, []);
    Reflect.get(window, 'p3ChangeRows')(index, 0, [{ id, name, kind: 'file', sizeBytes: 12, modifiedAtMs: 0 }]);
    Reflect.get(window, 'p4Finish')();
  }, { name, index });
}

test('F2 edits the name in the list, and Enter applies it once', async ({ page }) => {
  await open(page); await list(page).press('F2');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(field(page)).toBeFocused();
  await expect(field(page)).toHaveValue('한글.txt');
  expect(await selectedText(page)).toBe('한글');
  const [name, input] = [(await row(page, '한글.txt').locator('.file-name').boundingBox())!, (await field(page).boundingBox())!];
  expect(input.y).toBeGreaterThanOrEqual(name.y - 4); expect(input.y + input.height).toBeLessThanOrEqual(name.y + name.height + 4);
  await page.keyboard.type('보고서'); await page.keyboard.press('Enter');
  await expect(field(page)).toHaveCount(0);
  await expect(list(page)).toBeFocused();
  expect(await names(page)).toEqual(['보고서.txt']); expect(await executed(page)).toBe(1);
  // The renamed entry stays selected at its new place, so the next key acts on it.
  await finish(page, '보고서.txt', 3);
  await expect(row(page, '보고서.txt')).toHaveAttribute('aria-selected', 'true');
  await expect(list(page).locator('[role=option][aria-selected=true]')).toHaveCount(1);
  await list(page).press('F2'); await expect(field(page)).toHaveValue('보고서.txt');
});

for (const [name, stem] of [['archive.tar.gz', 'archive'], ['.env', '.env'], ['README', 'README']] as const) test(`only the name of ${name} is selected`, async ({ page }) => {
  await open(page, { name }); await list(page).press('F2');
  expect(await selectedText(page)).toBe(stem);
});

test('Escape and an unchanged name change nothing', async ({ page }) => {
  await open(page); await list(page).press('F2');
  await field(page).fill('다른 이름.txt'); await field(page).press('Escape');
  await expect(field(page)).toHaveCount(0); await expect(list(page)).toBeFocused();
  await list(page).press('F2'); await field(page).press('Enter');
  await expect(field(page)).toHaveCount(0); await expect(list(page)).toBeFocused();
  await list(page).press('F2'); await field(page).fill(''); await row(page, '파일-3.txt').click();
  await expect(field(page)).toHaveCount(0);
  await expect(page.getByRole('alert')).toHaveCount(0);
  expect(await names(page)).toEqual([]);
});

test('a click elsewhere applies the name and selects what was clicked', async ({ page }) => {
  await open(page); await list(page).press('F2'); await field(page).fill('보고서.txt');
  await row(page, '파일-3.txt').click();
  await expect(field(page)).toHaveCount(0);
  await expect.poll(() => executed(page)).toBe(1); expect(await names(page)).toEqual(['보고서.txt']);
  await finish(page, '보고서.txt');
  await expect(row(page, '보고서.txt')).toBeVisible();
  await expect(row(page, '파일-3.txt')).toHaveAttribute('aria-selected', 'true');
  await expect(list(page).locator('[role=option][aria-selected=true]')).toHaveCount(1);
});

test('the field stays while another program has the focus', async ({ page }) => {
  await open(page); await list(page).press('F2'); await field(page).fill('초안.txt');
  // The page keeps its active element when the window loses the focus.
  await field(page).evaluate((input: HTMLInputElement) => input.dispatchEvent(new FocusEvent('focusout', { bubbles: true })));
  await expect(field(page)).toHaveValue('초안.txt'); expect(await names(page)).toEqual([]);
});

test('a changed extension is confirmed first', async ({ page }) => {
  await open(page); await list(page).press('F2');
  await field(page).fill('한글.csv'); await field(page).press('Enter');
  const dialog = page.getByRole('dialog', { name: '이름 변경', exact: true });
  await expect(dialog.getByRole('alert')).toContainText('파일 내용이나 형식은 변환되지 않으며');
  await expect(dialog).toContainText('한글.csv'); await expect(field(page)).toHaveCount(0);
  expect(await executed(page)).toBe(0);
  await dialog.getByRole('button', { name: '실행', exact: true }).click();
  await expect(dialog).toHaveCount(0); expect(await executed(page)).toBe(1);
  await finish(page, '한글.csv');
  await expect(row(page, '한글.csv')).toHaveAttribute('aria-selected', 'true');
});

test('a name that cannot be used keeps the field and says why', async ({ page }) => {
  await open(page); await list(page).press('F2');
  await field(page).fill('a:b.txt'); await field(page).press('Enter');
  await expect(page.getByRole('alert')).toContainText('Windows에서 사용할 수 있는 파일명');
  await expect(field(page)).toBeFocused(); expect(await names(page)).toEqual([]);
  await page.evaluate(() => Reflect.set(window, 'p4PrepareError', 'destination_exists'));
  await field(page).fill('파일-3.txt'); await expect(page.getByRole('alert')).toHaveCount(0);
  await field(page).press('Enter');
  await expect(page.getByRole('alert')).toContainText('같은 이름');
  await expect(field(page)).toHaveValue('파일-3.txt'); await expect(field(page)).toBeFocused();
  await expect(page.getByRole('alert')).toBeInViewport({ ratio: 1 });
  await page.evaluate(() => Reflect.set(window, 'p4PrepareError', null));
  await field(page).fill('파일-9.txt'); await field(page).press('Enter');
  await expect(field(page)).toHaveCount(0); expect(await executed(page)).toBe(1);
});

test('the reason is in view for the last row on screen too', async ({ page }) => {
  await open(page, { entryCount: 200 }); await list(page).press('End');
  await expect(row(page, '파일-199.txt')).toHaveAttribute('aria-selected', 'true');
  await list(page).press('F2'); await field(page).fill('CON'); await field(page).press('Enter');
  await expect(page.getByRole('alert')).toBeInViewport({ ratio: 0.99 }); await expect(field(page)).toBeInViewport({ ratio: 0.99 });
});

test('a click elsewhere with a taken name leaves the entry as it was and says so', async ({ page }) => {
  await open(page); await page.evaluate(() => Reflect.set(window, 'p4PrepareError', 'destination_exists'));
  await list(page).press('F2'); await field(page).fill('파일-3.txt'); await row(page, '파일-2.txt').click();
  await expect(field(page)).toHaveCount(0);
  await expect(page.getByRole('alert')).toContainText('같은 이름');
  await expect(row(page, '파일-2.txt')).toHaveAttribute('aria-selected', 'true');
});

test('what is typed survives a refresh and a scroll', async ({ page }) => {
  await open(page, { entryCount: 300 }); await list(page).press('F2'); await field(page).fill('작성 중.txt');
  await page.evaluate(() => Reflect.get(window, 'p3ChangeRows')(0, 0, [{ id: 'w-0061', name: 'a', kind: 'file', sizeBytes: 1, modifiedAtMs: 0 }]));
  await field(page).press('F5');
  await expect(row(page, 'a')).toBeVisible();
  await expect(field(page)).toHaveValue('작성 중.txt'); await expect(field(page)).toBeFocused();
  // It moved with its row.
  await expect.poll(async () => Math.round((await field(page).boundingBox())!.y - (await row(page, '한글.txt').boundingBox())!.y)).toBeLessThan(5);
  await list(page).evaluate(element => { element.scrollTop = 4000; });
  await expect(row(page, '한글.txt')).toHaveCount(0);
  await list(page).evaluate(element => { element.scrollTop = 0; });
  await expect(field(page)).toHaveValue('작성 중.txt');
  await field(page).press('Enter'); await expect(field(page)).toHaveCount(0);
  expect(await names(page)).toEqual(['작성 중.txt']);
});

test('the field closes with a notice when its entry is gone', async ({ page }) => {
  await open(page); await list(page).press('F2'); await field(page).fill('작성 중.txt');
  await page.evaluate(() => Reflect.get(window, 'p3ChangeRows')(0, 1, []));
  await field(page).press('F5');
  await expect(field(page)).toHaveCount(0);
  await expect(page.getByText('이름을 바꾸던 항목이 목록에서 사라져')).toBeVisible();
  // The keyboard goes back to the list.
  await expect(list(page)).toBeFocused();
  expect(await names(page)).toEqual([]);
});

test('Escape does not look like a cancel once the name was sent', async ({ page }) => {
  await open(page); await list(page).press('F2'); await field(page).fill('보고서.txt');
  await page.evaluate(() => Reflect.set(window, 'p4HoldPrepare', true));
  await field(page).press('Enter');
  await expect.poll(async () => (await names(page)).length).toBe(1);
  await field(page).press('Escape');
  await expect(field(page)).toBeVisible();
  await page.evaluate(() => Reflect.get(window, 'p4Release')());
  await expect(field(page)).toHaveCount(0); await expect(list(page)).toBeFocused();
  expect(await executed(page)).toBe(1);
});

test('a refusal that comes after the tab was left is still told', async ({ page }) => {
  await open(page); await list(page).press('F2'); await field(page).fill('보고서.txt');
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'), previous = bridge.invoke;
    bridge.invoke = async (command: string, args: unknown) => {
      if (command !== 'prepare_operation') return previous(command, args);
      await new Promise(resolve => Reflect.set(window, 'refuse', resolve));
      throw { code: 'destination_exists' };
    };
  });
  await field(page).press('Enter');
  await expect.poll(() => page.evaluate(() => typeof Reflect.get(window, 'refuse'))).toBe('function');
  await field(page).press('Control+t');
  await expect(field(page)).toHaveCount(0);
  await page.evaluate(() => Reflect.get(window, 'refuse')());
  await expect(page.getByRole('alert').filter({ hasText: '같은 이름의 항목이 이미 있습니다' })).toBeVisible();
});

test('a taken name is explained without choices that a rename does not have', async ({ page }) => {
  await open(page); await page.evaluate(() => Reflect.set(window, 'p4PrepareError', 'destination_exists'));
  await list(page).press('F2'); await field(page).fill('있는 이름.txt'); await field(page).press('Enter');
  await expect(page.locator('.rename-reason')).toContainText('다른 이름을 입력하세요');
  await expect(page.locator('.rename-reason')).not.toContainText('건너뛰기');
});

test('a service that is busy did not rename, and says so in the field', async ({ page }) => {
  await open(page);
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'), previous = bridge.invoke;
    bridge.invoke = async (command: string, args: unknown) => { if (command === 'execute_operation') throw { code: 'busy' }; return previous(command, args); };
  });
  await list(page).press('F2'); await field(page).fill('보고서.txt'); await field(page).press('Enter');
  await expect(page.locator('.rename-reason')).toContainText('다른 작업을 처리 중');
  await expect(field(page)).toBeFocused();
  // What was prepared is given back, so it does not count against the limit.
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'p4Prepared').size)).toBe(0);
});

test('a rename that is done before its start is answered is selected too', async ({ page }) => {
  await open(page);
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'), previous = bridge.invoke;
    let reads = 0;
    bridge.invoke = async (command: string, args: unknown) => {
      if (command === 'get_operation_state') reads++;
      const answer = await previous(command, args);
      if (command === 'execute_operation') {
        const name = '보고서.txt', id = 'w-' + [...name].map(char => char.charCodeAt(0).toString(16).padStart(4, '0')).join('');
        Reflect.get(window, 'p3ChangeRows')(0, 1, [{ id, name, kind: 'file', sizeBytes: 12, modifiedAtMs: 0 }]);
        const early = structuredClone(answer); Reflect.get(window, 'p4Finish')();
        const from = reads;
        while (reads < from + 2) await new Promise(resolve => setTimeout(resolve, 50));
        return early;
      }
      return answer;
    };
  });
  await list(page).press('F2'); await field(page).fill('보고서.txt'); await field(page).press('Enter');
  await expect(field(page)).toHaveCount(0, { timeout: 8000 });
  await expect(row(page, '보고서.txt')).toHaveAttribute('aria-selected', 'true');
  await expect(page.getByText('이름을 바꾸던 항목이 목록에서 사라져')).toHaveCount(0);
});

test('a late question about the extension does not take over another dialog', async ({ page }) => {
  await open(page);
  const second = page.getByRole('region', { name: '패널 2', exact: true });
  await second.locator('[role="tab"][data-source="real"]').click();
  await second.getByRole('textbox', { name: '패널 2 주소', exact: true }).fill('D:\\대상');
  await second.getByRole('textbox', { name: '패널 2 주소', exact: true }).press('Enter');
  await expect(second.getByRole('button', { name: '패널 2 새 폴더', exact: true })).toBeEnabled();
  await list(page).getByRole('option').first().click();
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'), previous = bridge.invoke;
    bridge.invoke = async (command: string, args: { identity?: { pane: number } }) => {
      if (command === 'start_listing' && args.identity?.pane === 0) await new Promise(resolve => Reflect.set(window, 'releaseRead', resolve));
      return previous(command, args);
    };
  });
  await list(page).press('F2'); await field(page).fill('보고서.md'); await field(page).press('F5');
  await expect(list(page)).toHaveAttribute('aria-busy', 'true');
  await field(page).press('Enter');
  await second.getByRole('button', { name: '패널 2 새 폴더', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '새 폴더', exact: true });
  await dialog.getByRole('textbox').first().fill('쓰던 폴더');
  await page.evaluate(() => Reflect.get(window, 'releaseRead')());
  await expect(list(page)).toHaveAttribute('aria-busy', 'false');
  await expect(page.getByText('다른 창이 열려 있어 이름을 바꾸지 않았습니다', { exact: false })).toHaveCount(1);
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole('textbox').first()).toHaveValue('쓰던 폴더');
  await expect(page.getByRole('dialog', { name: '이름 변경', exact: true })).toHaveCount(0);
});

test('keys typed in the field do not act on the list', async ({ page }) => {
  await open(page); await list(page).press('F2');
  for (const key of ['End', 'Backspace', 'Delete', 'Home', 'ArrowDown', 'Space', 'Control+a', 'Control+c', 'Control+x', 'Control+v', 'Shift+Delete', 'F2', 'ContextMenu']) await field(page).press(key);
  await expect(page.getByRole('dialog')).toHaveCount(0); await expect(page.locator('[role=menu]')).toHaveCount(0);
  await expect(field(page)).toBeVisible();
  await field(page).fill('이름'); await field(page).click(); await field(page).dblclick();
  await expect(field(page)).toBeVisible();
  await expect(page.getByRole('searchbox', { name: '패널 1 이름 필터' })).toHaveValue('');
  expect(await page.evaluate(() => Reflect.get(window, 'p4Calls').filter((item: { command: string }) => /transfer|copy_capture|clipboard/.test(item.command)).length)).toBe(0);
});

test('Enter that ends Korean input applies the name once, as in Explorer', async ({ page }) => {
  await open(page); await list(page).press('F2'); await field(page).fill('보고서.txt');
  const key = (init: object) => field(page).evaluate((input, init) => input.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, cancelable: true, code: 'Enter', ...init })), init);
  await field(page).dispatchEvent('compositionstart');
  await key({ key: 'Process', keyCode: 229, isComposing: true });
  expect(await names(page)).toEqual([]);
  await field(page).dispatchEvent('compositionend');
  await expect(field(page)).toBeVisible();
  // The Korean input method passes the same key on once its composition is done; others keep it.
  await key({ key: 'Enter', keyCode: 13 });
  await expect(field(page)).toHaveCount(0);
  expect(await names(page)).toEqual(['보고서.txt']); expect(await executed(page)).toBe(1);
});

test('a lost reply is reported and the rename is not sent again', async ({ page }) => {
  await open(page); await page.evaluate(() => Reflect.set(window, 'p4LoseReply', true));
  await list(page).press('F2'); await field(page).fill('보고서.txt'); await field(page).press('Enter');
  await expect(field(page)).toHaveCount(0);
  await expect(page.getByRole('alert')).toContainText('작업 접수 상태를 확인하지 못했습니다');
  expect(await executed(page)).toBe(1);
});

test('the menu and the button open the field too', async ({ page }) => {
  await open(page);
  await page.getByRole('button', { name: '패널 1 이름 변경', exact: true }).click();
  await expect(field(page)).toBeFocused(); await field(page).press('Escape');
  await row(page, '한글.txt').click({ button: 'right' });
  await page.getByRole('menuitem', { name: /^이름 변경/ }).click();
  await expect(field(page)).toBeFocused(); expect(await selectedText(page)).toBe('한글');
});

test('the setting brings the dialog back', async ({ page }) => {
  await open(page);
  await openMore(page, 'settings');
  const settings = page.getByRole('dialog', { name: '설정', exact: true });
  const group = settings.getByRole('group', { name: '이름 변경', exact: true });
  await expect(group.getByRole('radio', { name: '목록에서 바로' })).toBeChecked();
  await group.getByRole('radio', { name: '창에서' }).check();
  await page.keyboard.press('Escape');
  await list(page).press('F2');
  const dialog = page.getByRole('dialog', { name: '이름 변경', exact: true });
  await dialog.getByRole('textbox', { name: '이름', exact: true }).fill('보고서'); await page.keyboard.press('Enter');
  await expect(dialog).toHaveCount(0);
  // The dialog keeps the renamed entry selected as well.
  await finish(page, '보고서.txt', 2);
  await expect(row(page, '보고서.txt')).toHaveAttribute('aria-selected', 'true');
});
