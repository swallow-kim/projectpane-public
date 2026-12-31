import { toFaultCode } from '../../shared/fault';
import { diffFolders, MAX_COMPARE_ENTRIES, type CompareEntry, type DiffKind } from './compare-diff';

/** One pane's folder as a comparison reads it. */
export type CompareSource = Readonly<{
  /** The tab, folder and filter shown; marks of an earlier result stay on screen only while this is unchanged. */
  folder: string;
  /** Changes whenever the listed entries may have: a new read, a new revision, another filter. */
  key: string;
  total: number;
  /** The folder is on a server, where names that differ only by case are different names. */
  server?: boolean;
  /** The listing ends at the most entries that are read, so what is missing in it may still be in the folder. */
  cut?: boolean;
  /** The listing is complete and no refresh or view change is under way. */
  ready: boolean;
  /** Every listed entry. Rejects when the listing changes meanwhile or `signal` aborts. */
  readAll: (signal: AbortSignal) => Promise<readonly CompareEntry[]>;
}>;

/**
 * `loading`: a folder is being read. `ready`: `marks` is the comparison of what both panes show.
 * `too_many`: a folder has more than MAX_COMPARE_ENTRIES entries, or more than are read, and is not compared.
 * `unavailable`: a pane shows no folder listing.
 */
export type CompareStatus = 'loading' | 'ready' | 'too_many' | 'unavailable';
export type CompareMarks = ReadonlyMap<string, DiffKind>;
export type CompareResult = Readonly<{ status: CompareStatus; marks: readonly [CompareMarks, CompareMarks] }>;

const NO_MARKS: readonly [CompareMarks, CompareMarks] = [new Map(), new Map()];
// A read that ended because its listing changed is tried again this often before the comparison gives up.
const MAX_ATTEMPTS = 3;
const RETRY_MS = 200;

type Timers = { readonly set: (run: () => void, ms: number) => unknown; readonly clear: (timer: unknown) => void };
const realTimers: Timers = { set: (run, ms) => setTimeout(run, ms), clear: timer => clearTimeout(timer as ReturnType<typeof setTimeout>) };

/**
 * Keeps the comparison of two panes current. `check` is called whenever a pane
 * reports that its listing changed; the entries are then read again, off the
 * render path, and a read still under way for an older listing is abandoned.
 */
export class CompareRunner {
  result: CompareResult = { status: 'loading', marks: NO_MARKS };
  private token = 0;
  private abort?: AbortController;
  private running?: string;
  private computed?: { readonly keys: string; readonly folders: string };
  private attempts = 0;
  private retry: unknown;
  private disposed = false;
  constructor(private readonly sources: () => readonly [CompareSource | null, CompareSource | null],
    private readonly changed: (result: CompareResult) => void, private readonly timers: Timers = realTimers) {}

  check() {
    if (this.disposed) return;
    const [a, b] = this.sources();
    if (!a || !b) { this.settle('unavailable'); return; }
    if (a.cut || b.cut || a.total > MAX_COMPARE_ENTRIES || b.total > MAX_COMPARE_ENTRIES) { this.settle('too_many'); return; }
    const keys = JSON.stringify([a.key, b.key]), folders = JSON.stringify([a.folder, b.folder]);
    // The marks of the same two folders stay while they are read again, so a refresh does not blink.
    const kept = this.computed?.folders === folders ? this.result.marks : NO_MARKS;
    if (!a.ready || !b.ready) { this.cancel(); this.set({ status: 'loading', marks: kept }); return; }
    if (this.result.status === 'ready' && this.computed?.keys === keys) return;
    if (this.running === keys) return;
    this.cancel();
    const token = this.token, controller = new AbortController();
    this.abort = controller;
    this.running = keys;
    this.set({ status: 'loading', marks: kept });
    void Promise.all([a.readAll(controller.signal), b.readAll(controller.signal)]).then(([first, second]) => {
      if (token !== this.token) return;
      this.running = undefined;
      this.attempts = 0;
      const diff = diffFolders(first, second, { exact: a.server === true && b.server === true });
      this.computed = { keys, folders };
      this.set({ status: 'ready', marks: [diff.a, diff.b] });
    }, (error: unknown) => {
      if (token !== this.token) return;
      this.running = undefined;
      controller.abort();
      // The listing moved on while it was read. Its pane reports that too; this is for a report that came first.
      if (['stale_request', 'busy', 'cancelled'].includes(toFaultCode(error)) && this.attempts++ < MAX_ATTEMPTS) {
        this.retry = this.timers.set(() => this.check(), RETRY_MS);
        return;
      }
      this.attempts = 0;
      this.computed = undefined;
      this.set({ status: 'unavailable', marks: NO_MARKS });
    });
  }

  dispose() { this.disposed = true; this.cancel(); }

  private cancel() {
    this.token++;
    this.abort?.abort();
    this.abort = undefined;
    this.running = undefined;
    this.timers.clear(this.retry);
  }

  private settle(status: 'too_many' | 'unavailable') {
    this.cancel();
    this.computed = undefined;
    this.set({ status, marks: NO_MARKS });
  }

  private set(result: CompareResult) {
    if (result.status === this.result.status && result.marks === this.result.marks) return;
    this.result = result;
    this.changed(result);
  }
}
