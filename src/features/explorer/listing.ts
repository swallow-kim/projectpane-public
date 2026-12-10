import { CACHE_PAGES, PAGE_SIZE, parseIdentity, sameRequest, type Entry, type Identity, type LaunchVerb, type Reply, type Transport } from '../../shared/contracts';
import { IpcFault, toFaultCode, type FaultCode } from '../../shared/fault';
import { DEFAULT_VIEW, type ListingView } from '../../shared/listing-view';
import { PageCache } from './page-cache';
import { ListingQueue } from './listing-queue';

// How long a queued open, menu action or view change waits for a background
// refresh to swap in before it is dropped.
export const SETTLE_WAIT_MS = 3000;

type EntryScan = { readonly identity: Identity; readonly revision: number; readonly epoch: number; readonly total: number; readonly entries: Entry[];
  readonly signal?: AbortSignal; readonly resolve: (entries: readonly Entry[]) => void; readonly reject: (error: IpcFault) => void };
type SettleWaiter = { readonly path: string; readonly tabId: string | undefined; readonly resolve: (ready: boolean) => void; timer?: ReturnType<typeof setTimeout> };

// How long a folder load runs before its "Reading…" notice appears.
export const LOADING_NOTICE_DELAY_MS = 150;

/** Rows remembered from a folder, shown again while it is re-read. `first`/`last` are the rows on screen when it was left. */
export type ListingSeed = Readonly<{ total: number; first: number; last: number; pages: readonly { offset: number; entries: readonly Entry[] }[] }>;

// `seeded` is true only while remembered rows are shown in place of the listing.
export type ListingState = Readonly<{ total: number; revision: number; refreshing?: boolean; seeded?: boolean; viewPending?: boolean; firstBatchMs?: number; elapsedMs?: number } & (
  { status: 'idle' | 'loading' | 'complete' | 'capped'; error?: never } | { status: 'error'; error: FaultCode }
)>;

/** What `sync` did: swapped in a new revision, found nothing to change, fell back to a full re-read, or could not run now. */
export type SyncResult = 'applied' | 'unchanged' | 'full' | 'busy';

// One runner per pane. Navigation is coalesced to the latest request, and window
// reads take priority over enumeration. Inactive tabs never start a worker.
export class ListingController {
  private displayCache = new PageCache();
  get cache() { return this.displayCache; }
  // Keep at most eight displayed and eight replacement pages while revalidating.
  // Old entries are presentation only; actions are blocked until the swap.
  // `seed` lists the offsets of remembered pages still on display.
  private replacement?: { cache: PageCache; reply?: Reply; seed?: readonly number[] };
  private viewport = { first: 0, last: 0 };
  state: ListingState = { total: 0, revision: 0, status: 'idle' };
  private current?: Identity;
  get requestId() { return this.current?.requestId; }
  private currentPath = '';
  /** The path being listed, or '' when stopped. */
  get path() { return this.currentPath; }
  /** The tab the current listing belongs to. */
  get tabId() { return this.current?.tabId; }
  private desired?: { identity: Identity; path: string; view: ListingView; trackChanges: boolean };
  // The listing the backend said must be read in full (its answer is given once), and the one a sync is in flight for.
  private fullNeeded?: Identity;
  private syncing?: Identity;
  private running = false;
  private windows: number[] = [];
  private generation = Date.now();
  private started = 0;
  private startCount = 0;
  // How many times this pane has called api.start.
  get starts() { return this.startCount; }
  private disposed = false;
  private latestCancellation?: Identity;
  private cancelling = false;
  private pendingCancellation?: Identity;
  private viewEpoch = 0;
  private trackChanges = false;
  private readonly actions = new ListingQueue(() => this.current, () => { void this.run(); });
  private readonly waiters = new Set<SettleWaiter>();
  // A read of every row for a comparison, one page at a time, behind everything else the pane asks for.
  private scan?: EntryScan;
  constructor(private pane: number, private api: Transport, private changed: () => void) {}

  // Resolves true once the current tab and path hold an actionable snapshot:
  // no pending swap or view change, and a complete or capped listing. Resolves
  // false on timeout, error, stop, or a different path or tab.
  settled(timeoutMs: number): Promise<boolean> {
    const path = this.currentPath, tabId = this.current?.tabId;
    const verdict = this.settleVerdict(path, tabId);
    if (verdict !== undefined) return Promise.resolve(verdict);
    return new Promise(resolve => {
      const waiter: SettleWaiter = { path, tabId, resolve };
      waiter.timer = setTimeout(() => this.release(waiter, false), timeoutMs);
      this.waiters.add(waiter);
    });
  }

