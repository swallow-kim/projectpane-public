import { PAGE_SIZE, sameRequest, type Identity, type Reply, type Transport } from '../../shared/contracts';
import type { ListingView } from '../../shared/listing-view';
import { IpcFault } from '../../shared/fault';
import { isRemotePath } from '../../shared/remote-path';
import { PageCache } from './page-cache';

/** The rows a pane will show first: its saved scroll index and the rows below it that fill the list. */
export type PrefetchTarget = Readonly<{ first: number; last: number }>;

/** Where the replies of a prefetch go once a pane has taken it over. */
type Owner = Readonly<{ reply: (reply: Reply, cache: boolean) => void; fail: (error: unknown) => void;
  /** False once the pane has gone on to another folder. */
  wanted: () => boolean }>;

export type ListingStart = Readonly<{ identity: Identity; path: string; view: ListingView; trackChanges: boolean; again: boolean }>;
/** `again` is said only where it means something, so a folder of this PC is asked for as ever. */
export const startListing = (api: Transport, { identity, path, view, trackChanges, again }: ListingStart): Promise<Reply> =>
  again && isRemotePath(path) ? api.start(identity, path, view, trackChanges, true) : api.start(identity, path, view, trackChanges);

/**
 * A listing started for the folder a pane is about to show, while the pane
 * still shows the project being left. It reads the folder until the rows under
 * the saved scroll position are cached, then waits to be taken over by the
 * pane's listing (`ListingController.navigate` with it), which goes on with
 * the same backend listing. Replies still on their way at the takeover go to
 * the new owner. A prefetch that is not taken over must be cancelled.
 */
export class ListingPrefetch {
  readonly cache = new PageCache();
  reply?: Reply;
  /** The start or a read failed before the takeover; the pane starts its own listing instead. */
  failed = false;
  readonly startedAt = performance.now();
  /** Settles once the saved rows are cached, the listing failed, or the prefetch was cancelled. */
  readonly ready: Promise<void>;
  /** Settles once this prefetch makes no more requests of its own. */
  readonly finished: Promise<void>;
  private settleReady!: () => void;
  private owner?: Owner;
  private closed = false;
  private done = false;

  constructor(private readonly api: Transport, readonly identity: Identity, readonly path: string, readonly view: ListingView,
    private readonly trackChanges: boolean, private readonly target: PrefetchTarget, after: Promise<void> = Promise.resolve()) {
    this.ready = new Promise(resolve => { this.settleReady = resolve; });
    this.finished = this.run(after);
  }

  get tabId() { return this.identity.tabId; }
  /** True once the rows under the saved position are cached (or the folder has fewer rows). */
  get isReady() { return this.done; }
  get taken() { return this.owner !== undefined; }

  matches(path: string, tabId: string, view: ListingView) {
    return !this.closed && !this.failed && this.path === path && this.tabId === tabId && JSON.stringify(this.view) === JSON.stringify(view);
  }

  /** Hands the listing to its pane: replies still on their way go to `owner`, and no further reads are made here. */
  handOff(owner: Owner) { if (!this.closed) this.owner = owner; }

  /** Ends a prefetch that no pane took over, and its backend listing with it. */
  cancel() {
    if (this.owner || this.closed) return;
    this.closed = true;
    this.finish();
    void this.api.cancel(this.identity).catch(() => { /* A replaced or finished listing is already gone. */ });
  }

  private finish() { this.done = true; this.settleReady(); }

  // The next read: a page of the saved rows, null to read the folder further, or 'done'.
  private next(): number | null | 'done' {
    const reply = this.reply;
    if (!reply) return null;
    const { total, complete, capped } = reply.batch;
    const ended = complete || capped;
    if (ended && this.target.first >= total) return 'done';
    const last = ended ? Math.min(this.target.last, total - 1) : this.target.last;
    for (let offset = Math.floor(this.target.first / PAGE_SIZE) * PAGE_SIZE; offset <= last; offset += PAGE_SIZE) {
      if (this.cache.has(offset, ended ? Math.min(PAGE_SIZE, total - offset) : PAGE_SIZE)) continue;
      // A page is read once the listing has gone past it, so it is read in full.
      return ended || total >= offset + PAGE_SIZE ? offset : null;
    }
    return 'done';
  }

  private take(reply: Reply, cache: boolean) {
    if (this.owner) { this.owner.reply(reply, cache); return; }
    if (this.closed) return;
    if (!sameRequest(reply.identity, this.identity)) throw new IpcFault('stale_request');
    if (this.reply && reply.batch.revision !== this.reply.batch.revision) this.cache.clear();
    if (cache) this.cache.put(reply.batch);
    this.reply = reply;
  }

  private async run(after: Promise<void>) {
    try {
      await after.catch(() => undefined);
      if (this.closed) return;
      // The pane went on to another folder before this one could start: do not read it at all.
      if (this.owner && !this.owner.wanted()) return;
      this.take(await startListing(this.api, { identity: this.identity, path: this.path, view: this.view, trackChanges: this.trackChanges, again: true }), true);
      // Cancelled while the start was on its way: its listing exists now, so end it.
      if (this.closed) { void this.api.cancel(this.identity).catch(() => undefined); return; }
      while (!this.closed && !this.owner) {
        const step = this.next();
        if (step === 'done') { this.finish(); return; }
        const reply = await this.api.read(this.identity, step);
        this.take(reply, step !== null);
      }
    } catch (error) {
      if (this.owner) { this.owner.fail(error); return; }
      this.failed = true;
      this.finish();
    }
  }
}
