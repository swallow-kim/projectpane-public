import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { selectFirstRow } from './first-row-fixture';
import { chooseLanguage, openTransferDialog } from './v2-ui-fixture';

// The service chooses the new names; here it is a fixture that answers with window.p4CopyNames.
type Begin = { command: string; args: { request: Record<string, unknown>; newNames?: { scope: string; language: string } } };
const begins = (page: Page): Promise<Begin[]> => page.evaluate(() => Reflect.get(window, 'p4Calls').filter((item: { command: string }) => item.command === 'begin_copy_job'));
const list = (page: Page) => page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true });
const row = (page: Page, name: string) => list(page).getByRole('option', { name: new RegExp(`^${name.replace(/[.()]/g, '\\$&')}`) });
const dialog = (page: Page) => page.getByRole('dialog', { name: '파일 복사', exact: true });
async function open(page: Page, entryCount = 1) {
  await installOperations(page, entryCount); await page.goto('/');
  await selectFirstRow(page); await expect(page.getByRole('button', { name: '패널 1 이름 변경', exact: true })).toBeEnabled();
}
/** Copies the selection and pastes it into the same folder; the service answers with `names`. */
async function pasteCopies(page: Page, names: readonly string[]) {
  await page.evaluate(names => Reflect.set(window, 'p4CopyNames', names), names);
  await list(page).press('Control+c');
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'p4ClipboardMarker') ?? null)).not.toBeNull();
  await list(page).press('Control+v');
  await expect.poll(async () => (await begins(page)).length).toBeGreaterThan(0);
}
/** The copies are in the folder, at `index`, and the job is done. */
async function finish(page: Page, names: readonly string[], index: number) {
  await page.evaluate(({ names, index }) => {
    const id = (name: string) => 'w-' + [...name].map(char => char.charCodeAt(0).toString(16).padStart(4, '0')).join('');
    Reflect.get(window, 'p3ChangeRows')(index, 0, names.map(name => ({ id: id(name), name, kind: 'file', sizeBytes: 12, modifiedAtMs: 0 })));
    for (const job of Reflect.get(window, 'p4CopyJobs').values()) Object.assign(job, { status: 'succeeded', rootsCompleted: job.rootsTotal });
  }, { names, index });
}

test('a file pasted into its own folder is copied at once under a new name', async ({ page }) => {
  await open(page);
  await pasteCopies(page, ['한글 - 복사본.txt']);
  await expect(page.locator('.transfer-status')).toContainText('복사 작업');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  const [call] = await begins(page);
  expect(call.args.request).toMatchObject({ destination: 'C:\\Temporary', conflictPolicy: 'fail' });
  expect(call.args.request).not.toHaveProperty('name');
  expect(call.args.newNames).toEqual({ scope: 'own_folder', language: 'ko' });
});

test('the new name is asked for in the language of the app', async ({ page }) => {
  await open(page); await chooseLanguage(page, 'en');
  await page.getByRole('listbox', { name: 'Pane 1 file list' }).press('Control+v');
  await expect.poll(async () => (await begins(page)).at(-1)?.args.newNames).toEqual({ scope: 'own_folder', language: 'en' });
});

test('the copies are selected once they are made, so the next key acts on them', async ({ page }) => {
  await open(page, 200);
  const names = ['한글 - 복사본.txt', '다른 - 복사본.txt'];
  await pasteCopies(page, names);
  await expect(row(page, '한글.txt')).toHaveAttribute('aria-selected', 'true');
  // Far below the rows on screen: the list scrolls to the copies.
  await finish(page, names, 150);
  for (const name of names) await expect(row(page, name)).toHaveAttribute('aria-selected', 'true');
  await expect(list(page).locator('[role=option][aria-selected=true]')).toHaveCount(2);
  await expect(row(page, names[0])).toBeInViewport({ ratio: 1 });
  await list(page).press('Control+c');
  await expect.poll(() => page.evaluate(() => [...Reflect.get(window, 'p4CopyRoots').values()].at(-1))).toHaveLength(2);
});