  private settleVerdict(path: string, tabId: string | undefined): boolean | undefined {
    if (this.disposed || !this.current || this.currentPath !== path || this.current.tabId !== tabId) return false;
    if (this.state.status === 'error') return false;
    if (!this.replacement && !this.state.viewPending && ['complete', 'capped'].includes(this.state.status)) return true;
    return undefined;
  }

  private release(waiter: SettleWaiter, ready: boolean) {
    if (!this.waiters.delete(waiter)) return;
    clearTimeout(waiter.timer);
    waiter.resolve(ready);
  }

  private checkWaiters() {
    for (const waiter of [...this.waiters]) {
      const verdict = this.settleVerdict(waiter.path, waiter.tabId);
      if (verdict !== undefined) this.release(waiter, verdict);
    }
  }

  // Repaint first so a resumed waiter reads the rendered snapshot it waited for.
  private notify() {
    this.changed();
    this.checkWaiters();
  }

  // With a seed, its rows are shown at once and swapped for the listing like a refresh.
  navigate(path: string, tabId = `pane-${this.pane}-real`, view: ListingView = DEFAULT_VIEW, seed?: ListingSeed) {
    this.begin(path, tabId, view, false, seed);
  }

  /** From the next listing started on, asks the backend to record the folder's changes for `sync`. */
  setTrackChanges(on: boolean) { this.trackChanges = on; }

  /**
   * Applies the changes the backend recorded to the settled listing. The new
   * revision replaces the rows through the same retained replacement as a
   * refresh, so the old rows stay until the visible pages are ready.
   * 'busy' is returned when the listing is not settled for this path and tab
   * (loading, replacing, view change pending, stopped; an errored listing is
   * read again and answers 'full'), when a sync of it is
   * already in flight, or when the listing changed while the answer was on its
   * way. The caller should try again later. A call that returns 'busy' after
   * reaching the backend may have been told to read the folder in full; that is
   * kept, and the next call reads it again without asking the backend.
   */
  async sync(path: string, tabId: string, view: ListingView = DEFAULT_VIEW): Promise<SyncResult> {
    const ready = () => !this.disposed && !!this.current && this.currentPath === path && this.current.tabId === tabId
      && !this.replacement && !this.state.viewPending && ['complete', 'capped'].includes(this.state.status);
    if (!ready()) {
      // An errored listing is read again, as `reload` does with the setting off. A load, view change
      // or replacement in flight is left to finish.
      const same = !this.disposed && !!this.current && this.currentPath === path && this.current.tabId === tabId && !this.replacement;
      return same && this.state.status === 'error' && this.refresh(path, tabId, view) ? 'full' : 'busy';
    }
    const identity = this.identity(), epoch = this.viewEpoch, revision = this.state.revision;
    if (this.syncing && sameRequest(this.syncing, identity)) return 'busy';
    if (this.fullNeeded && sameRequest(this.fullNeeded, identity)) return this.refresh(path, tabId, view) ? 'full' : 'busy';
    const keepFull = () => { this.fullNeeded = identity; return 'busy' as const; };
    const readFull = (): SyncResult => {
      if (!this.current || !sameRequest(this.current, identity)) return 'busy';
      if (!ready()) return keepFull();
      return this.refresh(path, tabId, view) ? 'full' : keepFull();
    };
    type Step = SyncResult | 'failed';
    let step: Step;
    this.syncing = identity;
    try {
      step = await this.actions.enqueue<Step>(identity, async () => {
        const answer = await this.api.sync(identity);
        if (!this.current || !sameRequest(this.current, identity) || !sameRequest(answer.identity, identity)) return 'busy';
        // The backend reports this once: keep it even when the listing cannot be read right now.
        if (answer.fullReason !== null) return 'full';
        // A navigation, view change or refresh started meanwhile.
        if (epoch !== this.viewEpoch || !ready()) return 'busy';
        if (answer.applied === 0 && answer.revision === revision) return 'unchanged';
        this.replacement = { cache: new PageCache() };
        this.state = { ...this.state, refreshing: true };
        this.notify();
        try {
          const last = answer.total > 0 ? Math.floor((answer.total - 1) / PAGE_SIZE) * PAGE_SIZE : 0;
          const offset = Math.min(Math.floor(this.viewport.first / PAGE_SIZE) * PAGE_SIZE, last);
          const reply = await this.api.read(identity, offset);
          if (epoch !== this.viewEpoch) return 'busy';
          if (!this.accept(reply, true)) throw new IpcFault('stale_request');
        } catch (error) {
          if (epoch === this.viewEpoch) {
            // Leave `refreshing` unset, as a swap does.
            const { refreshing: _refreshing, ...rest } = this.state;
            this.replacement = undefined; this.state = rest; this.notify();
          }
          throw error;
        }
        return 'applied';
      });
    } catch (error) {
      // The request went away under us: nothing to retry. Anything else: read the folder again.
      if (!this.current || !sameRequest(this.current, identity) || ['stale_request', 'cancelled'].includes(toFaultCode(error))) return 'busy';
      step = 'failed';
    } finally {
      if (this.syncing && sameRequest(this.syncing, identity)) this.syncing = undefined;
    }
    return step === 'failed' || step === 'full' ? readFull() : step;
  }

