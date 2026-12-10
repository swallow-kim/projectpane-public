import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { openJobs } from './v2-ui-fixture';

// The desktop service pushes these changes; the fixture stands in for it with p3Emit.
async function start(page: Page) {
  await installOperations(page);
  await page.addInitScript(() => Reflect.set(window, 'p3Push', { watch: false, operations: true, copyJobs: true }));
  await page.goto('/');
}
const reads = (page: Page, command: string) => page.evaluate(name => Reflect.get(window, 'p4Calls').filter((call: { command: string }) => call.command === name).length, command);

test('pushed operation state is read once per event, not on a timer while an operation runs', async ({ page }) => {
  await start(page);
  await page.getByRole('button', { name: '패널 1 새 폴더', exact: true }).click();
  const folder = page.getByRole('dialog', { name: '새 폴더', exact: true });
  await folder.getByRole('textbox').fill('queued');
  await folder.getByRole('button', { name: '대상 확인', exact: true }).click();
  await folder.getByRole('button', { name: '실행', exact: true }).click();
  await expect(folder).not.toBeVisible();
  const history = page.getByRole('region', { name: '파일 작업 기록' });
  await openJobs(page);
  await expect(history).toBeVisible();
  const before = await reads(page, 'get_operation_state');
  // Polling would read every 250 ms while the operation is unfinished.
  await page.waitForTimeout(1500);
  expect(await reads(page, 'get_operation_state')).toBe(before);
  await page.evaluate(() => { Reflect.get(window, 'p4Finish')(); Reflect.get(window, 'p3Emit')('projectpane-operation-state', null); });
  await expect(history).toContainText('완료');
  expect(await reads(page, 'get_operation_state')).toBe(before + 1);
});

test('pushed copy jobs are read once per event, not on a timer while a job runs', async ({ page }) => {
  await start(page);
  const list = page.locator('[data-pane="0"] [role="listbox"]');
  await expect(list).toHaveAttribute('aria-busy', 'false'); await list.press('Control+v');
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'p4CopyJobs').size)).toBe(1);
  await openJobs(page);
  await page.getByRole('region', { name: '복사·삭제 작업', exact: true }).getByRole('button', { name: /^복사·삭제 작업/ }).click();
  const dialog = page.getByRole('dialog', { name: '작업 진행과 결과', exact: true });
  await expect(dialog.getByRole('button', { name: '복사 취소', exact: true })).toBeEnabled();
  const before = await reads(page, 'list_copy_jobs');
  // Polling would read every 500 ms while the job runs.
  await page.waitForTimeout(1500);
  expect(await reads(page, 'list_copy_jobs')).toBe(before);
  await page.evaluate(() => {
    for (const job of Reflect.get(window, 'p4CopyJobs').values()) Object.assign(job, { status: 'succeeded', counts: { changed: 1, skipped: 0, failed: 0, unknown: 0 }, outcomeCount: 1, rootsCompleted: 1 });
    Reflect.get(window, 'p3Emit')('projectpane-copy-jobs', null);
  });
  await expect(dialog).toContainText('완료 1 · 건너뜀 0 · 실패 0');
  expect(await reads(page, 'list_copy_jobs')).toBe(before + 1);
});

type Kind = 'copy' | 'delete' | 'operation';
const listingStarts = (page: Page) => page.evaluate(() => Reflect.get(window, 'p3Calls').filter((call: { command: string }) => call.command === 'start_listing').length);
const watchPolls = (page: Page) => page.evaluate(() => Reflect.get(window, 'p3Calls').filter((call: { command: string; args: { paths?: string[] } }) => call.command === 'poll_watch' && call.args.paths?.length).length);
const noticeSeen = (page: Page) => page.evaluate(() => Reflect.get(window, 'noticeSeen') as boolean);
const trayButton = (kind: Kind) => `section[aria-label="${kind === 'operation' ? '파일 작업 기록' : '복사·삭제 작업'}"] > button`;

