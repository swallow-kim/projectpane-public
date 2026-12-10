import type { WatchUpdate } from '../../shared/watch-contracts';
import { PUSH_SAFETY_MS, WATCH_EVENT, type PushListen } from '../../shared/push-events';
export type WatchTarget = { readonly key: string; readonly path: string; readonly ready: boolean };
/** What a pane's read did: 'busy' = it could not start now; 'full' = a whole re-read; the others applied the changes item by item. */
export type WatchReadResult = 'applied' | 'unchanged' | 'full' | 'busy';
export type WatchPane = { readonly watchTarget?: () => WatchTarget | null;
  /** Reads the changed folder. A result is optional: a read that returns nothing counts as started. */
  readonly refreshFiles?: () => void | WatchReadResult | Promise<WatchReadResult | void>;
  readonly watchStatus?: (key: string, unavailable: boolean, dirty?: boolean) => void };
export const WATCH_POLL_MS = 500;
export const WATCH_BUSY_REFRESH_MS = 3000;
/** Busy interval for panes whose changes are applied item by item (the incremental watch setting). */
export const WATCH_SYNC_BUSY_MS = 1000;
export const WATCH_EXPEDITE_MS = 1500;
const EXPEDITED_POLL_MS = 450;
/** Push mode: a changed pane is read once no change came for this long. */
export const WATCH_QUIET_MS = 500;
/** Push mode: the service is asked this often without an event. */
export const WATCH_SAFETY_MS = PUSH_SAFETY_MS;
export type WatchRefreshOptions = { readonly mode: 'poll' | 'push'; readonly listen?: PushListen;
  /** A changed pane is read at least this often while it keeps changing; WATCH_BUSY_REFRESH_MS when absent. */
  readonly busyRefreshMs?: number;
  /** Whether a change in this folder now is the app's own (an operation of the app changes it): the pane is read
   * as usual, but shows no change notice. */
  readonly own?: (path: string) => boolean };

