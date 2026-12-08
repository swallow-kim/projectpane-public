import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { bindWatchRefresh, watchablePath, WATCH_POLL_MS, WATCH_BUSY_REFRESH_MS, type WatchTarget } from './watch-refresh';
import type { WatchUpdate } from '../../shared/watch-contracts';

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());
const tick = () => vi.advanceTimersByTimeAsync(WATCH_POLL_MS);
function fixture(poll: (paths: readonly string[]) => Promise<number | WatchUpdate>) {
  let target: WatchTarget | null = { key: 'a', path: 'C:\\a', ready: true };
  let ready = true;
  let enabled = true;
  const refreshFiles = vi.fn();
  const failed = vi.fn();
  const watchStatus = vi.fn();
  const binding = bindWatchRefresh(() => [{ watchTarget: () => target, refreshFiles, watchStatus }], () => enabled, () => ready,
    async paths => { const result = await poll(paths); return typeof result === 'number' ? { changed: result, unavailable: 0 } : result; }, failed);
  return { binding, refreshFiles, failed, watchStatus, busy: () => { ready = false; }, resume: () => { ready = true; },
    target: (value: WatchTarget | null) => { target = value; }, disable: () => { enabled = false; } };
}

it('defers a burst while busy then refreshes once', async () => {
  const poll = vi.fn().mockResolvedValueOnce(0).mockResolvedValue(1);
  const f = fixture(poll); await tick(); f.busy();
  await tick(); await tick(); expect(f.refreshFiles).not.toHaveBeenCalled();
  poll.mockResolvedValue(0); f.resume(); await tick();
  expect(f.refreshFiles).toHaveBeenCalledTimes(1); f.binding.dispose();
});

it('discards a delayed response after the tab changes without overlapping requests', async () => {
  let finish: ((mask: number) => void) | undefined;
  const poll = vi.fn(() => new Promise<number>(resolve => { finish = resolve; }));
  const f = fixture(poll); await tick(); await tick();
  expect(poll).toHaveBeenCalledTimes(1);
  f.target({ key: 'b', path: 'C:\\b', ready: true }); finish?.(1); await Promise.resolve();
  expect(f.refreshFiles).not.toHaveBeenCalled(); f.binding.dispose();
});

it('keeps invalidations until the listing finishes and clears subscriptions when disabled', async () => {
  const poll = vi.fn().mockResolvedValue(1); const f = fixture(poll);
  f.target({ key: 'a', path: 'C:\\a', ready: false }); await tick();
  poll.mockResolvedValue(0); f.target({ key: 'a', path: 'C:\\a', ready: true }); await tick();
  expect(f.refreshFiles).toHaveBeenCalledTimes(1);
  f.disable(); await tick(); expect(poll).toHaveBeenLastCalledWith([]); f.binding.dispose();
});

it('stops after failure or disposal instead of restarting', async () => {
  const poll = vi.fn().mockRejectedValue(new Error('worker exited')); const f = fixture(poll);
  await tick(); await tick(); expect(poll).toHaveBeenCalledTimes(1); expect(f.failed).toHaveBeenCalledOnce();
  f.binding.dispose(); expect(vi.getTimerCount()).toBe(0);
});

it('never applies an outstanding result after disposal', async () => {
  let finish: ((mask: number) => void) | undefined;
  const f = fixture(() => new Promise(resolve => { finish = resolve; }));
  await tick(); f.binding.dispose(); finish?.(1); await Promise.resolve();
  expect(f.refreshFiles).not.toHaveBeenCalled(); expect(vi.getTimerCount()).toBe(0);
});

it('admits bounded drive paths and excludes unsupported network or ambiguous paths', () => {
  for (const path of ['C:\\', 'D:\\한글\\folder']) expect(watchablePath(path)).toBe(true);
  for (const path of ['\\\\server\\share', 'C:\\a\\', 'C:\\a\\..', 'C:/a', 'C:\\a:stream', 'C:\\a\0', 'C:\\' + 'a'.repeat(32768)]) expect(watchablePath(path)).toBe(false);
});

