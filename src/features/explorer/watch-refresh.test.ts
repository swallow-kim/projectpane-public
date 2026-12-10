import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { bindWatchRefresh, watchablePath, WATCH_POLL_MS, WATCH_BUSY_REFRESH_MS, WATCH_QUIET_MS, WATCH_SAFETY_MS, WATCH_SYNC_BUSY_MS, type WatchPane, type WatchTarget } from './watch-refresh';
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

// Push mode: the service polls and sends an event; the binding asks only when told.
function pushFixture(poll: (paths: readonly string[]) => Promise<number | WatchUpdate | null>, busyRefreshMs?: number) {
  let target: WatchTarget | null = { key: 'a', path: 'C:\\a', ready: true };
  const refreshFiles = vi.fn<NonNullable<WatchPane['refreshFiles']>>();
  const failed = vi.fn();
  const watchStatus = vi.fn();
  const unlisten = vi.fn();
  const handlers = new Map<string, () => void>();
  const listen = vi.fn(async (event: string, handler: () => void) => { handlers.set(event, handler); return unlisten; });
  const asked = vi.fn(async (paths: readonly string[]) => { const result = await poll(paths); return typeof result === 'number' ? { changed: result, unavailable: 0 } : result; });
  const binding = bindWatchRefresh(() => [{ watchTarget: () => target, refreshFiles, watchStatus }], () => true, () => true, asked, failed, { mode: 'push', listen, busyRefreshMs });
  return { binding, asked, refreshFiles, failed, watchStatus, unlisten, listen,
    emit: () => handlers.get('projectpane-watch')?.(), target: (value: WatchTarget | null) => { target = value; } };
}
const settle = () => vi.advanceTimersByTimeAsync(0);

it('push mode asks for the target once and not again for ten seconds without an event', async () => {
  const f = pushFixture(async () => 0); await settle();
  expect(f.listen).toHaveBeenCalledWith('projectpane-watch', expect.any(Function));
  expect(f.asked).toHaveBeenCalledTimes(1); expect(f.asked).toHaveBeenLastCalledWith(['C:\\a']);
  await vi.advanceTimersByTimeAsync(10_000);
  expect(f.asked).toHaveBeenCalledTimes(1); f.binding.dispose();
});

it('push mode asks once per event', async () => {
  const f = pushFixture(async () => 0); await settle();
  f.emit(); await settle();
  expect(f.asked).toHaveBeenCalledTimes(2);
  await vi.advanceTimersByTimeAsync(10_000);
  expect(f.asked).toHaveBeenCalledTimes(2); f.binding.dispose();
});

it('push mode asks again after the thirty-second safety net', async () => {
  const f = pushFixture(async () => 0); await settle();
  await vi.advanceTimersByTimeAsync(WATCH_SAFETY_MS - 1); expect(f.asked).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(1); expect(f.asked).toHaveBeenCalledTimes(2);
  f.binding.dispose();
});

it('push mode reads a changed pane once after half a second without another change', async () => {
  const poll = vi.fn().mockResolvedValueOnce(0).mockResolvedValueOnce(1).mockResolvedValue(0);
  const f = pushFixture(poll); await settle();
  f.emit(); await settle();
  expect(f.watchStatus).toHaveBeenLastCalledWith('a', false, true);
  await vi.advanceTimersByTimeAsync(WATCH_QUIET_MS - 1); expect(f.refreshFiles).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1);
  expect(f.refreshFiles).toHaveBeenCalledTimes(1); expect(f.watchStatus).toHaveBeenLastCalledWith('a', false, false);
  await vi.advanceTimersByTimeAsync(5000);
  expect(f.refreshFiles).toHaveBeenCalledTimes(1); expect(f.asked).toHaveBeenCalledTimes(2); f.binding.dispose();
});

it('push mode keeps a pane that keeps changing to one read every three seconds', async () => {
  const f = pushFixture(vi.fn().mockResolvedValueOnce(0).mockResolvedValue(1)); await settle();
  for (let elapsed = 0; elapsed < 8000; elapsed += 400) { f.emit(); await vi.advanceTimersByTimeAsync(400); }
  expect(f.refreshFiles.mock.calls.length).toBeGreaterThanOrEqual(2);
  expect(f.refreshFiles.mock.calls.length).toBeLessThanOrEqual(3); f.binding.dispose();
});

it('push mode asks at once for a new target and reads it without a change notice', async () => {
  const poll = vi.fn().mockResolvedValueOnce(0).mockResolvedValueOnce(1).mockResolvedValue(0);
  const f = pushFixture(poll); await settle();
  f.target({ key: 'b', path: 'C:\\b', ready: true }); f.binding.check(); await settle();
  expect(f.asked).toHaveBeenCalledTimes(2); expect(f.asked).toHaveBeenLastCalledWith(['C:\\b']);
  expect(f.refreshFiles).toHaveBeenCalledTimes(1);
  expect(dirtyReports(f.watchStatus)).toBe(0);
  await vi.advanceTimersByTimeAsync(5000); expect(f.asked).toHaveBeenCalledTimes(2); f.binding.dispose();
});