// One request and at most four pending invalidations; no event/filename queue.
// A change bit only marks a pane as changed. The pane is read after one quiet poll,
// or once WATCH_BUSY_REFRESH_MS has passed since the later of its last read and the mark.
// With `busyRefreshMs` (the item-by-item setting) a pane that keeps changing is read every
// `busyRefreshMs` (a change right after a read continues that burst), except a pane whose last read
// was a full one, which keeps WATCH_BUSY_REFRESH_MS until a read of it is applied item by item.
// A read that answers 'busy' re-arms the pane: it is tried again one busy interval later without a new
// change bit, dropped when the pane's folder changes or the user reloads it.
// The first bit for a folder a slot had not reported is the service's admission bit
// (it closes the gap between the listing and the subscription): that pane is read as
// soon as it is ready, and no change is reported for it.
// Push mode asks only when the targets change (`check()`), when the service sends WATCH_EVENT
// (it polls and keeps the bits until asked) and every WATCH_SAFETY_MS. A changed pane is read
// once no change came for WATCH_QUIET_MS; that is checked on a timer only while a pane waits.
// Within WATCH_EXPEDITE_MS of `expedite()` (the user's own operation) a changed pane is read at once.
export function bindWatchRefresh(
  panes: () => readonly (WatchPane | null)[],
  enabled: () => boolean,
  ready: () => boolean,
  poll: (paths: readonly string[]) => Promise<WatchUpdate | null>,
  failed: () => void,
  options?: WatchRefreshOptions,
) {
  const listen = options?.mode === 'push' ? options.listen : undefined;
  const push = listen !== undefined;
  const custom = options?.busyRefreshMs !== undefined;
  const busyMs = options?.busyRefreshMs ?? WATCH_BUSY_REFRESH_MS;
  const own = options?.own ?? (() => false);
  let disposed = false;
  // Push mode: a failure ends the binding.
  let halted = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let safety: ReturnType<typeof setTimeout> | undefined;
  let unlisten: (() => void) | undefined;
  // `retry`: re-armed because the read found the pane busy; it waits one busy interval, with no quiet shortcut.
  const pending = new Map<number, { readonly key: string; readonly markedAt: number; changedAt: number; readonly admission: boolean; readonly retry?: boolean }>();
  // Per pane index, the folder key whose last read was a full one: that pane keeps the default busy interval
  // until a read of it is applied item by item. Only used with a custom busyRefreshMs.
  const slow = new Map<number, string>();
  // Bumped when the user reloads a pane, so a busy answer still on its way does not re-arm a read.
  const epoch = new Map<number, number>();
  const intervalFor = (index: number, key: string) => custom && slow.get(index) !== key ? busyMs : WATCH_BUSY_REFRESH_MS;
  // Per pane index, the key its last report was for.
  const reported = new Map<number, string>();
  const lastRead = new Map<number, number>();
  let expediteUntil = 0;
  let lastPollAt = 0;
  let running = false;
  // Push mode: the targets the service last answered for, and an event that came during a request.
  let answered: string | null = null;
  let again = false;
  const capture = () => panes().slice(0, 4).map(pane => enabled() ? pane?.watchTarget?.() ?? null : null);
  const signature = (targets: readonly (WatchTarget | null)[]) => JSON.stringify(targets.map(target => target && [target.key, target.path]));
  // Reads each waiting pane that may be read now. `bits` are the panes this poll marked.
  const settle = (current: readonly (WatchTarget | null)[], now: number, update: boolean, bits: ReadonlySet<number>) => {
    for (const [index, entry] of pending) {
      const target = current[index];
      if (!target || target.key !== entry.key) { pending.delete(index); continue; }
      if (!ready() || !target.ready) continue;
      const retry = entry.retry === true;
      const quiet = !retry && (push ? now - entry.changedAt >= WATCH_QUIET_MS : update && !bits.has(index));
      const expedited = !retry && now < expediteUntil;
      const base = Math.max(lastRead.get(index) ?? 0, entry.markedAt);
      if (entry.admission || quiet || expedited || now - base >= intervalFor(index, target.key)) {
        pending.delete(index);
        lastRead.set(index, now);
        panes()[index]?.watchStatus?.(target.key, false, false);
        outcome(index, target.key, panes()[index]?.refreshFiles?.());
      }
    }
  };
  // Takes what a pane's read answered, now or later.
  const outcome = (index: number, key: string, result: void | WatchReadResult | Promise<WatchReadResult | void>) => {
    if (result === undefined || result === null) return;
    const generation = epoch.get(index) ?? 0;
    const apply = (value: WatchReadResult | void) => {
      if (disposed || halted || !value) return;
      if (value === 'full') slow.set(index, key);
      else if (value === 'applied' || value === 'unchanged') slow.delete(index);
      else if (value === 'busy') {
        // Only for the same folder, and not after the user reloaded the pane.
        if ((epoch.get(index) ?? 0) !== generation || pending.has(index) || capture()[index]?.key !== key) return;
        const now = Date.now();
        lastRead.set(index, now);
        pending.set(index, { key, markedAt: now, changedAt: now, admission: false, retry: true });
        const path = capture()[index]?.path;
        panes()[index]?.watchStatus?.(key, false, path === undefined || !own(path));
        // Push mode wakes up for the retry; poll mode is already ticking.
        if (push && unlisten && !running) { clearTimeout(timer); timer = setTimeout(check, quietDelay(now)); }
      }
    };
    if (typeof result === 'string') apply(result);
    else void result.then(apply, () => { /* The pane reports its own failures. */ });
  };
  const halt = () => { halted = true; clearTimeout(timer); clearTimeout(safety); unlisten?.(); unlisten = undefined; };
  // Push mode: until a pane's quiet time ends, or WATCH_QUIET_MS while it waits for the pane.
  const quietDelay = (now: number) => {
    let delay = WATCH_QUIET_MS;
    for (const [index, entry] of pending) {
      const left = entry.retry
        ? Math.max(lastRead.get(index) ?? 0, entry.markedAt) + intervalFor(index, entry.key) - now
        : entry.changedAt + WATCH_QUIET_MS - now;
      if (left > 0) delay = Math.min(delay, left);
    }
    return delay;
  };
  // Push mode: asks when the targets differ from those last answered, else reads the panes that went quiet.
  const check = () => {
    // Before the listener is in place an event could be missed, so the first request waits for it.
    if (!push || disposed || halted || !unlisten) return;
    clearTimeout(timer); timer = undefined;
    // A request in flight checks again when it ends.
    if (running) return;
    const current = capture();
    if (signature(current) !== answered) { void tick(); return; }
    if (!pending.size) return;
    const now = Date.now();
    settle(current, now, false, new Set());
    if (pending.size) timer = setTimeout(check, quietDelay(now));
  };
  // Push mode: an event or the safety net.
  const request = () => {
    if (disposed || halted) return;
    if (running) { again = true; return; }
    clearTimeout(timer); timer = undefined;
    void tick();
  };
  const tick = async () => {
    running = true;
    const before = capture();
    const slots = before.flatMap((target, index) => target ? [{ target, index }] : []);
    let answer: WatchUpdate | null = null;
    try {
      const update = await poll(slots.map(({ target }) => target.path));
      answer = update;
      if (disposed || halted) return;
      const current = capture();
      const now = Date.now();
      const bit = new Set<number>();
      const available: { readonly index: number; readonly key: string; readonly path: string }[] = [];
      // A folder that left the request is admitted again when it returns.
      if (update) for (const index of reported.keys()) if (!before[index]) reported.delete(index);
      if (update) slots.forEach(({ target, index }, slot) => {
        if (current[index]?.key !== target.key) return;
        const admission = reported.get(index) !== target.key;
        reported.set(index, target.key);
        const unavailable = (update.unavailable & (1 << slot)) !== 0;
        const marked = !unavailable && (update.changed & (1 << slot)) !== 0;
        if (unavailable) { pending.delete(index); panes()[index]?.watchStatus?.(target.key, true); return; }
        if (marked) {
          bit.add(index);
          const entry = pending.get(index);
          // A change right after a read continues that burst: the next read is due one busy interval after the last.
          const read = lastRead.get(index);
          const markedAt = custom && read !== undefined && now - read < intervalFor(index, target.key) ? read : now;
          if (admission || !entry || entry.key !== target.key || entry.admission) pending.set(index, { key: target.key, markedAt, changedAt: now, admission });
          else entry.changedAt = now;
        }
        available.push({ index, key: target.key, path: target.path });
      });
      settle(current, now, update !== null, bit);
      // Reported after the reads, so a pane read at once never shows a change notice; nor does one the app's
      // own operation changed, which is still read as usual.
      for (const { index, key, path } of available) {
        const entry = pending.get(index);
        panes()[index]?.watchStatus?.(key, false, entry !== undefined && !entry.admission && !own(path));
      }
    } catch {
      if (!disposed && !halted) { failed(); if (push) halt(); }
      // Terminal for this binding: no restart loop, existing F5/focus refresh remains available.
      return;
    } finally { running = false; }
    lastPollAt = Date.now();
    if (disposed) return;
    if (!push) { timer = setTimeout(() => { void tick(); }, WATCH_POLL_MS); return; }
    if (answer) answered = signature(before);
    clearTimeout(safety); safety = setTimeout(request, WATCH_SAFETY_MS);
    if (again) { again = false; void tick(); return; }
    // Busy: the service is shutting down or another binding is retiring; ask again later.
    if (!answer) { timer = setTimeout(check, WATCH_POLL_MS); return; }
    check();
  };
  if (listen) {
    // The first request sets the target once the events can arrive.
    void listen(WATCH_EVENT, request).then(stop => {
      if (disposed || halted) { stop(); return; }
      unlisten = stop;
      check();
    }, () => { if (!disposed && !halted) { failed(); halt(); } });
  } else timer = setTimeout(() => { void tick(); }, WATCH_POLL_MS);
  return {
    dispose() { disposed = true; clearTimeout(timer); clearTimeout(safety); unlisten?.(); unlisten = undefined; pending.clear(); },
    // Push mode: the watch targets may have changed (navigation, tab, layout or enabled state).
    check,
    // A read the binding did not start (a read after a keyboard selection, a refresh after an operation or on focus)
    // answered `result`: a busy answer is retried like one of the binding's own reads.
    track(index: number, result: void | WatchReadResult | Promise<WatchReadResult | void>) {
      const key = capture()[index]?.key;
      if (key !== undefined) outcome(index, key, result);
    },
    // The user reloaded pane `index`: its waiting read is no longer needed, nor its notice.
    reloaded(index: number) {
      epoch.set(index, (epoch.get(index) ?? 0) + 1);
      const entry = pending.get(index);
      if (!entry) return;
      pending.delete(index);
      if (!entry.admission) panes()[index]?.watchStatus?.(entry.key, false, false);
    },
    // After an operation finishes: read on the first changed poll and poll again sooner.
    // Push mode: reads a pane already marked, and one marked by an event inside the window, at once;
    // it never asks the service, which reports the operation's changes when it sees them.
    expedite() {
      if (disposed || halted) return;
      expediteUntil = Date.now() + WATCH_EXPEDITE_MS;
      // Targets that differ from those answered are asked for by the check already due.
      if (push) { if (signature(capture()) === answered) check(); return; }
      if (running || lastPollAt === 0) return;
      clearTimeout(timer);
      timer = setTimeout(() => { void tick(); }, Math.max(0, lastPollAt + EXPEDITED_POLL_MS - Date.now()));
    },
  };
}

export function watchablePath(path: string): boolean {
  return /^[a-z]:\\/i.test(path) && new TextEncoder().encode(path).length <= 32768
    && !/[\0/]/.test(path) && (path.length === 3 || path.slice(3).split('\\').every(part => part !== '' && part !== '.' && part !== '..' && !part.includes(':')));
}
