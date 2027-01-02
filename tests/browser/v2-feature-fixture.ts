import type { Page } from '@playwright/test';

// Backend emulation for the version 2 features, layered over the project
// fixture (install that one first): folders with their own entries, file name
// search and folder trees over those folders, and the window commands (title, title bar theme,
// release information). Every command the page sends is recorded in
// window.featureCalls. Folders not named here, and every other command, are
// answered by the project fixture as before.

export type FeatureEntry = { readonly name: string; readonly kind?: 'file' | 'folder' | 'link'; readonly sizeBytes?: number | null; readonly modifiedAtMs?: number | null };
/** A folder's entries, or a run of generated files `prefix00001.txt` … */
export type FeatureFolder = readonly FeatureEntry[] | { readonly generate: number; readonly prefix: string; readonly sizeBytes?: number; readonly modifiedAtMs?: number };
export type FeatureOptions = {
  /** Absolute folder path → what it lists. A search walks the folders under its root. */
  readonly folders?: Readonly<Record<string, FeatureFolder>>;
  /** What release_info answers; 'unavailable' leaves the command unknown, as in a build without it. */
  readonly release?: { readonly version: string; readonly releaseDate: string | null } | 'unavailable';
  /** Leaves set_window_project, set_window_theme, show_window_menu and the window plugin commands unknown too. */
  readonly windowCommands?: boolean;
  /** Whether the window starts maximized; toggle_maximize flips it and sends tauri://resize, as Tauri does. */
  readonly maximized?: boolean;
  /** Folders a tree cannot read, with the fault; 'never' leaves the read unanswered. */
  readonly treeFaults?: Readonly<Record<string, string>>;
  readonly search?: {
    /** Matches revealed by each read of a running search. */
    readonly step?: number;
    /** The wait before every search reply. */
    readonly delayMs?: number;
    /** Only the first step is revealed until `searchGoesOn`. */
    readonly held?: boolean;
    /** A longer wait before the start reply of these queries, to answer them late. */
    readonly startDelayMs?: Readonly<Record<string, number>>;
    readonly resultLimit?: number;
    readonly visitedLimit?: number;
    readonly skippedDirectories?: number;
    /** Queries whose search ends with this fault. */
    readonly faults?: Readonly<Record<string, string>>;
  };
};
export type FeatureCall = { readonly command: string; readonly args: Record<string, unknown> };