it('discards stale failure status after a tab changes', async () => {
  let finish: ((update: WatchUpdate) => void) | undefined;
  const f = fixture(() => new Promise<WatchUpdate>(resolve => { finish = resolve; }));
  await tick(); f.target({ key: 'b', path: 'C:\\b', ready: true });
  finish?.({ changed: 0, unavailable: 1 }); await Promise.resolve(); await Promise.resolve();
  expect(f.watchStatus).not.toHaveBeenCalled(); expect(f.failed).not.toHaveBeenCalled(); f.binding.dispose();
});

it('keeps a healthy pane refreshing while another subscription is unavailable', async () => {
  const healthy = vi.fn(), unavailable = vi.fn(), failed = vi.fn(), changed = [1, 0];
  const binding = bindWatchRefresh(() => [
    { watchTarget: () => ({ key: 'a', path: 'C:\\a', ready: true }), refreshFiles: healthy },
    { watchTarget: () => ({ key: 'b', path: 'C:\\b', ready: true }), watchStatus: unavailable },
  ], () => true, () => true, async () => ({ changed: changed.shift() ?? 0, unavailable: 2 }), failed);
  await tick(); await tick();
  expect(healthy).toHaveBeenCalledTimes(1); expect(unavailable).toHaveBeenLastCalledWith('b', true);
  expect(failed).not.toHaveBeenCalled(); binding.dispose();
});

it('a single change refreshes after one quiet poll', async () => {
  const poll = vi.fn().mockResolvedValueOnce(0).mockResolvedValue(1); const f = fixture(poll);
  await tick(); await tick(); expect(f.refreshFiles).not.toHaveBeenCalled();
  poll.mockResolvedValue(0); await tick();
  expect(f.refreshFiles).toHaveBeenCalledTimes(1); f.binding.dispose();
});

it('continuous changes refresh at most every three seconds', async () => {
  const f = fixture(vi.fn().mockResolvedValueOnce(0).mockResolvedValue(1));
  await tick(); await vi.advanceTimersByTimeAsync(8000);
  expect(f.refreshFiles.mock.calls.length).toBeGreaterThanOrEqual(2);
  expect(f.refreshFiles.mock.calls.length).toBeLessThanOrEqual(3);
  expect(WATCH_BUSY_REFRESH_MS).toBe(3000); f.binding.dispose();
});

it('expedite refreshes on the first changed poll', async () => {
  const f = fixture(vi.fn().mockResolvedValueOnce(0).mockResolvedValue(1));
  await tick(); f.binding.expedite(); await tick();
  expect(f.refreshFiles).toHaveBeenCalledTimes(1); f.binding.dispose();
});

it('expedite polls again sooner than the regular interval', async () => {
  const poll = vi.fn().mockResolvedValue(0); const f = fixture(poll);
  await tick(); expect(poll).toHaveBeenCalledTimes(1);
  f.binding.expedite(); await vi.advanceTimersByTimeAsync(450);
  expect(poll).toHaveBeenCalledTimes(2); f.binding.dispose();
});

it('dirty state is reported while waiting and cleared after the read', async () => {
  const poll = vi.fn().mockResolvedValueOnce(0).mockResolvedValue(1); const f = fixture(poll);
  await tick(); await tick(); expect(f.watchStatus).toHaveBeenLastCalledWith('a', false, true);
  poll.mockResolvedValue(0); await tick();
  expect(f.watchStatus).toHaveBeenLastCalledWith('a', false, false);
  expect(f.refreshFiles).toHaveBeenCalledTimes(1); f.binding.dispose();
});

const dirtyReports = (watchStatus: ReturnType<typeof vi.fn>) => watchStatus.mock.calls.filter(call => call[2] === true).length;

it('the first bit of a newly watched folder reads it in the same poll without a change notice', async () => {
  const poll = vi.fn().mockResolvedValueOnce(1).mockResolvedValue(0); const f = fixture(poll);
  await tick();
  expect(f.refreshFiles).toHaveBeenCalledTimes(1);
  expect(f.watchStatus).toHaveBeenLastCalledWith('a', false, false);
  await tick(); await vi.advanceTimersByTimeAsync(WATCH_BUSY_REFRESH_MS);
  expect(f.refreshFiles).toHaveBeenCalledTimes(1);
  expect(dirtyReports(f.watchStatus)).toBe(0); f.binding.dispose();
});