it('push mode does not ask when a check finds the same targets', async () => {
  const f = pushFixture(async () => 0); await settle();
  f.binding.check(); f.binding.check(); await settle();
  expect(f.asked).toHaveBeenCalledTimes(1); f.binding.dispose();
});

it('push mode expedite and reload do not ask the service', async () => {
  const f = pushFixture(async () => 0); await settle();
  f.binding.expedite(); f.binding.reloaded(0); await vi.advanceTimersByTimeAsync(10_000);
  expect(f.asked).toHaveBeenCalledTimes(1); f.binding.dispose();
});

it('push mode reads a pane changed right after expedite on its event, without a notice or an extra ask', async () => {
  const poll = vi.fn().mockResolvedValueOnce(0).mockResolvedValueOnce(1).mockResolvedValue(0);
  const f = pushFixture(poll); await settle();
  f.binding.expedite(); await settle();
  expect(f.asked).toHaveBeenCalledTimes(1);
  f.emit(); await settle();
  expect(f.asked).toHaveBeenCalledTimes(2);
  expect(f.refreshFiles).toHaveBeenCalledTimes(1);
  expect(f.watchStatus).toHaveBeenLastCalledWith('a', false, false);
  expect(dirtyReports(f.watchStatus)).toBe(0);
  await vi.advanceTimersByTimeAsync(5000);
  expect(f.refreshFiles).toHaveBeenCalledTimes(1); expect(f.asked).toHaveBeenCalledTimes(2); f.binding.dispose();
});

it('push mode expedite reads a pane already marked at once without asking', async () => {
  const poll = vi.fn().mockResolvedValueOnce(0).mockResolvedValueOnce(1).mockResolvedValue(0);
  const f = pushFixture(poll); await settle();
  f.emit(); await settle();
  expect(f.watchStatus).toHaveBeenLastCalledWith('a', false, true); expect(f.refreshFiles).not.toHaveBeenCalled();
  f.binding.expedite();
  expect(f.refreshFiles).toHaveBeenCalledTimes(1); expect(f.watchStatus).toHaveBeenLastCalledWith('a', false, false);
  await vi.advanceTimersByTimeAsync(5000);
  expect(f.refreshFiles).toHaveBeenCalledTimes(1); expect(f.asked).toHaveBeenCalledTimes(2); f.binding.dispose();
});

it('push mode stops listening and asking after a failure', async () => {
  const poll = vi.fn().mockResolvedValueOnce(0).mockRejectedValue(new Error('worker exited'));
  const f = pushFixture(poll); await settle();
  f.emit(); await settle();
  expect(f.failed).toHaveBeenCalledOnce(); expect(f.unlisten).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(0);
  f.emit(); f.binding.expedite(); await vi.advanceTimersByTimeAsync(WATCH_SAFETY_MS);
  expect(f.asked).toHaveBeenCalledTimes(2); f.binding.dispose();
});

it('push mode stops listening when disposed', async () => {
  const f = pushFixture(async () => 0); await settle();
  f.binding.dispose(); expect(f.unlisten).toHaveBeenCalledOnce(); expect(vi.getTimerCount()).toBe(0);
});

it('push mode asks again later when the service is busy', async () => {
  const poll = vi.fn().mockResolvedValueOnce(null).mockResolvedValue(1);
  const f = pushFixture(poll); await settle();
  expect(f.asked).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(WATCH_POLL_MS);
  expect(f.asked).toHaveBeenCalledTimes(2); expect(f.refreshFiles).toHaveBeenCalledTimes(1);
  expect(dirtyReports(f.watchStatus)).toBe(0); f.binding.dispose();
});

// A change event every 200 ms for 3.4 seconds keeps the pane from ever going quiet.
async function busyRun(busyRefreshMs?: number) {
  const f = pushFixture(vi.fn().mockResolvedValueOnce(0).mockResolvedValue(1), busyRefreshMs); await settle();
  const times: number[] = []; const start = Date.now();
  f.refreshFiles.mockImplementation(() => { times.push(Date.now() - start); });
  for (let elapsed = 0; elapsed < 3400; elapsed += 200) { f.emit(); await vi.advanceTimersByTimeAsync(200); }
  f.binding.dispose();
  return times;
}