  /** Reads the folder again; false when a read of it that keeps the shown rows is already running. */
  refresh(path: string, tabId: string, view: ListingView = DEFAULT_VIEW): boolean {
    if (this.replacement && this.currentPath === path && this.current?.tabId === tabId) return false;
    const retain = this.currentPath === path && this.current?.tabId === tabId && !this.state.viewPending
      && ['complete', 'capped'].includes(this.state.status);
    this.begin(path, tabId, view, retain);
    return true;
  }

  // The rows on screen of a settled listing, for showing again on a later visit:
  // the cached pages under the viewport, at most the first two.
  snapshot(): ListingSeed | null {
    if (!this.current || this.replacement || this.state.viewPending || !['complete', 'capped'].includes(this.state.status)) return null;
    const { first, last } = this.viewport;
    const pages: { offset: number; entries: readonly Entry[] }[] = [];
    for (let offset = Math.floor(first / PAGE_SIZE) * PAGE_SIZE; offset <= last && pages.length < 2; offset += PAGE_SIZE) {
      const entries = this.cache.page(offset);
      if (entries) pages.push({ offset, entries });
    }
    return pages.length ? { total: this.state.total, first, last, pages } : null;
  }

  private begin(path: string, tabId: string, view: ListingView, retain: boolean, seed?: ListingSeed) {
    if (this.disposed) return;
    const identity = parseIdentity({ pane: this.pane, tabId, requestId: crypto.randomUUID(), generation: ++this.generation });
    const previous = this.current;
    this.current = identity;
    this.currentPath = path;
    this.desired = { identity, path, view, trackChanges: this.trackChanges };
    this.fullNeeded = undefined;
    this.actions.clear();
    this.endScan('stale_request');
    this.viewEpoch++;
    this.windows = [];
    if (seed) {
      this.cache.clear();
      for (const page of seed.pages) this.cache.put(page);
      this.replacement = { cache: new PageCache(), seed: seed.pages.map(page => page.offset) };
      // The seed's own range, not the folder being left.
      this.viewport = { first: seed.first, last: seed.last };
      this.state = { total: seed.total, revision: 0, status: 'loading', refreshing: true, seeded: true };
    } else {
      this.replacement = retain ? { cache: new PageCache() } : undefined;
      if (!retain) { this.cache.clear(); this.viewport = { first: 0, last: 0 }; }
      this.state = retain ? { ...this.state, error: undefined, status: 'loading', refreshing: true }
        : { total: 0, revision: 0, status: 'loading' };
    }
    this.notify();
    if (previous) this.cancelDetached(previous);
    void this.run();
  }

  stop() {
    const previous = this.current;
    this.current = undefined;
    this.currentPath = '';
    this.desired = undefined;
    this.fullNeeded = undefined;
    this.actions.clear();
    this.endScan('stale_request');
    this.viewEpoch++;
    this.windows = [];
    this.replacement = undefined;
    this.cache.clear();
    this.state = { total: 0, revision: 0, status: 'idle' };
    if (previous) this.cancelDetached(previous);
    if (!this.disposed) this.changed();
    this.checkWaiters();
  }

  dispose() { this.disposed = true; this.stop(); }

