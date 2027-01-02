import { toFaultCode, type FaultCode } from '../../shared/fault';
import { volumeRoot } from '../../shared/folder-path';
import { isRemotePath } from '../../shared/remote-path';
import { MAX_SEARCH_QUERY_UNITS, type SearchBatch, type SearchCapReason, type SearchIdentity, type SearchItem, type SearchTransport } from '../../shared/search-contracts';

/** How long typing rests before a search starts: every start spawns a worker process. */
export const SEARCH_DEBOUNCE_MS = 250;
/** The wait before asking again when a running search had nothing new. */
export const SEARCH_POLL_MS = 80;
/** Folder names a search neither reports nor enters. Shown as a hint; not editable in 2.0. */
export const DEFAULT_SEARCH_EXCLUDES: readonly string[] = ['.git', 'node_modules', 'target', 'dist', '.venv', '__pycache__'];

/** The folder whose names are searched. */
export type SearchRoot = { readonly path: string; readonly isProject: boolean };
/**
 * The folder of the project, or the one that is `shown` if only that is on a
 * server. A project without a folder of its own (`root`) has the drive that is
 * shown, or the one that its file names (`fileRoot`). Without a project, so
 * without both, there is nowhere else to search.
 */
export function searchRoot(root: string | undefined, shown: string, fileRoot: string | undefined): SearchRoot | null {
  if (isRemotePath(shown) && !(root && isRemotePath(root))) return { path: shown, isProject: false };
  return fileRoot ? { path: root ?? volumeRoot(shown) ?? fileRoot, isProject: true } : null;
}

/** The query a typed text searches for: at least two characters, or one with a wildcard; null when it is too short. */
export function searchQuery(text: string): string | null {
  const query = text.trim();
  if (!query || query.length > MAX_SEARCH_QUERY_UNITS || query.includes('\0')) return null;
  return Array.from(query).length >= (/[*?]/.test(query) ? 1 : 2) ? query : null;
}

// Lower case one character at a time, as the search worker folds names (src-tauri/src/platform/worker/search.rs).
// `starts[i]` and `ends[i]` are the offsets in `text` of the character that folded unit `i` came from.
function fold(text: string): { folded: string; starts: number[]; ends: number[] } {
  let folded = '', offset = 0;
  const starts: number[] = [], ends: number[] = [];
  for (const character of text) {
    const lower = character.toLowerCase().replaceAll('ς', 'σ');
    for (let unit = 0; unit < lower.length; unit++) { starts.push(offset); ends.push(offset + character.length); }
    folded += lower;
    offset += character.length;
  }
  return { folded, starts, ends };
}

/**
 * The parts of `name` that `query` matched, as [start, end) offsets, for drawing
 * them with emphasis. A plain query marks its first occurrence; a wildcard
 * query marks its literal parts in order. No part is marked when one is not found.
 */
export function matchRanges(name: string, query: string): readonly (readonly [number, number])[] {
  const { folded, starts, ends } = fold(name);
  const parts = /[*?]/.test(query) ? query.split(/[*?]+/).filter(Boolean) : [query];
  const ranges: [number, number][] = [];
  let from = 0;
  for (const part of parts) {
    const wanted = fold(part).folded;
    const at = wanted ? folded.indexOf(wanted, from) : -1;
    if (at < 0) return [];
    const start = starts[at]!, end = ends[at + wanted.length - 1]!;
    const last = ranges.at(-1);
    if (last && start <= last[1]) last[1] = Math.max(last[1], end); else ranges.push([start, end]);
    from = at + wanted.length;
  }
  return ranges;
}

/**
 * `idle`: nothing typed. `short`: too few characters to search. `pending`: waiting
 * for typing to rest or for the first reply. `running`: results are arriving.
 * The rest are how a search ended.
 */
export type NameSearchPhase = 'idle' | 'short' | 'pending' | 'running' | 'complete' | 'capped' | 'cancelled' | 'error';
export type NameSearchState = Readonly<{
  phase: NameSearchPhase;
  /** The query the items belong to; '' for `idle` and `short`. */
  query: string;
  items: readonly SearchItem[];
  visited: number;
  skippedDirectories: number;
  capReason: SearchCapReason | null;
  fault: FaultCode | null;
}>;