test('a selection made while the copy runs is kept', async ({ page }) => {
  await open(page, 5);
  await pasteCopies(page, ['한글 - 복사본.txt']);
  await row(page, '파일-3.txt').click();
  await finish(page, ['한글 - 복사본.txt'], 1);
  await expect(row(page, '한글 - 복사본.txt')).toBeVisible();
  // The finished job was read: it is not in the running state any more.
  await expect(row(page, '파일-3.txt')).toHaveAttribute('aria-selected', 'true');
  await expect(list(page).locator('[role=option][aria-selected=true]')).toHaveCount(1);
});

/** Lets `start_listing` of the first pane wait, with the rows of that moment, while `holdRead` is set. */
async function holdReads(page: Page) {
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__'), previous = bridge.invoke;
    const held: (() => void)[] = [];
    Object.assign(window, { holdRead: true, releaseReads: () => { Reflect.set(window, 'holdRead', false); for (const release of held.splice(0)) release(); } });
    bridge.invoke = async (command: string, args: { identity?: { pane: number } }) => {
      const answer = await previous(command, args);
      if (command === 'start_listing' && args.identity?.pane === 0 && Reflect.get(window, 'holdRead')) await new Promise<void>(resolve => held.push(resolve));
      return answer;
    };
  });
}
/** The app has read that the job is done. */
async function seenDone(page: Page) {
  const reads = () => page.evaluate(() => Reflect.get(window, 'p4Calls').filter((item: { command: string }) => item.command === 'list_copy_jobs').length);
  const before = await reads();
  await expect.poll(reads).toBeGreaterThan(before);
  await page.waitForTimeout(100);
}

test('an open menu keeps the file it was opened for when the copy is done', async ({ page }) => {
  await open(page, 5);
  await pasteCopies(page, ['한글 - 복사본.txt']);
  await row(page, '한글.txt').click({ button: 'right' });
  const menu = page.getByRole('menu', { name: '파일 작업 메뉴', exact: true });
  await expect(menu).toBeVisible();
  await finish(page, ['한글 - 복사본.txt'], 1);
  await seenDone(page);
  await expect(menu).toBeVisible();
  await expect(row(page, '한글.txt')).toHaveAttribute('aria-selected', 'true');
  await menu.getByRole('menuitem', { name: '복사', exact: true }).click();
  await expect.poll(() => page.evaluate(() => [...Reflect.get(window, 'p4CopyRoots').values()].at(-1))).toEqual(['entry-0']);
});

test('an open dialog keeps its list, and the copies are selected when it closes', async ({ page }) => {
  await open(page, 5);
  await pasteCopies(page, ['한글 - 복사본.txt']);
  await openTransferDialog(page, 'copy');
  await finish(page, ['한글 - 복사본.txt'], 1);
  await seenDone(page);
  await expect(dialog(page)).toBeVisible();
  // The dialog acts on the list it was opened from, so that list is not read again under it.
  await expect(list(page).locator('.file-name[title="한글 - 복사본.txt"]')).toHaveCount(0);
  await dialog(page).getByRole('button', { name: '취소', exact: true }).click();
  await expect(row(page, '한글 - 복사본.txt')).toHaveAttribute('aria-selected', 'true');
  await expect(list(page).locator('[role=option][aria-selected=true]')).toHaveCount(1);
});

test('a selection made before the copy has started is kept too', async ({ page }) => {
  await open(page, 5);
  await page.evaluate(() => Reflect.set(window, 'p4HoldCopyStart', true));
  await pasteCopies(page, ['한글 - 복사본.txt']);
  await row(page, '파일-3.txt').click();
  await page.evaluate(() => { Reflect.set(window, 'p4HoldCopyStart', false); Reflect.get(window, 'p4Release')(); });
  await expect(page.locator('.transfer-status')).toContainText('복사 작업');
  await finish(page, ['한글 - 복사본.txt'], 1);
  await expect(row(page, '한글 - 복사본.txt')).toBeVisible();
  await expect(row(page, '파일-3.txt')).toHaveAttribute('aria-selected', 'true');
  await expect(list(page).locator('[role=option][aria-selected=true]')).toHaveCount(1);
});