  private identity(): Identity {
    if (!this.current) throw new IpcFault('stale_request');
    return this.current;
  }
  operationIdentity(tabId: string, path: string): Identity {
    if (this.state.viewPending || !['complete', 'capped'].includes(this.state.status)) throw new IpcFault('busy');
    if (this.current?.tabId !== tabId || this.currentPath !== path) throw new IpcFault('stale_request');
    return this.identity();
  }
  async setView(view: ListingView): Promise<void> {
    if (this.replacement) throw new IpcFault('busy');
    const identity = this.identity(), epoch = ++this.viewEpoch;
    this.state = { ...this.state, viewPending: true };
    this.notify();
    try {
      await this.actions.enqueue(identity, async () => {
        const reply = await this.api.setView(identity, view);
        if (epoch === this.viewEpoch) this.accept(reply, true, true);
      }, 'view');
    } catch (error) {
      if (epoch === this.viewEpoch && this.current && sameRequest(this.current, identity)) {
        this.state = { ...this.state, viewPending: false };
        this.notify();
      }
      throw error;
    }
  }
  async locate(entryId: string): Promise<number | null> {
    if (this.replacement) throw new IpcFault('busy');
    const identity = this.identity(), revision = this.state.revision;
    return this.actions.enqueue(identity, async () => {
      const result = await this.api.locate(identity, entryId);
      if (result.revision !== revision || this.state.revision !== revision) throw new IpcFault('stale_request');
      return result.index;
    });
  }
  /** The entry of the shown view, after index `after` and wrapping around, whose name starts with `prefix`; null when none does. */
  async findPrefix(prefix: string, after: number | null): Promise<{ index: number; entryId: string } | null> {
    if (this.state.viewPending || this.replacement) throw new IpcFault('busy');
    const identity = this.identity(), revision = this.state.revision;
    // Only the latest search of a burst of typing is sent.
    return this.actions.enqueue(identity, async () => {
      const found = await this.api.find(identity, prefix, after);
      // An index of another revision points into a different view.
      if (found.revision !== revision || this.state.revision !== revision) throw new IpcFault('stale_request');
      // A view change or a refresh started meanwhile: the shown rows are on their way out.
      if (this.state.viewPending || this.replacement) throw new IpcFault('stale_request');
      return found.index === null || found.entryId === null ? null : { index: found.index, entryId: found.entryId };
    }, 'find');
  }
  async activate(entryId: string, verb?: LaunchVerb) {
    if (this.state.viewPending || this.replacement) throw new IpcFault('busy');
    const identity = this.identity();
    return this.actions.enqueue(identity, () => verb === undefined ? this.api.activate(identity, entryId) : this.api.activate(identity, entryId, verb), 'activate');
  }
  cachedEntryAt(index: number): Entry | undefined {
    if (this.state.viewPending || this.replacement) throw new IpcFault('busy');
    return this.cache.row(index);
  }
  async entryAt(index: number, latestOnly = false): Promise<Entry | undefined> {
    const cached = this.cachedEntryAt(index);
    if (cached) return cached;
    const identity = this.identity(), revision = this.state.revision, epoch = this.viewEpoch;
    return this.actions.enqueue(identity, async () => {
      const offset = Math.floor(index / PAGE_SIZE) * PAGE_SIZE;
      const reply = await this.api.read(identity, offset);
      if (epoch !== this.viewEpoch) throw new IpcFault('stale_request');
      if (reply.batch.revision !== revision) { this.accept(reply, true); throw new IpcFault('stale_request'); }
      if (!this.accept(reply, true)) throw new IpcFault('stale_request');
      return reply.batch.entries[index - offset];
    }, latestOnly ? 'selection-entry' : undefined);
  }
  async selectRange(first: number, last: number, signal?: AbortSignal): Promise<ReadonlySet<string>> {
    const identity = this.identity(), revision = this.state.revision, epoch = this.viewEpoch;
    if (this.state.status === 'loading' || this.state.viewPending) throw new IpcFault('busy');
    const start = Math.max(0, Math.min(first, last)), end = Math.min(this.state.total - 1, Math.max(first, last));
    const selected = new Set<string>();
    let bytes = 0;
    for (let offset = Math.floor(start / PAGE_SIZE) * PAGE_SIZE; offset <= end; offset += PAGE_SIZE) {
      if (signal?.aborted) throw new IpcFault('cancelled');
      const reply = await this.actions.enqueue(identity, () => this.api.read(identity, offset));
      if (signal?.aborted) throw new IpcFault('cancelled');
      if (epoch !== this.viewEpoch || reply.batch.revision !== revision || this.state.revision !== revision) throw new IpcFault('stale_request');
      for (const [index, entry] of reply.batch.entries.entries()) {
        if (offset + index < start || offset + index > end) continue;
        bytes += entry.id.length * 2;
        if (bytes > 16 * 1024 * 1024) throw new IpcFault('resource_limit');
        selected.add(entry.id);
      }
    }
    return selected;
  }