const EMPTY = { query: '', items: [], visited: 0, skippedDirectories: 0, capReason: null, fault: null } as const;
// The backend refuses a search whose generation is not above every earlier one, across every palette of this run.
let generation = Date.now();

type Timers = { readonly set: (run: () => void, ms: number) => unknown; readonly clear: (timer: unknown) => void };
const realTimers: Timers = { set: (run, ms) => setTimeout(run, ms), clear: timer => clearTimeout(timer as ReturnType<typeof setTimeout>) };

/**
 * One search field's searches under one folder. Typing replaces the search:
 * a reply that belongs to an earlier text is dropped. `dispose` cancels the
 * search the backend still holds.
 */
export class NameSearch {
  state: NameSearchState = { phase: 'idle', ...EMPTY };
  private readonly searchId = crypto.randomUUID();
  private token = 0;
  private timer: unknown;
  private disposed = false;
  // The search the backend holds for this field: running, or ended and still readable.
  private held?: SearchIdentity;
  constructor(private readonly api: SearchTransport, private readonly root: string, private readonly changed: () => void,
    private readonly exclude: readonly string[] = DEFAULT_SEARCH_EXCLUDES, private readonly timers: Timers = realTimers) {}

  setQuery(text: string) {
    const query = searchQuery(text);
    if (query !== null && query === this.state.query && this.state.phase !== 'cancelled') return;
    this.token++;
    this.timers.clear(this.timer);
    // Nobody reads it any more, and it would go on until typing rests.
    this.release();
    if (query === null) {
      this.set({ phase: text.trim() ? 'short' : 'idle', ...EMPTY });
      return;
    }
    const token = this.token;
    this.set({ phase: 'pending', ...EMPTY, query });
    this.timer = this.timers.set(() => { void this.run(query, token); }, SEARCH_DEBOUNCE_MS);
  }

  /**
   * Searches again at once after a search that has failed, such as one on a
   * server that waited for a login. Where the server was stuck it would be
   * again, so then only if the person has asked for it.
   */
  retry(byPerson: boolean) {
    const { phase, query, fault } = this.state;
    if (this.disposed || phase !== 'error' || (fault === 'timeout' && !byPerson)) return;
    this.token++;
    this.set({ phase: 'pending', ...EMPTY, query });
    void this.run(query, this.token);
  }

  dispose() {
    this.disposed = true;
    this.token++;
    this.timers.clear(this.timer);
    this.release();
  }

  private set(state: NameSearchState) { this.state = state; this.changed(); }

  private release() {
    const identity = this.held;
    this.held = undefined;
    if (identity) void this.api.cancel(identity).catch(() => { /* It ends with the next search or with the app. */ });
  }

  private async run(query: string, token: number) {
    // A start replaces the search before it in the backend, so only the newest is ever held.
    const identity: SearchIdentity = { searchId: this.searchId, generation: ++generation };
    this.held = identity;
    let items: readonly SearchItem[] = [];
    const show = (batch: SearchBatch) => this.set({
      phase: batch.status === 'running' || items.length < batch.total ? 'running' : batch.status, query, items,
      visited: batch.visited, skippedDirectories: batch.skippedDirectories, capReason: batch.capReason, fault: batch.fault });
    try {
      let reply = await this.api.start(identity, this.root, query, this.exclude);
      for (;;) {
        if (token !== this.token) return;
        const { batch } = reply;
        if (batch.items.length) items = [...items, ...batch.items];
        show(batch);
        if (batch.status !== 'running' && items.length >= batch.total) return;
        if (batch.status === 'running' && batch.items.length === 0) {
          await new Promise<void>(resolve => { this.timers.set(resolve, SEARCH_POLL_MS); });
          if (token !== this.token) return;
        }
        reply = await this.api.read(identity, items.length);
      }
    } catch (error) {
      if (token !== this.token) return;
      this.set({ ...this.state, phase: 'error', query, items, capReason: null, fault: toFaultCode(error) });
    }
  }
}