it('the first bit of a folder that is not ready waits for it without a change notice', async () => {
  const poll = vi.fn().mockResolvedValueOnce(1).mockResolvedValue(0); const f = fixture(poll);
  f.target({ key: 'a', path: 'C:\\a', ready: false });
  await tick(); await tick(); await vi.advanceTimersByTimeAsync(WATCH_BUSY_REFRESH_MS);
  expect(f.refreshFiles).not.toHaveBeenCalled();
  f.target({ key: 'a', path: 'C:\\a', ready: true }); await tick();
  expect(f.refreshFiles).toHaveBeenCalledTimes(1);
  await tick(); expect(f.refreshFiles).toHaveBeenCalledTimes(1);
  expect(dirtyReports(f.watchStatus)).toBe(0); f.binding.dispose();
});

it('a later bit for the same folder shows the notice and waits for a quiet poll', async () => {
  const poll = vi.fn().mockResolvedValueOnce(1).mockResolvedValueOnce(1).mockResolvedValue(0); const f = fixture(poll);
  await tick(); expect(f.refreshFiles).toHaveBeenCalledTimes(1);
  await tick();
  expect(f.watchStatus).toHaveBeenLastCalledWith('a', false, true);
  expect(f.refreshFiles).toHaveBeenCalledTimes(1);
  await tick();
  expect(f.watchStatus).toHaveBeenLastCalledWith('a', false, false);
  expect(f.refreshFiles).toHaveBeenCalledTimes(2); f.binding.dispose();
});

it('a folder opened in the slot after another gets its own first bit', async () => {
  const poll = vi.fn().mockResolvedValueOnce(1).mockResolvedValueOnce(0).mockResolvedValueOnce(1).mockResolvedValueOnce(0).mockResolvedValueOnce(1).mockResolvedValue(0);
  const f = fixture(poll);
  await tick(); await tick(); expect(f.refreshFiles).toHaveBeenCalledTimes(1);
  f.target({ key: 'b', path: 'C:\\b', ready: true }); await tick();
  expect(f.refreshFiles).toHaveBeenCalledTimes(2);
  await tick();
  f.target({ key: 'a', path: 'C:\\a', ready: true }); await tick();
  expect(f.refreshFiles).toHaveBeenCalledTimes(3);
  expect(dirtyReports(f.watchStatus)).toBe(0); f.binding.dispose();
});

it('a folder that left the watch and returns gets a new first bit', async () => {
  const poll = vi.fn().mockResolvedValueOnce(0).mockResolvedValueOnce(0).mockResolvedValueOnce(1).mockResolvedValue(0);
  const f = fixture(poll);
  await tick(); f.target(null); await tick();
  f.target({ key: 'a', path: 'C:\\a', ready: true }); await tick();
  expect(f.refreshFiles).toHaveBeenCalledTimes(1);
  expect(dirtyReports(f.watchStatus)).toBe(0); f.binding.dispose();
});

it('a reload of the pane drops its pending read and clears the notice', async () => {
  const poll = vi.fn().mockResolvedValueOnce(0).mockResolvedValueOnce(1).mockResolvedValue(0); const f = fixture(poll);
  await tick(); await tick();
  expect(f.watchStatus).toHaveBeenLastCalledWith('a', false, true);
  f.binding.reloaded(0);
  expect(f.watchStatus).toHaveBeenLastCalledWith('a', false, false);
  await tick(); await vi.advanceTimersByTimeAsync(WATCH_BUSY_REFRESH_MS);
  expect(f.refreshFiles).not.toHaveBeenCalled();
  expect(f.watchStatus).toHaveBeenLastCalledWith('a', false, false); f.binding.dispose();
});

it('a reload drops a first-bit read that waits for the pane', async () => {
  const poll = vi.fn().mockResolvedValueOnce(1).mockResolvedValue(0); const f = fixture(poll);
  f.target({ key: 'a', path: 'C:\\a', ready: false }); await tick();
  f.binding.reloaded(0);
  f.target({ key: 'a', path: 'C:\\a', ready: true }); await tick(); await tick();
  expect(f.refreshFiles).not.toHaveBeenCalled();
  expect(dirtyReports(f.watchStatus)).toBe(0); f.binding.dispose();
});