it('a busy pane is refreshed every second when busyRefreshMs is 1000', async () => {
  expect(WATCH_SYNC_BUSY_MS).toBe(1000);
  const times = await busyRun(WATCH_SYNC_BUSY_MS);
  expect(times.length).toBe(3);
  times.slice(1).forEach((time, index) => expect(Math.abs(time - times[index] - 1000)).toBeLessThanOrEqual(50));
});

it('without busyRefreshMs a busy pane still waits 3000 ms', async () => {
  const times = await busyRun();
  expect(times.length).toBe(1);
  expect(times[0]).toBeGreaterThanOrEqual(2950);
});

it('the default timing is unchanged: a burst is read at 3000 ms and then again 3000 ms after the next mark', async () => {
  const f = pushFixture(vi.fn().mockResolvedValueOnce(0).mockResolvedValue(1)); await settle();
  const times: number[] = []; const start = Date.now();
  f.refreshFiles.mockImplementation(() => { times.push(Date.now() - start); });
  for (let elapsed = 0; elapsed < 6800; elapsed += 200) { f.emit(); await vi.advanceTimersByTimeAsync(200); }
  f.binding.dispose();
  expect(times).toEqual([3000, 6200]);
});

// A pane whose read answers busy is tried again later without a new change bit.
async function busyRetry(answers: unknown[], busyRefreshMs?: number) {
  const queue = [...answers];
  const poll = vi.fn().mockResolvedValueOnce(0).mockResolvedValueOnce(1).mockResolvedValue(0);
  const f = pushFixture(poll, busyRefreshMs);
  const times: number[] = []; const start = Date.now();
  f.refreshFiles.mockImplementation(() => { times.push(Date.now() - start); return queue.shift() as never; });
  await settle(); f.emit(); await settle();
  return { f, times };
}

it('a read that finds the pane busy is retried on a later tick without a new change bit', async () => {
  const { f, times } = await busyRetry(['busy', 'busy', 'applied'], WATCH_SYNC_BUSY_MS);
  await vi.advanceTimersByTimeAsync(5000);
  expect(times).toEqual([500, 1500, 2500]);
  expect(f.watchStatus).toHaveBeenCalledWith('a', false, true);
  expect(f.asked).toHaveBeenCalledTimes(2); f.binding.dispose();
});

it('a busy retry is never made more often than the busy interval', async () => {
  const { f, times } = await busyRetry(['busy', 'busy', 'busy', 'busy', 'busy', 'busy']);
  await vi.advanceTimersByTimeAsync(9000);
  times.slice(1).forEach((time, index) => expect(time - times[index]).toBeGreaterThanOrEqual(WATCH_BUSY_REFRESH_MS));
  expect(times.length).toBeGreaterThanOrEqual(3); f.binding.dispose();
});

it('a busy retry is dropped when the pane moves to another folder', async () => {
  const { f, times } = await busyRetry(['busy'], WATCH_SYNC_BUSY_MS);
  await vi.advanceTimersByTimeAsync(WATCH_QUIET_MS);
  f.target({ key: 'b', path: 'C:\b', ready: true }); f.binding.check(); await settle();
  await vi.advanceTimersByTimeAsync(5000);
  expect(times.length).toBe(1); // only the first read: no retry for the folder left behind
  f.binding.dispose();
});

it('a busy answer that arrives after the user reloaded the pane does not re-arm a read', async () => {
  let answer: (value: 'busy') => void = () => {};
  const { f, times } = await busyRetry([new Promise(resolve => { answer = resolve; })], WATCH_SYNC_BUSY_MS);
  await vi.advanceTimersByTimeAsync(WATCH_QUIET_MS);
  f.binding.reloaded(0); answer('busy'); await settle();
  await vi.advanceTimersByTimeAsync(5000);
  expect(times).toEqual([500]); f.binding.dispose();
});

it('a pane keeps the default busy interval after a full read until a read is applied item by item', async () => {
  const f = pushFixture(vi.fn().mockResolvedValueOnce(0).mockResolvedValue(1), WATCH_SYNC_BUSY_MS);
  const answers = ['full', 'applied', 'applied', 'applied'];
  const times: number[] = []; const start = Date.now();
  f.refreshFiles.mockImplementation(() => { times.push(Date.now() - start); return answers.shift() as never; });
  await settle();
  for (let elapsed = 0; elapsed < 6000; elapsed += 200) { f.emit(); await vi.advanceTimersByTimeAsync(200); }
  f.binding.dispose();
  // The first read comes after a second; its full answer holds the next read to three seconds, then the one-second pace returns.
  expect(times[0]).toBe(1000);
  expect(times[1] - times[0]).toBeGreaterThanOrEqual(3000);
  expect(times[2] - times[1]).toBeLessThan(1500);
});