test('a read that began before the copy was made does not lose its selection', async ({ page }) => {
  await open(page, 5);
  await pasteCopies(page, ['한글 - 복사본.txt']);
  await holdReads(page);
  await page.getByRole('region', { name: '패널 1', exact: true }).getByRole('button', { name: '새로 고침', exact: true }).click();
  await expect(list(page)).toHaveAttribute('aria-busy', 'true');
  await finish(page, ['한글 - 복사본.txt'], 1);
  await seenDone(page);
  await page.evaluate(() => Reflect.get(window, 'releaseReads')());
  await expect(row(page, '한글 - 복사본.txt')).toHaveAttribute('aria-selected', 'true');
  await expect(list(page).locator('[role=option][aria-selected=true]')).toHaveCount(1);
});

test('a name taken by another file offers a free name for the copy', async ({ page }) => {
  await open(page);
  await page.evaluate(() => { Reflect.set(window, 'p4SamplePaths', ['C:\\Temporary\\한글.txt']); Reflect.set(window, 'p4TransferError', 'destination_exists'); Reflect.set(window, 'p4TakenNames', ['한글 - 복사본.txt']); });
  await pasteCopies(page, []);
  const name = dialog(page).getByRole('textbox', { name: '복사할 새 이름', exact: true });
  await expect(name).toHaveValue('한글 - 복사본.txt');
  await expect(name).toBeFocused();
  // The part before the extension is selected, so typing replaces only it.
  expect(await name.evaluate((input: HTMLInputElement) => input.value.slice(input.selectionStart ?? 0, input.selectionEnd ?? 0))).toBe('한글 - 복사본');
  // The offered name is taken too: the next free one is used.
  await name.press('Enter');
  await expect(dialog(page)).toHaveCount(0);
  expect((await begins(page)).at(-1)?.args.request.name).toBe('한글 - 복사본 (2).txt');
});

test('a typed name that is taken is not changed', async ({ page }) => {
  await open(page);
  await page.evaluate(() => { Reflect.set(window, 'p4TransferError', 'destination_exists'); Reflect.set(window, 'p4TakenNames', ['초안.txt']); });
  await pasteCopies(page, []);
  const name = dialog(page).getByRole('textbox', { name: '복사할 새 이름', exact: true });
  await name.fill('초안.txt'); await name.press('Enter');
  await expect(dialog(page).getByRole('alert').filter({ hasText: '같은 이름' }).last()).toBeVisible();
  await expect(name).toHaveValue('초안.txt');
  expect(await page.evaluate(() => Reflect.get(window, 'p4CopyJobs').size)).toBe(0);
});

test('several items can all be copied under new names', async ({ page }) => {
  await open(page, 3); await list(page).press('Control+a');
  await expect(page.locator('.selection-status').first()).toContainText('3');
  await page.evaluate(() => Reflect.set(window, 'p4TransferError', 'destination_exists'));
  await pasteCopies(page, ['a.txt', 'b.txt', 'c.txt']);
  await expect(dialog(page).getByRole('textbox', { name: '복사할 새 이름', exact: true })).toHaveCount(0);
  const all = dialog(page).getByRole('checkbox', { name: '같은 이름이 있는 항목은 새 이름으로 복사', exact: true });
  const skip = dialog(page).getByRole('checkbox', { name: '같은 이름의 기존 파일 모두 건너뛰기', exact: true });
  await skip.check(); await all.check();
  await expect(skip).not.toBeChecked();
  await dialog(page).getByRole('button', { name: '복사', exact: true }).click();
  await expect(dialog(page)).toHaveCount(0);
  const call = (await begins(page)).at(-1)!;
  expect(call.args.newNames).toEqual({ scope: 'all', language: 'ko' });
  expect(call.args.request).toMatchObject({ conflictPolicy: 'fail' });
});

test('copying to another folder names nothing by itself', async ({ page }) => {
  await open(page); await openTransferDialog(page, 'copy');
  await dialog(page).getByRole('textbox', { name: '대상 폴더 절대 경로', exact: true }).fill('D:\\대상');
  await dialog(page).getByRole('button', { name: '복사', exact: true }).click();
  await expect(dialog(page)).toHaveCount(0);
  const [call] = await begins(page);
  expect(call.args).not.toHaveProperty('newNames');
  expect(call.args.request).not.toHaveProperty('name');
});
