import type { WatchUpdate } from '../../shared/watch-contracts';
export type WatchTarget = { readonly key: string; readonly path: string; readonly ready: boolean };
export type WatchPane = { readonly watchTarget?: () => WatchTarget | null; readonly refreshFiles?: () => void;
  readonly watchStatus?: (key: string, unavailable: boolean, dirty?: boolean) => void };
export const WATCH_POLL_MS = 500;
export const WATCH_BUSY_REFRESH_MS = 3000;
export const WATCH_EXPEDITE_MS = 1500;
const EXPEDITED_POLL_MS = 450;

// One request and at most four pending invalidations; no event/filename queue.
// A change bit only marks a pane as changed. The pane is read after one quiet poll,
// or once WATCH_BUSY_REFRESH_MS has passed since the later of its last read and the mark.
// The first bit for a folder a slot had not reported is the service's admission bit
// (it closes the gap between the listing and the subscription): that pane is read as
// soon as it is ready, and no change is reported for it.
export function bindWatchRefresh(
  panes: () => readonly (WatchPane | null)[],
  enabled: () => boolean,
  ready: () => boolean,
  poll: (paths: readonly string[]) => Promise<WatchUpdate | null>,
  failed: () => void,
) {
  let disposed = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const pending = new Map<number, { key: string; markedAt: number; admission: boolean }>();
  // Per pane index, the key its last report was for.
  const reported = new Map<number, string>();
  const lastRead = new Map<number, number>();
  let expediteUntil = 0;
  let lastPollAt = 0;
  let running = false;
  const capture = () => panes().slice(0, 4).map(pane => enabled() ? pane?.watchTarget?.() ?? null : null);
  const tick = async () => {
    running = true;
    const before = capture();
    const slots = before.flatMap((target, index) => target ? [{ target, index }] : []);
    try {
      const update = await poll(slots.map(({ target }) => target.path));
      if (disposed) return;
      const current = capture();
      const now = Date.now();
      const bit = new Set<number>();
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
          if (admission || !entry || entry.key !== target.key || entry.admission) pending.set(index, { key: target.key, markedAt: now, admission });
        }
        const entry = pending.get(index);
        panes()[index]?.watchStatus?.(target.key, false, entry !== undefined && !entry.admission);
      });
      for (const [index, entry] of pending) {
        const target = current[index];
        if (!target || target.key !== entry.key) { pending.delete(index); continue; }
        if (!ready() || !target.ready) continue;
        const quiet = update !== null && !bit.has(index);
        const expedited = now < expediteUntil;
        const base = Math.max(lastRead.get(index) ?? 0, entry.markedAt);
        if (entry.admission || quiet || expedited || now - base >= WATCH_BUSY_REFRESH_MS) {
          pending.delete(index);
          lastRead.set(index, now);
          panes()[index]?.watchStatus?.(target.key, false, false);
          panes()[index]?.refreshFiles?.();
        }
      }
    } catch {
      if (!disposed) failed();
      // Terminal for this binding: no restart loop, existing F5/focus refresh remains available.
      return;
    } finally { running = false; }
    lastPollAt = Date.now();
    if (!disposed) timer = setTimeout(() => { void tick(); }, WATCH_POLL_MS);
  };
  timer = setTimeout(() => { void tick(); }, WATCH_POLL_MS);
  return {
    dispose() { disposed = true; clearTimeout(timer); pending.clear(); },
    // The user reloaded pane `index`: its waiting read is no longer needed, nor its notice.
    reloaded(index: number) {
      const entry = pending.get(index);
      if (!entry) return;
      pending.delete(index);
      if (!entry.admission) panes()[index]?.watchStatus?.(entry.key, false, false);
    },
    // After an operation finishes: read on the first changed poll and poll again sooner.
    expedite() {
      if (disposed) return;
      expediteUntil = Date.now() + WATCH_EXPEDITE_MS;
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