  /**
   * Every entry of the settled view, in view order, for comparing folders. The
   * pages are read one at a time and are not kept in the display cache; window
   * reads, actions and navigation all go first, so the list stays as responsive
   * as without it. Nothing is read unless this is called.
   * Rejects with 'busy' when the listing is not settled, 'stale_request' when
   * it changes before the last page, and 'cancelled' when `signal` aborts or
   * another call replaces this one.
   */
  readAll(signal?: AbortSignal): Promise<readonly Entry[]> {
    if (this.disposed || !this.current || this.replacement || this.state.viewPending || !['complete', 'capped'].includes(this.state.status)) return Promise.reject(new IpcFault('busy'));
    const identity = this.current;
    this.endScan('cancelled');
    return new Promise((resolve, reject) => {
      this.scan = { identity, revision: this.state.revision, epoch: this.viewEpoch, total: this.state.total, entries: [], signal, resolve, reject };
      void this.run();
    });
  }

  private endScan(code: FaultCode) {
    const scan = this.scan;
    this.scan = undefined;
    scan?.reject(new IpcFault(code));
  }

  // One page of the scan. Its failure ends the scan only: the listing on screen is not touched.
  private async scanStep(scan: EntryScan) {
    const same = () => !!this.current && sameRequest(this.current, scan.identity) && scan.epoch === this.viewEpoch && !this.replacement && this.state.revision === scan.revision;
    if (scan.signal?.aborted) { this.endScan('cancelled'); return; }
    if (!same()) { this.endScan('stale_request'); return; }
    if (scan.entries.length >= scan.total) { this.scan = undefined; scan.resolve(scan.entries); return; }
    try {
      const reply = await this.api.read(scan.identity, scan.entries.length);
      if (this.scan !== scan) return;
      if (!same() || reply.batch.revision !== scan.revision || reply.batch.total !== scan.total) {
        // A newer revision reaches the list as any read's answer does.
        if (this.current && sameRequest(this.current, scan.identity) && scan.epoch === this.viewEpoch && !this.replacement) this.accept(reply, false);
        this.endScan('stale_request');
        return;
      }
      if (!reply.batch.entries.length) { this.endScan('protocol_error'); return; }
      for (const entry of reply.batch.entries) scan.entries.push(entry);
    } catch (error) {
      if (this.scan === scan) this.endScan(toFaultCode(error));
    }
  }

  private cancelDetached(identity: Identity) {
    this.latestCancellation = identity;
    this.pendingCancellation = identity;
    void this.drainCancellations();
  }

  private async drainCancellations() {
    if (this.cancelling) return;
    this.cancelling = true;
    try {
      while (this.pendingCancellation) {
        const identity = this.pendingCancellation;
        this.pendingCancellation = undefined;
        try { await this.api.cancel(identity); }
        catch (error) {
          if (this.disposed || this.current || this.latestCancellation !== identity) continue;
          const code = toFaultCode(error);
          if (code === 'cancelled' || code === 'stale_request') continue;
          this.state = { total: 0, revision: 0, status: 'error', error: code };
          this.notify();
        }
      }
    } finally { this.cancelling = false; }
  }

  window(first: number, last: number) {
    if (this.disposed) return;
    this.viewport = { first, last };
    if (this.replacement) { this.prepareReplacement(); void this.run(); return; }
    // Coalesce scroll bursts: keep only the current viewport plus overscan.
    this.windows = [];
    for (let offset = Math.floor(first / PAGE_SIZE) * PAGE_SIZE; offset <= last && offset < this.state.total; offset += PAGE_SIZE) {
      if (!this.cache.has(offset, Math.min(PAGE_SIZE, this.state.total - offset))) this.windows.push(offset);
      if (this.windows.length === CACHE_PAGES) break;
    }
    void this.run();
  }

