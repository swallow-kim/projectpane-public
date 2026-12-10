import { expect, test, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { openJobs } from './v2-ui-fixture';

// A paste or delete changes the pane's folder before the app hears that its job finished. That change is the
// app's own: the pane is read, but it shows no "변경 감지됨". A change in another folder at the same moment, and
// a change in the same folder well after the job, still show it.
const list = (page: Page, pane: number) => page.locator(`[data-pane="${pane}"] [role="listbox"]`);
const notice = (page: Page, pane: number) => page.locator(`[data-pane="${pane}"] .watch-changed`);
const address = (page: Page, pane: number) => page.getByRole('textbox', { name: `패널 ${pane + 1} 주소`, exact: true });
const listingStarts = (page: Page, path: string) => page.evaluate(path => (Reflect.get(window, 'p3Calls') as { command: string; args: { path?: string } }[])
  .filter(call => call.command === 'start_listing' && call.args.path === path).length, path);
const seen = (page: Page, pane: number) => page.evaluate(pane => (Reflect.get(window, 'noticeSeen') as boolean[])[pane], pane);
const jobsButton = 'section[aria-label="복사·삭제 작업"] > button';

async function start(page: Page) {
  await installOperations(page);
  await page.addInitScript(() => {
    Reflect.set(window, 'p3Push', { watch: true, operations: true, copyJobs: true });
    Reflect.set(window, 'p3Watch', { changed: [], unavailable: [] });
    // Per pane, whether it ever showed the change notice, however briefly.
    Reflect.set(window, 'noticeSeen', [false, false, false, false]);
    new MutationObserver(() => {
      for (const element of document.querySelectorAll('[data-pane] .watch-changed')) {
        const pane = Number(element.closest('[data-pane]')?.getAttribute('data-pane'));
        (Reflect.get(window, 'noticeSeen') as boolean[])[pane] = true;
      }
    }).observe(document, { childList: true, subtree: true });
  });
  await page.goto('/');
  await expect(list(page, 0)).toHaveAttribute('aria-busy', 'false');
}

/** Reports `paths` as changed on the next ask and sends the watch event. */
const change = (page: Page, paths: readonly string[]) => page.evaluate(paths => {
  (Reflect.get(window, 'p3Watch') as { changed: string[] }).changed.push(...paths);
  Reflect.get(window, 'p3Emit')('projectpane-watch', null);
}, paths);

/** Waits until the watch service has been asked for exactly `paths` once more than `asks` times. */
const asked = (page: Page, paths: readonly string[]) => page.evaluate(paths => (Reflect.get(window, 'p3Calls') as { command: string; args: { paths?: string[] } }[])
  .filter(call => call.command === 'poll_watch' && JSON.stringify(call.args.paths) === JSON.stringify(paths)).length, paths);

test("a paste's own change in the pane's folder shows no change notice; another folder's change at the same moment does", async ({ page }) => {
  await start(page);
  const own = await address(page, 0).inputValue();
  const other = `${own}\\other`;
  // Pane 2 shows another folder, so the watch asks for both.
  await address(page, 1).fill(other); await address(page, 1).press('Enter');
  await expect(address(page, 1)).toHaveValue(other);
  await expect(list(page, 1)).toHaveAttribute('aria-busy', 'false');
  const targets = await page.evaluate(() => {
    const calls = Reflect.get(window, 'p3Calls') as { command: string; args: { paths?: string[] } }[];
    return calls.filter(call => call.command === 'poll_watch' && call.args.paths?.length).at(-1)?.args.paths ?? [];
  });
  expect(targets).toContain(own); expect(targets).toContain(other);
  // The first answer admits the folders; a change is reported only from the next one on.
  await page.evaluate(() => Reflect.get(window, 'p3Emit')('projectpane-watch', null));
  await expect.poll(() => asked(page, targets)).toBeGreaterThanOrEqual(2);

  await list(page, 0).press('Control+v');
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'p4CopyJobs').size)).toBe(1);
  await openJobs(page);
  await expect(page.locator(jobsButton)).toContainText('진행 1');
  const ownReads = await listingStarts(page, own);
  const otherReads = await listingStarts(page, other);
  // The copy writes into the pane's folder while another program changes pane 2's folder.
  await change(page, [own, other]);
  await expect(notice(page, 1)).toBeVisible();
  // Both are read once the change is quiet; the own one never showed the notice.
  await expect.poll(() => listingStarts(page, own)).toBe(ownReads + 1);
  await expect.poll(() => listingStarts(page, other)).toBe(otherReads + 1);
  await expect(notice(page, 1)).toBeHidden();
  expect(await seen(page, 0)).toBe(false);

  // The job ends; its last change can still arrive after the app heard of the end.
  await page.evaluate(() => {
    for (const job of Reflect.get(window, 'p4CopyJobs').values()) Object.assign(job, { status: 'succeeded', rootsCompleted: 1, outcomeCount: 1, counts: { changed: 1, skipped: 0, failed: 0, unknown: 0 } });
    Reflect.get(window, 'p3Emit')('projectpane-copy-jobs', null);
  });
  await expect(page.locator(jobsButton)).not.toContainText('진행 1');
  const afterEnd = await listingStarts(page, own);
  await change(page, [own]);
  await expect.poll(() => listingStarts(page, own)).toBe(afterEnd + 1);
  expect(await seen(page, 0)).toBe(false);
});

test('a change in the folder well after the paste finished shows the change notice again', async ({ page }) => {
  await page.clock.install();
  await start(page);
  const own = await address(page, 0).inputValue();
  await page.evaluate(() => Reflect.get(window, 'p3Emit')('projectpane-watch', null));
  await expect.poll(() => asked(page, [own])).toBeGreaterThanOrEqual(2);
  await list(page, 0).press('Control+v');
  await expect.poll(() => page.evaluate(() => Reflect.get(window, 'p4CopyJobs').size)).toBe(1);
  await page.evaluate(() => {
    for (const job of Reflect.get(window, 'p4CopyJobs').values()) Object.assign(job, { status: 'succeeded', rootsCompleted: 1, outcomeCount: 1, counts: { changed: 1, skipped: 0, failed: 0, unknown: 0 } });
    Reflect.get(window, 'p3Emit')('projectpane-copy-jobs', null);
  });
  await openJobs(page);
  await expect(page.locator(jobsButton)).toBeVisible();
  await expect(page.locator(jobsButton)).not.toContainText('진행 1');
  // Past the grace time the folder's changes are another program's again.
  await page.clock.runFor(2500);
  await change(page, [own]);
  await expect(notice(page, 0)).toBeVisible();
});
