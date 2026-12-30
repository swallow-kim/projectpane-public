import { expect, type Locator, type Page } from '@playwright/test';
import { installOperations } from './p4-operation-fixture';
import { installPausedClock, runUntil } from './paused-clock';

type HeldCall = { command: string; args: { entryId?: string } };
// Records every IPC call, answers activate_entry, and holds start_listing while
// `holdRefresh` is set, or the command named by `holdCommand`. A focus refresh
// restarts both panes, so keep every hold.
export async function holdRefreshes(page: Page, options: { clock?: boolean; entries?: number } = {}) {
  // A clock stands still from the start; the page loads with time moved in small steps.
  if (options.clock) await installPausedClock(page);
  const entries = options.entries ?? 3;
  await installOperations(page, entries); await page.goto('/');
  const pane = page.getByRole('region', { name: '패널 1', exact: true });
  const list = pane.getByRole('listbox');
  const watchNotice = page.getByText('자동 갱신을 사용할 수 없습니다.', { exact: false });
  if (options.clock) await runUntil(page, async () => await list.getByRole('option').count() > 0 && await list.getAttribute('aria-busy') === 'false' && await watchNotice.count() > 0);
  await expect(list.getByRole('option').first()).toHaveAttribute('aria-setsize', String(entries));
  await expect(list).toHaveAttribute('aria-busy', 'false');
  // The watch-unavailable notice moves the panes down; wait for it before any
  // test uses pointer coordinates.
  await expect(watchNotice).toBeVisible();
  await page.evaluate(() => {
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__');
    const previous = bridge.invoke;
    const calls: { command: string; args: unknown }[] = [];
    const held: { pane?: number; go: () => void }[] = [];
    Object.assign(window, { heldCalls: calls, releaseRefresh: (pane?: number) => {
      // With a pane, only what that pane asked for goes on; the rest stays held.
      if (pane === undefined) { Reflect.set(window, 'holdRefresh', false); Reflect.set(window, 'holdCommand', null); }
      for (const call of held.splice(0)) if (pane === undefined || call.pane === pane) call.go(); else held.push(call);
    } });
    bridge.invoke = async (command: string, args: { identity?: unknown }) => {
      calls.push({ command, args: structuredClone(args) });
      if ((command === 'start_listing' && Reflect.get(window, 'holdRefresh')) || command === Reflect.get(window, 'holdCommand')) await new Promise<void>(go => held.push({ pane: (args.identity as { pane?: number } | undefined)?.pane, go }));
      if (command === 'activate_entry') {
        const fault = Reflect.get(window, 'activateFault');
        if (fault) throw { code: fault };
        return { identity: args.identity, kind: 'file', path: null };
      }
      if (command === 'capture_transfer') {
        const cut = await previous(command, args);
        Reflect.set(window, 'cutTokens', [...Reflect.get(window, 'cutTokens') ?? [], cut.token]);
        return cut;
      }
      // `listingEntries`, once set, replaces the folder contents for every later reply.
      const entries = Reflect.get(window, 'listingEntries') as { id: string; name: string }[] | undefined;
      if (entries && command === 'locate_entry') {
        const index = entries.findIndex(entry => entry.id === (args as { entryId?: string }).entryId);
        return { identity: args.identity, revision: 0, index: index < 0 ? null : index };
      }
      const value = await previous(command, args);
      if (entries && ['start_listing', 'read_listing', 'set_listing_view'].includes(command)) {
        const offset = value.batch.offset as number;
        value.batch.entries = entries.slice(offset, offset + 64).map(entry => ({ ...entry, kind: 'file', sizeBytes: 12, modifiedAtMs: 0 }));
        value.batch.total = entries.length;
      }
      // With `partialListing` set, a folder's first reply holds two entries and says that more are read.
      if (command === 'start_listing' && Reflect.get(window, 'partialListing')) Object.assign(value.batch, { entries: value.batch.entries.slice(0, 2), total: 2, complete: false });
      return value;
    };
  });
  return { pane, list };
}
export const callsOf = (page: Page, command: string) => page.evaluate(name => (Reflect.get(window, 'heldCalls') as HeldCall[]).filter(call => call.command === name).map(call => call.args.entryId ?? null), command);
export async function startHeldRefresh(page: Page, pane: Locator, list: Locator) {
  await page.evaluate(() => Reflect.set(window, 'holdRefresh', true));
  await pane.getByRole('button', { name: '새로 고침', exact: true }).click();
  await expect(list).toHaveAttribute('aria-busy', 'true');
}
export const release = (page: Page, pane?: number) => page.evaluate(index => Reflect.get(window, 'releaseRefresh')(index), pane);
// Releases the held refresh with these entries as the new folder contents.
export const releaseWith = (page: Page, entries: readonly (readonly [string, string])[]) => page.evaluate(list => {
  Reflect.set(window, 'listingEntries', list.map(([id, name]) => ({ id, name })));
  Reflect.get(window, 'releaseRefresh')();
}, entries);
// Operation calls other than the background state polls and reading the Windows clipboard's number.
export const operationCalls = (page: Page) => page.evaluate(() => (Reflect.get(window, 'p4Calls') as { command: string }[]).map(call => call.command)
  .filter(command => !['get_operation_state', 'list_copy_jobs', 'clipboard_sequence'].includes(command)));
export const UNCOPIED = '앞의 복사나 잘라내기가 끝나지 않았거나 다른 것으로 바뀌어 붙여넣지 않았습니다. 다시 시도하세요.';
export const CHANGED = '목록이나 선택이 바뀌어 요청한 작업을 실행하지 않았습니다. 다시 시도하세요.';
export const UNSETTLED = '목록 읽기가 끝나지 않아 요청한 작업을 실행하지 않았습니다. 잠시 후 다시 시도하세요.';