  private accept(reply: Reply, cache: boolean, settledView = false) {
    if (!this.current || !sameRequest(this.current, reply.identity)) return false;
    if (this.replacement) {
      const previous = this.replacement.reply;
      if (previous && reply.batch.revision < previous.batch.revision) return false;
      if (previous && reply.batch.revision !== previous.batch.revision) this.replacement.cache.clear();
      if (cache) this.replacement.cache.put(reply.batch);
      this.replacement.reply = reply;
      this.prepareReplacement();
      return true;
    }
    if (reply.batch.revision < this.state.revision) return false;
    if (reply.batch.revision !== this.state.revision) { this.cache.clear(); this.windows = []; }
    if (cache) this.cache.put(reply.batch);
    this.state = {
      total: reply.batch.total,
      revision: reply.batch.revision,
      viewPending: settledView ? false : this.state.viewPending ?? false,
      status: reply.batch.capped ? 'capped' : reply.batch.complete ? 'complete' : 'loading',
      firstBatchMs: this.state.firstBatchMs ?? performance.now() - this.started,
      elapsedMs: performance.now() - this.started,
    };
    this.notify();
    return true;
  }

  private prepareReplacement() {
    const pending = this.replacement, reply = pending?.reply;
    if (!pending || !reply) return;
    // Remembered rows of a folder still being enumerated would block input until
    // it ends; show its progressive listing instead.
    if (!reply.batch.complete) { if (pending.seed) this.swap(pending.cache, reply); return; }
    const total = reply.batch.total;
    // Shrinking the scroll extent clamps the whole viewport, not just its last
    // row. Prepare every page that will become visible before swapping caches.
    const span = Math.max(1, this.viewport.last - this.viewport.first + 1);
    const first = Math.max(0, Math.min(this.viewport.first, total - span));
    const last = Math.min(first + span - 1, total - 1);
    this.windows = [];
    const missing = (offset: number) => !pending.cache.has(offset, Math.min(PAGE_SIZE, total - offset)) && !this.windows.includes(offset);
    for (let offset = Math.floor(first / PAGE_SIZE) * PAGE_SIZE; offset <= last; offset += PAGE_SIZE) {
      if (missing(offset)) this.windows.push(offset);
      if (this.windows.length === CACHE_PAGES) break;
    }
    // A new list may first report its top rows while the screen is still
    // scrolled to the remembered ones; prepare those pages as well.
    for (const offset of pending.seed ?? []) {
      if (this.windows.length === CACHE_PAGES) break;
      if (offset < total && missing(offset)) this.windows.push(offset);
    }
    if (this.windows.length) return;
    this.swap(pending.cache, reply);
  }

  private swap(cache: PageCache, reply: Reply) {
    this.displayCache = cache;
    this.replacement = undefined;
    // Revisions belong to a request, so reset the old request's revision too.
    this.state = { total: 0, revision: reply.batch.revision, status: 'loading' };
    this.accept(reply, false);
  }

  private async run() {
    if (this.running) return;
    this.running = true;
    try {
      while (this.current) {
        const identity = this.current;
        const action = this.desired ? undefined : this.actions.take();
        try {
          if (this.desired) {
            const next = this.desired;
            this.desired = undefined;
            this.started = performance.now();
            this.startCount++;
            const reply = await this.api.start(next.identity, next.path, next.view, next.trackChanges);
            if (!this.accept(reply, true)) this.cancelDetached(next.identity);
          } else if (action) {
            await action.run();
          } else if (this.windows.length) {
            const offset = this.windows.shift();
            if (offset !== undefined) this.accept(await this.api.read(identity, offset), true);
          } else if (this.state.status === 'loading') {
            this.accept(await this.api.read(identity, null), false);
          } else if (this.scan) {
            await this.scanStep(this.scan);
          } else break;
        } catch (error) {
          if (this.current && sameRequest(this.current, identity)) {
            if (this.replacement) { this.cache.clear(); this.state = { total: 0, revision: 0, status: 'loading' }; }
            this.replacement = undefined;
            this.actions.clear();
            this.endScan('stale_request');
            this.windows = [];
            this.state = { ...this.state, refreshing: false, status: 'error', error: toFaultCode(error) };
            this.notify();
            break;
          }
        }
      }
    } finally { this.running = false; }
  }

}