// A read the binding did not start (the pane or an operation began it) answers busy.
it('a busy answer to a read the binding did not start is retried without a new change bit and keeps the notice', async () => {
  const { f, times } = await busyRetry(['applied', 'applied']); // the first read, then the retry
  await vi.advanceTimersByTimeAsync(WATCH_QUIET_MS);
  f.watchStatus.mockClear(); f.binding.track(0, 'busy');
  expect(f.watchStatus).toHaveBeenCalledWith('a', false, true);
  await vi.advanceTimersByTimeAsync(WATCH_BUSY_REFRESH_MS - 1); expect(times.length).toBe(1);
  await vi.advanceTimersByTimeAsync(1); expect(times.length).toBe(2);
  expect(f.asked).toHaveBeenCalledTimes(2); f.binding.dispose();
});

it('a busy answer from an outside read is dropped when the folder changes', async () => {
  const { f, times } = await busyRetry(['applied']);
  await vi.advanceTimersByTimeAsync(WATCH_QUIET_MS);
  f.binding.track(0, new Promise(resolve => setTimeout(() => resolve('busy'), 100)));
  f.target({ key: 'b', path: 'C:\b', ready: true }); f.binding.check();
  await vi.advanceTimersByTimeAsync(6000);
  expect(times.length).toBe(1); f.binding.dispose();
});

it('a busy answer that arrives after watching was disabled neither re-arms nor marks the pane', async () => {
  let enabled = true;
  const refreshFiles = vi.fn<NonNullable<WatchPane['refreshFiles']>>(); const watchStatus = vi.fn();
  const binding = bindWatchRefresh(() => [{ watchTarget: () => ({ key: 'a', path: 'C:\a', ready: true }), refreshFiles, watchStatus }], () => enabled, () => true,
    async () => ({ changed: 0, unavailable: 0 }), vi.fn(), { mode: 'push', listen: async () => () => {} });
  await settle(); watchStatus.mockClear();
  binding.track(0, new Promise(resolve => setTimeout(() => resolve('busy'), 100)));
  enabled = false; await vi.advanceTimersByTimeAsync(6000);
  expect(refreshFiles).not.toHaveBeenCalled(); expect(watchStatus).not.toHaveBeenCalledWith('a', false, true); binding.dispose();
});

// Two panes in push mode: pane 0 shows the folder an operation of the app changes, pane 1 another folder.
function ownFixture(own: (path: string) => boolean) {
  const targets: WatchTarget[] = [{ key: 'a', path: 'C:\\a', ready: true }, { key: 'b', path: 'C:\\b', ready: true }];
  const panes = targets.map(target => ({ watchTarget: () => target, refreshFiles: vi.fn(), watchStatus: vi.fn() }));
  const handlers = new Map<string, () => void>();
  let changed = 0;
  const binding = bindWatchRefresh(() => panes, () => true, () => true, async () => { const mask = changed; changed = 0; return { changed: mask, unavailable: 0 }; },
    vi.fn(), { mode: 'push', listen: async (event, handler) => { handlers.set(event, handler); return () => {}; }, own });
  return { binding, panes, change: (mask: number) => { changed = mask; handlers.get('projectpane-watch')?.(); } };
}

it("an own operation's change is read as usual without a change notice, while another folder's change still shows one", async () => {
  const owned = new Set(['C:\\a']);
  const f = ownFixture(path => owned.has(path)); await settle();
  // Both folders change at the same moment: pane 0 by the app's copy, pane 1 by another program.
  f.change(0b11); await settle();
  expect(dirtyReports(f.panes[0]!.watchStatus)).toBe(0);
  expect(f.panes[1]!.watchStatus).toHaveBeenLastCalledWith('b', false, true);
  // Both are still read once the change is quiet, so the list shows whatever else changed there.
  await vi.advanceTimersByTimeAsync(WATCH_QUIET_MS);
  expect(f.panes[0]!.refreshFiles).toHaveBeenCalledTimes(1);
  expect(f.panes[1]!.refreshFiles).toHaveBeenCalledTimes(1);
  // Once the operation is no longer the app's own, a change in its folder shows the notice again.
  owned.clear();
  f.change(0b01); await settle();
  expect(f.panes[0]!.watchStatus).toHaveBeenLastCalledWith('a', false, true);
  f.binding.dispose();
});

it("an own operation's change found busy is retried without a change notice", async () => {
  const f = ownFixture(path => path === 'C:\\a'); await settle();
  f.panes[0]!.refreshFiles.mockReturnValue('busy');
  f.change(0b01); await vi.advanceTimersByTimeAsync(WATCH_QUIET_MS);
  expect(f.panes[0]!.refreshFiles).toHaveBeenCalledTimes(1);
  expect(dirtyReports(f.panes[0]!.watchStatus)).toBe(0);
  f.binding.dispose();
});