// Everything pushed, with a working watch; the service already holds one job or operation of each
// of `kinds` with `status` when the app starts. `noticeSeen` records whether a pane ever showed
// "변경 감지됨". With `holdFirstReads` the first job list and operation state reads wait for `releaseReads()`.
async function startWatched(page: Page, kinds: readonly Kind[], status: 'running' | 'succeeded', holdFirstReads = false) {
  await installOperations(page);
  await page.addInitScript(({ kinds, status, holdFirstReads }) => {
    Reflect.set(window, 'p3Push', { watch: true, operations: true, copyJobs: true });
    Reflect.set(window, 'p3Watch', { changed: [], unavailable: [] });
    Reflect.set(window, 'noticeSeen', false);
    new MutationObserver(() => { if (document.querySelector('.watch-changed')) Reflect.set(window, 'noticeSeen', true); }).observe(document, { childList: true, subtree: true });
    const counts = () => ({ changed: 0, skipped: 0, failed: 0, unknown: 0 });
    const job = { projectId: null, status, rootsTotal: 1, rootsCompleted: 0, outcomeCount: 0, journalSaved: true, bytesCopied: 0, bytesFound: 0, scanComplete: false };
    for (const kind of kinds) {
      if (kind === 'operation') Reflect.get(window, 'p4Operations').set('operation-seeded', { id: 'operation-seeded', projectId: null, status, counts: counts(), journalSaved: true });
      else Reflect.get(window, 'p4CopyJobs').set(`${kind}-seeded`, { ...job, id: `${kind}-seeded`, counts: counts(), ...(kind === 'delete' ? { kind } : {}) });
    }
    if (!holdFirstReads) return;
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    const held = new Set(['list_copy_jobs', 'get_operation_state']);
    let release = () => {};
    const released = new Promise<void>(resolve => { release = resolve; });
    Reflect.set(window, 'releaseReads', () => release());
    bridge.invoke = async (command, args) => {
      if (held.delete(command)) await released;
      return previous(command, args);
    };
  }, { kinds, status, holdFirstReads });
  await page.goto('/');
  await expect(page.locator('[data-pane="0"] [role="listbox"]')).toHaveAttribute('aria-busy', 'false');
  await expect.poll(() => watchPolls(page)).toBeGreaterThanOrEqual(1);
  // A second ask starts only after the first answer, which admits the folder, reached the pane.
  await page.evaluate(() => Reflect.get(window, 'p3Emit')('projectpane-watch', null));
  await expect.poll(() => watchPolls(page)).toBeGreaterThanOrEqual(2);
}
// In the page, so the change follows the trays' read by milliseconds (well inside the 1.5 s after a
// finished job): waits until each tray button is shown without `absent`, marks pane 1's folder as
// changed, sends the watch event and returns the listing reads before it.
const changeWhen = (page: Page, buttons: readonly string[], absent = '') => page.evaluate(async ({ buttons, absent }) => {
  const shown = () => buttons.every(selector => { const text = document.querySelector(selector)?.textContent; return text != null && (!absent || !text.includes(absent)); });
  const started = Date.now();
  while (!shown()) {
    if (Date.now() - started > 5000) throw new Error('the trays did not show the read');
    await new Promise(resolve => setTimeout(resolve, 5));
  }
  const calls = Reflect.get(window, 'p3Calls') as { command: string; args: { paths?: string[] } }[];
  const asks = calls.filter(call => call.command === 'poll_watch' && call.args.paths?.length);
  const path = asks[asks.length - 1].args.paths![0];
  const starts = calls.filter(call => call.command === 'start_listing').length;
  (Reflect.get(window, 'p3Watch') as { changed: string[] }).changed.push(path);
  Reflect.get(window, 'p3Emit')('projectpane-watch', null);
  return starts;
}, { buttons, absent });

for (const [kind, label] of [['copy', 'a copy job'], ['delete', 'a delete job'], ['operation', 'a file operation']] as const) test(`a pane changed by ${label} is read at once after it finishes, without the change notice`, async ({ page }) => {
  await startWatched(page, [kind], 'running');
  await expect(page.locator(trayButton(kind))).toContainText('진행 1');
  await page.evaluate(kind => {
    if (kind === 'operation') { Reflect.get(window, 'p4Finish')(); Reflect.get(window, 'p3Emit')('projectpane-operation-state', null); return; }
    for (const job of Reflect.get(window, 'p4CopyJobs').values()) Object.assign(job, { status: 'succeeded', rootsCompleted: 1 });
    Reflect.get(window, 'p3Emit')('projectpane-copy-jobs', null);
  }, kind);
  // The tray shows the finished job only after it told the app.
  const before = await changeWhen(page, [trayButton(kind)], '진행 1');
  await expect.poll(() => listingStarts(page)).toBe(before + 1);
  expect(await noticeSeen(page)).toBe(false);
});

test('jobs and operations already finished when the window loads do not make a changed pane read at once', async ({ page }) => {
  await startWatched(page, ['copy', 'delete', 'operation'], 'succeeded', true);
  await page.evaluate(() => Reflect.get(window, 'releaseReads')());
  const before = await changeWhen(page, [trayButton('copy'), trayButton('operation')]);
  // Read once the change is quiet, with the notice shown meanwhile.
  await expect.poll(() => noticeSeen(page)).toBe(true);
  await expect.poll(() => listingStarts(page)).toBe(before + 1);
});