export async function installFeatures(page: Page, options: FeatureOptions = {}) {
  await page.addInitScript(options => {
    type Row = { id: string; name: string; kind: string; sizeBytes: number | null; modifiedAtMs: number | null };
    type View = { sort?: string; direction?: string; foldersFirst?: boolean; filter?: string };
    type Identity = { pane: number; tabId: string; requestId: string; generation: number };
    type SearchIdentity = { searchId: string; generation: number };
    const internals = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args: Record<string, unknown>) => Promise<unknown> };
    const base = internals.invoke;
    const calls: { command: string; args: Record<string, unknown> }[] = [];
    const idOf = (name: string) => { let id = 'w-'; for (let index = 0; index < name.length; index++) id += name.charCodeAt(index).toString(16).padStart(4, '0'); return id; };
    const norm = (path: string) => path.replace(/\\+$/, '').toLowerCase();
    const folders = new Map<string, { path: string; rows: Row[] }>();
    const setFolder = (path: string, folder: unknown) => {
      const spec = folder as { generate?: number; prefix?: string; sizeBytes?: number; modifiedAtMs?: number } | { name: string; kind?: string; sizeBytes?: number | null; modifiedAtMs?: number | null }[];
      const rows: Row[] = Array.isArray(spec)
        ? spec.map(entry => ({ id: idOf(entry.name), name: entry.name, kind: entry.kind ?? 'file', sizeBytes: entry.kind === 'folder' ? null : entry.sizeBytes === undefined ? 12 : entry.sizeBytes, modifiedAtMs: entry.modifiedAtMs === undefined ? 0 : entry.modifiedAtMs }))
        : Array.from({ length: spec.generate ?? 0 }, (_, index) => { const name = `${spec.prefix}${String(index + 1).padStart(5, '0')}.txt`; return { id: idOf(name), name, kind: 'file', sizeBytes: spec.sizeBytes ?? 12, modifiedAtMs: spec.modifiedAtMs ?? 0 }; });
      folders.set(norm(path), { path: path.replace(/\\+$/, ''), rows });
    };
    for (const [path, folder] of Object.entries(options.folders ?? {})) setFolder(path, folder);

    // Listings: a snapshot per request, filtered and sorted by its view.
    const listings = new Map<string, { source: Row[]; rows: Row[]; revision: number }>();
    const shown = (rows: Row[], view: View | undefined) => {
      const filter = (view?.filter ?? '').toLowerCase();
      const kept = filter ? rows.filter(row => row.name.toLowerCase().includes(filter)) : [...rows];
      const sign = view?.direction === 'desc' ? -1 : 1;
      const value = (row: Row) => view?.sort === 'size' ? row.sizeBytes ?? -1 : view?.sort === 'modified' ? row.modifiedAtMs ?? 0 : 0;
      return kept.sort((a, b) => (view?.foldersFirst === false ? 0 : Number(b.kind === 'folder') - Number(a.kind === 'folder'))
        || sign * (value(a) - value(b)) || sign * (a.name.toLowerCase() < b.name.toLowerCase() ? -1 : a.name.toLowerCase() > b.name.toLowerCase() ? 1 : 0));
    };
    const batch = (identity: Identity, listing: { rows: Row[]; revision: number }, offset: number) => ({ identity, batch: { offset, entries: listing.rows.slice(offset, offset + 64),
      total: listing.rows.length, complete: true, capped: false, snapshotBytes: 128, capReason: null, revision: listing.revision } });

    // Search: every match is found at the start; reads reveal them `step` at a time.
    const search = { step: 64, delayMs: 0, resultLimit: 2000, visitedLimit: 50_000, skippedDirectories: 0, held: false, ...options.search };
    let searchGeneration = 0;
    let current: { identity: SearchIdentity; matches: Row[]; paths: string[]; revealed: number; visited: number; status: string; capReason: string | null; fault: string | null; cancelled: boolean } | null = null;
    const wait = (ms: number) => ms > 0 ? new Promise<void>(resolve => setTimeout(resolve, ms)) : Promise.resolve();
    const fits = (pattern: string, name: string) => new RegExp('^' + pattern.split('').map(c => c === '*' ? '.*' : c === '?' ? '.' : c.replace(/[.+^${}()|[\]\\]/g, '\\$&')).join('') + '$', 'su').test(name);
    const startSearch = (identity: SearchIdentity, root: string, query: string, exclude: string[]) => {
      const lower = query.toLowerCase(), wild = /[*?]/.test(query), excluded = new Set(exclude.map(name => name.toLowerCase()));
      const base = norm(root);
      const matches: Row[] = [], paths: string[] = [];
      let visited = 0, capReason: string | null = null;
      const under = [...folders.values()].filter(folder => norm(folder.path) === base || norm(folder.path).startsWith(base + '\\'))
        .sort((a, b) => a.path.split('\\').length - b.path.split('\\').length || (a.path < b.path ? -1 : 1));
      walk: for (const folder of under) {
        const relative = folder.path.slice(root.replace(/\\+$/, '').length + 1);
        if (relative && relative.split('\\').some(part => excluded.has(part.toLowerCase()))) continue;
        for (const row of folder.rows) {
          if (row.kind === 'folder' && excluded.has(row.name.toLowerCase())) continue;
          if (visited >= search.visitedLimit) { capReason = 'visited_limit'; break walk; }
          visited++;
          if (!(wild ? fits(lower, row.name.toLowerCase()) : row.name.toLowerCase().includes(lower))) continue;
          if (matches.length >= search.resultLimit) { capReason = 'result_limit'; break walk; }
          matches.push(row); paths.push(relative ? `${relative}\\${row.name}` : row.name);
        }
      }
      const fault = options.search?.faults?.[query] ?? null;
      current = { identity, matches, paths, revealed: 0, visited, status: fault ? 'error' : capReason ? 'capped' : 'complete', capReason: fault ? null : capReason, fault, cancelled: false };
    };
    const searchReply = (identity: SearchIdentity, offset: number) => {
      const state = current;
      if (!state || state.identity.searchId !== identity.searchId || state.identity.generation !== identity.generation) throw { code: 'stale_request' };
      const done = state.revealed >= state.matches.length;
      const status = state.cancelled ? 'cancelled' : done ? state.status : 'running';
      const items = state.matches.slice(offset, Math.min(state.revealed, offset + 256)).map((row, index) => ({ id: `r-${offset + index}`, name: row.name, path: state.paths[offset + index], kind: row.kind, modifiedAtMs: row.modifiedAtMs, sizeBytes: row.sizeBytes }));
      return { identity, batch: { offset, items, total: state.revealed, visited: done ? state.visited : Math.min(state.visited, Math.ceil(state.visited * (state.revealed / Math.max(1, state.matches.length)))),
        skippedDirectories: search.skippedDirectories, status, capReason: status === 'capped' ? state.capReason : null, fault: status === 'error' ? state.fault : null } };
    };

    const release = options.release ?? { version: '2.0.0', releaseDate: '2026-12-10' };
    let maximized = options.maximized ?? false;
    internals.invoke = async (command, args) => {
      calls.push({ command, args: structuredClone(args ?? {}) });
      if (command === 'release_info' && release !== 'unavailable') return release;
      if ((command === 'set_window_project' || command === 'set_window_theme' || command === 'show_window_menu') && options.windowCommands !== false) return null;
      if (command.startsWith('plugin:window|') && options.windowCommands !== false) {
        if (command === 'plugin:window|is_maximized') return maximized;
        if (command === 'plugin:window|toggle_maximize') {
          maximized = !maximized;
          // Tauri sends the resize after the window has changed.
          setTimeout(() => (Reflect.get(window, 'p3Emit') as ((event: string, payload: unknown) => void) | undefined)?.('tauri://resize', { width: 1, height: 1 }), 10);
        }
        return null;
      }
      if (command === 'start_name_search' || command === 'read_name_search' || command === 'cancel_name_search') {
        const request = args.request as { identity: SearchIdentity; root: string; query: string; exclude?: string[]; offset: number };
        if (command === 'cancel_name_search') { if (current && current.identity.generation === request.identity.generation) current.cancelled = true; return null; }
        if (command === 'start_name_search') {
          if (request.identity.generation <= searchGeneration) throw { code: 'stale_request' };
          searchGeneration = request.identity.generation;
          startSearch(request.identity, request.root, request.query, request.exclude ?? []);
          const late = options.search?.startDelayMs?.[request.query];
          if (late !== undefined && current) {
            // A late answer is a whole, valid reply of its own search: the page must drop it because a newer search has started.
            current.revealed = Math.min(current.matches.length, 256);
            const reply = searchReply(request.identity, 0);
            await wait(late);
            return reply;
          }
          await wait(search.delayMs);
          return searchReply(request.identity, 0);
        }
        await wait(search.delayMs);
        const state = current as typeof current;
        if (state && state.identity.generation === request.identity.generation && !state.cancelled && !(search.held && state.revealed > 0)) state.revealed = Math.min(state.matches.length, state.revealed + search.step);
        return searchReply(request.identity, request.offset);
      }
      if (command === 'cancel_tree_read' || command === 'close_tree') return null;
      if (command === 'read_tree_folder') {
        const { identity, path } = args.request as { identity: unknown; path: string };
        const fault = options.treeFaults?.[path];
        if (fault === 'never') return new Promise(() => {});
        if (fault) throw { code: fault };
        const folder = folders.get(norm(path));
        if (!folder) throw { code: 'not_found' };
        const names = folder.rows.filter(row => row.kind === 'folder').map(row => row.name).sort((a, b) => a.toLowerCase() < b.toLowerCase() ? -1 : 1);
        return { identity, folders: names.slice(0, 10_000), capped: names.length > 10_000 };
      }
      const identity = args?.identity as Identity | undefined;
      if (command === 'start_listing') {
        const folder = folders.get(norm(String(args.path)));
        if (folder && identity) {
          const listing = { source: [...folder.rows], rows: shown(folder.rows, args.view as View), revision: 1 };
          listings.set(identity.requestId, listing);
          return batch(identity, listing, 0);
        }
      }
      const listing = identity ? listings.get(identity.requestId) : undefined;
      if (listing && identity) {
        if (command === 'read_listing') return batch(identity, listing, Number(args.offset ?? 0));
        if (command === 'set_listing_view') { listing.rows = shown(listing.source, args.view as View); listing.revision++; return batch(identity, listing, 0); }
        if (command === 'cancel_listing') { listings.delete(identity.requestId); return null; }
        if (command === 'locate_entry') { const index = listing.rows.findIndex(row => row.id === args.entryId); return { identity, revision: listing.revision, index: index < 0 ? null : index }; }
        if (command === 'sync_listing') return { identity, revision: listing.revision, total: listing.rows.length, applied: 0, fullReason: 'not_tracked' };
        if (command === 'activate_entry') {
          const row = listing.rows.find(item => item.id === args.entryId);
          const folder = [...folders.values()].find(item => item.rows === listing.source || item.rows.some(entry => entry === row));
          if (row?.kind === 'folder' && folder) return { identity, kind: 'folder', path: `${folder.path}\\${row.name}` };
          return { identity, kind: 'file', path: null };
        }
      }
      return base(command, args);
    };
    Object.assign(window, { featureCalls: calls, featureSetFolder: setFolder, featureSearchGoesOn: () => { search.held = false; } });
  }, options);
}

/** The requests of one command the page has sent so far. */
export const featureCalls = (page: Page, command: string) => page.evaluate(command =>
  (Reflect.get(window, 'featureCalls') as FeatureCall[]).filter(call => call.command === command).map(call => call.args), command);
/** Replaces a folder's entries; the next read of the folder lists them. */
export const setFeatureFolder = (page: Page, path: string, folder: FeatureFolder) => page.evaluate(([path, folder]) =>
  (Reflect.get(window, 'featureSetFolder') as (path: string, folder: unknown) => void)(path as string, folder), [path, folder] as const);
/** Lets a `held` search reveal the rest. */
export const searchGoesOn = (page: Page) => page.evaluate(() => (Reflect.get(window, 'featureSearchGoesOn') as () => void)());
