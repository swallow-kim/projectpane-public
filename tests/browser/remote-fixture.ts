import { expect, type Page } from '@playwright/test';
import type { Entry } from '../../src/shared/contracts';
import type { ServerJob, ServerOutcomePage } from '../../src/features/operations/server-job-client';
import type { TransferItems, TransferPlan } from '../../src/shared/remote-files-ipc';
import type { SearchBatch } from '../../src/shared/search-contracts';
import type { EditView, LostEdit } from '../../src/shared/remote-edit-ipc';
import type { ServerRow } from '../../src/shared/remote-ipc';
import { entryIdForName } from '../../src/features/explorer/navigation';

// Servers over SSH, layered over the project fixture (install that one first).
// The app hides them behind REMOTE_SERVERS, which is on here.

/** One question of a login, as `login_prompts` gives it, without what every question has. */
export type RemoteQuestion = { readonly kind: 'host_key'; readonly host: string; readonly algorithm: string; readonly fingerprint: string }
  | { readonly kind: 'password'; readonly refused?: RefusedAnswer; readonly text?: string }
  | { readonly kind: 'passphrase'; readonly file: string; readonly refused?: RefusedAnswer }
  | { readonly kind: 'other'; readonly refused?: boolean; readonly text?: string };
/** The answer before, which did not work. */
type RefusedAnswer = { readonly stored: boolean; readonly save: boolean };
/** What the next login asks, and how it ends: with a fault, or connected. With `late` only when `endLogin` says so. */
export type RemoteLogin = { readonly asks?: readonly RemoteQuestion[]; readonly fault?: string; readonly notStored?: boolean; readonly late?: boolean };
export type RemoteCall = readonly [command: string, args?: Record<string, unknown>];
export type RemoteOutcome = ServerOutcomePage['items'][number];
/** A file on a server that is edited. What is left out is as for one that was just opened. */
export type RemoteEdit = Pick<EditView, 'path'> & Partial<EditView>;
export type RemoteWorld = {
  /** The list. What is left out is as for a host of the ssh config that is not connected. */
  readonly list?: readonly (Pick<ServerRow, 'name'> & Partial<ServerRow>)[];
  /** What the folders hold, such as `{ 'sftp://test-server/': [remoteFolder('srv')] }`. */
  readonly folders?: Readonly<Record<string, readonly Entry[]>>;
  /** The favorite folders on servers. */
  readonly favorites?: readonly { readonly name: string; readonly path: string }[];
  /** The list only comes with `showList`. */
  readonly slowList?: boolean;
  /** Where a server opens, if not at its top. */
  readonly starts?: Readonly<Record<string, string>>;
  /** Why a login without the person does not work. It works for the other servers. */
  readonly silent?: Readonly<Record<string, string>>;
  /** Jobs that go on already. What is left out is as for one that has just begun. */
  readonly jobs?: readonly (Pick<ServerJob, 'id' | 'kind'> & Partial<ServerJob>)[];
  /** Files that are edited already, or that the run before has left. */
  readonly edits?: readonly RemoteEdit[];
  /** Files that the run before has left without anything written down about them. */
  readonly lost?: readonly LostEdit[];
  /** A file was edited before on this PC, and nothing of it is left. */
  readonly edited?: boolean;
  /** Folders that a tree only learns a part of. */
  readonly partly?: readonly string[];
  /** Folders that may be entered, but not listed. */
  readonly closed?: readonly string[];
  /** A search goes on until `endSearch`, and tells so many more matches each time that it is asked. Without it each tells all at once. */
  readonly searchStep?: number;
  /** Commands that fail from the beginning. */
  readonly faults?: Readonly<Record<string, string>>;
};

const remoteEntry = (name: string, kind: Entry['kind'], mode: number, more: Partial<NonNullable<Entry['remote']>>): Entry => ({ id: entryIdForName(name, 'sftp://test-server/'), name, kind,
  sizeBytes: kind === 'file' ? 12 : null, modifiedAtMs: 0, remote: { mode, link: false, locked: false, ...more } });
export const remoteFile = (name: string, mode = 0o644, more: Partial<NonNullable<Entry['remote']>> = {}) => remoteEntry(name, 'file', mode, more);
export const remoteFolder = (name: string, mode = 0o755, more: Partial<NonNullable<Entry['remote']>> = {}) => remoteEntry(name, 'folder', mode, more);

export async function installRemote(page: Page, { servers = true, ...world }: { readonly servers?: boolean } & RemoteWorld = {}) {
  if (servers) await page.route('**/src/shared/features.ts', route => route.fulfill({ contentType: 'text/javascript', body: 'export const REMOTE_SERVERS = true;' }));
  await page.addInitScript(({ list = [], folders = {}, favorites = [], slowList = false, starts = {}, silent = {}, jobs = [], edits = [], lost = [], edited = edits.length + lost.length > 0, partly = [], closed = [], searchStep, faults = {} }: RemoteWorld) => {
    type Open = { prompt: Record<string, unknown>; answer: (answer: string | null) => void };
    type Row = { -readonly [K in keyof ServerRow]: ServerRow[K] };
    type Job = { -readonly [K in keyof ServerJob]: ServerJob[K] };
    type Edit = { -readonly [K in keyof EditView]: EditView[K] };
    type Identity = { pane: number; requestId: string };
    type Listing = { identity: Identity; path: string; entries: readonly Entry[]; revision: number };
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: Record<string, unknown>) => Promise<unknown> };
    const previous = bridge.invoke;
    const calls: [string, Record<string, unknown>?][] = [];
    const refused: string[] = [];
    const copied: string[] = [];
    const open: Open[] = [];
    const rows: Row[] = list.map(row => ({ saved: null, state: 'idle', fault: null, savedLogin: false, ...row }));
    const newJob = (job: Pick<ServerJob, 'id' | 'kind'> & Partial<ServerJob>): Job => ({ projectId: null, status: 'running', counts: { changed: 0, skipped: 0, failed: 0, unknown: 0 }, rootsTotal: 1, rootsCompleted: 0, outcomeCount: 0, journalSaved: true, bytesCopied: 0, bytesFound: 0, scanComplete: true, entriesRemoved: 0, server: 'test-server', unseen: false, waits: false, ...job });
    let editIds = 0;
    const newEdit = (edit: RemoteEdit): Edit => ({ id: `edit-${++editIds}`, to: null, state: { kind: 'watching' }, uploadedAtMs: null, opened: { size: 12, mtime: 1_798_700_000 }, mine: { size: 12, modifiedMs: 1_798_700_000_000 }, unsent: false, held: false, broken: false, leftover: edit.state?.kind === 'leftover', version: '12 1', ...edit });
    const state = { calls, refused, copied, login: {} as { asks?: Record<string, unknown>[]; fault?: string; notStored?: boolean; late?: boolean }, faults: { ...faults } as Record<string, string | undefined>, end: () => { /* No late login yet. */ },
      rows, folders: { ...folders }, favorites: [...favorites], starts, silent: { ...silent } as Record<string, string | undefined>, changed: () => changed(), showList: () => { /* Not held. */ },
      reading: undefined as Promise<void> | undefined, search: undefined as { identity: unknown; items: unknown[]; visited: number; told: number; end: Partial<SearchBatch> | null } | undefined,
      jobs: jobs.map(newJob), outcomes: {} as Record<string, RemoteOutcome[] | undefined>, plan: {} as Partial<TransferPlan>, planning: undefined as Promise<void> | undefined, picked: null as string | null, endJobs: (more: Partial<Job>) => endJobs(more),
      edits: edits.map(newEdit), lost: [...lost], edited, addEdit: (edit: RemoteEdit) => { state.edits.push(newEdit(edit)); tellEdits(); } };
    const held = slowList ? new Promise<void>(resolve => { state.showList = resolve; }) : undefined;
    Object.assign(window, { remote: state });
    // The real clipboard is neither read nor written.
    Object.defineProperty(navigator, 'clipboard', { value: { writeText: async (text: string) => { if (state.faults.clipboard) throw new Error('refused'); copied.push(text); } } });
    let ids = 0;
    const changed = () => (Reflect.get(window, 'p3Emit') as (event: string, payload: unknown) => void)('projectpane-remote', null);
    const end = () => { while (open.length) open.shift()!.answer(null); changed(); };
    const logIn = async (server: { name: string; user: string; host: string }) => {
      const { asks = [], late } = state.login;
      for (const ask of asks) {
        const answer = await new Promise<string | null>(resolve => {
          open.push({ answer: resolve, prompt: { id: `question-${++ids}`, server: server.name, address: `${server.user}@${server.host}`, text: 'Password: ', ...(ask.kind === 'host_key' ? {} : { refused: ask.kind === 'other' ? false : null }), ...ask } });
          changed();
        });
        if (answer === null) throw { code: 'cancelled' };
      }
      if (late) await new Promise<void>(resolve => { state.end = resolve; });
      const { fault, notStored = false } = state.login;
      if (fault) throw { code: fault };
      return { notStored };
    };
    const known = (name: string) => { const row = rows.find(row => row.name === name); if (!row) throw { code: 'not_found' }; return row; };
    const logins = new Map<string, Promise<{ notStored: boolean }>>();
    // One login at a time for a server. Whoever comes later waits for it.
    const enter = (row: Row, login: () => Promise<{ notStored: boolean }>) => {
      const running = logins.get(row.name) ?? begin(row, login).finally(() => logins.delete(row.name));
      logins.set(row.name, running);
      return running;
    };
    const begin = async (row: Row, login: () => Promise<{ notStored: boolean }>) => {
      if (row.state === 'connected') return { notStored: false };
      const before = row.state === 'lost' ? 'lost' : 'idle';
      Object.assign(row, { state: 'connecting', fault: null }); changed();
      try {
        const note = await login();
        // Somebody has disconnected it meanwhile.
        if (row.state !== 'connecting') throw { code: 'cancelled' };
        row.state = 'connected';
        return note;
      } catch (error) {
        const { code } = error as { code: string };
        if (row.state === 'connecting') Object.assign(row, { state: before, fault: code === 'cancelled' ? 'login_needed' : code });
        throw error;
      } finally { changed(); }
    };
    const silently = (row: Row) => enter(row, async () => { const fault = state.silent[row.name]; if (fault) throw { code: fault }; return { notStored: false }; });
    // As the core: a pane has one listing, and the one before of the same folder until the new one is there.
    const listings: Listing[] = [];
    const page = ({ identity, entries, revision }: Listing, offset: number) => ({ identity, batch: { offset, entries: entries.slice(offset, offset + 64), total: entries.length, revision, complete: true, capped: false, capReason: null, snapshotBytes: 0 } });
    const serverOf = (path: string) => path.slice('sftp://'.length).split('/')[0]!;
    const reach = async (path: string, again = false) => {
      const row = known(serverOf(path));
      if (row.state === 'connected') return;
      if (row.fault && !again) throw { code: row.fault };
      await silently(row);
    };
    const startListing = async ({ identity, path, again }: { identity: Identity; path: string; again?: boolean }) => {
      await reach(path, again);
      // It tells what is there when it is asked.
      const entries = state.folders[path];
      await state.reading;
      for (let index = listings.length - 1; index >= 0; index--) if (listings[index]!.identity.pane === identity.pane) listings.splice(index, 1);
      if (closed.includes(path)) throw { code: 'access_denied' };
      if (!entries) throw { code: 'not_found' };
      const listing = { identity, path, entries, revision: 1 };
      listings.push(listing);
      return page(listing, 0);
    };
    // As the core: what takes long is a job under the id that the window gives it, and what it changes is there when it ends.
    const plans = new Map<string, Job & { done: () => void }>(), ends = new Map<string, () => void>(), givenUp = new Set<string>();
    const tellJobs = () => (Reflect.get(window, 'p3Emit') as (event: string, payload: unknown) => void)('projectpane-copy-jobs', null);
    const beginJob = (job: Job, done: () => void) => {
      if (state.jobs.some(({ id }) => id === job.id)) throw { code: 'invalid_request' };
      if (givenUp.has(job.id)) throw { code: 'cancelled' };
      state.jobs.push(job); ends.set(job.id, done); tellJobs();
      return null;
    };
    const endJobs = (more: Partial<Job>) => {
      for (const job of state.jobs.filter(({ status }) => status === 'running')) {
        Object.assign(job, { status: 'succeeded', rootsCompleted: job.rootsTotal, counts: { ...job.counts, changed: job.rootsTotal }, bytesCopied: job.bytesFound }, more);
        if (job.status === 'succeeded') ends.get(job.id)?.();
      }
      tellJobs();
    };
    const isIn = (names: readonly string[]) => ({ name }: Entry) => names.includes(name);
    const change = (folder: string, entries: (before: readonly Entry[]) => readonly Entry[]) => { if (state.folders[folder]) state.folders[folder] = entries(state.folders[folder]); };
    const add = (folder: string, added: readonly Entry[]) => change(folder, before => [...before.filter(entry => !isIn(added.map(({ name }) => name))(entry)), ...added]);
    const planned = async ({ id, items, target }: { id: string; items: TransferItems; target: string }): Promise<TransferPlan> => {
      const capture = 'capture' in items ? (Reflect.get(window, 'p4CopyCaptures') as Map<string, { count: number; sealed: boolean }> | undefined)?.get(items.capture) : undefined;
      if ('capture' in items && !capture?.sealed) throw { code: 'stale_request' };
      const files = capture?.count ?? ('names' in items ? items.names.length : 0), there = target.startsWith('sftp://');
      const kind = 'capture' in items ? 'upload' : there ? 'server_copy' : 'download', server = serverOf('folder' in items && !there ? items.folder : target);
      plans.set(id, { ...newJob({ id, kind, server, rootsTotal: files, bytesFound: 12 * files }), done: () => { if ('folder' in items && there) add(target, state.folders[items.folder]?.filter(isIn(items.names)) ?? []); } });
      await state.planning;
      if (!plans.has(id)) throw { code: 'cancelled' };
      return { id, files, folders: 0, bytes: 12 * files, conflictCount: 0, conflicts: [], skippedCount: 0, ...state.plan };
    };
    const pathIn = (folder: string, name: string) => `${folder.replace(/\/$/, '')}/${name}`;
    // A tree reads the names of the folders.
    const readTree = async ({ identity, path }: { identity: unknown; path: string }) => {
      await reach(path);
      const entries = state.folders[path];
      await state.reading;
      if (closed.includes(path)) throw { code: 'access_denied' };
      if (!entries) throw { code: 'not_found' };
      return { identity, folders: entries.filter(({ kind, remote }) => kind === 'folder' && !remote?.locked).map(({ name }) => name).sort(), capped: partly.includes(path) };
    };
    // As the core: there is one search, and it can be read after its end.
    const searchPage = (offset: number) => {
      const { identity, items, visited, told, end } = state.search!, batch = { offset, items: items.slice(offset, told), total: Math.min(told, items.length), visited: Math.min(told, visited), skippedDirectories: 0, status: 'running', capReason: null, fault: null };
      return structuredClone({ identity, batch: end ? { ...batch, visited, status: 'complete', ...end } : batch });
    };
    const isSearched = (request: unknown) => state.search !== undefined && JSON.stringify((request as { identity: unknown }).identity) === JSON.stringify(state.search.identity);
    const startSearch = async ({ identity, root, query, exclude }: { identity: unknown; root: string; query: string; exclude: readonly string[] }) => {
      await reach(root);
      await state.reading;
      if (!state.folders[root]) throw { code: 'not_found' };
      const items: unknown[] = [], folders = [{ folder: root, below: '' }];
      let visited = 0;
      for (const { folder, below } of folders) for (const { id: entryId, name, kind, sizeBytes, modifiedAtMs, remote } of state.folders[folder] ?? []) {
        if (kind === 'folder' && exclude.includes(name.toLowerCase())) continue;
        visited += 1;
        if (kind === 'folder' && !remote?.link && !remote?.locked) folders.push({ folder: pathIn(folder, name), below: `${below}${name}/` });
        if (name.toLowerCase().includes(query.toLowerCase())) items.push({ id: `r-${items.length}`, name, path: below + name, kind: remote?.locked ? 'unknown' : kind, sizeBytes: remote?.locked ? null : sizeBytes, modifiedAtMs, entryId });
      }
      state.search = { identity, items, visited, told: searchStep ?? items.length, end: searchStep === undefined ? {} : null };
      return searchPage(0);
    };
    const isAllowed = (name: string) => name !== '' && !name.includes('/');
    const isTaken = (folder: string, name: string) => state.folders[folder]?.some(isIn([name])) ?? false;
    const onFiles = (command: string, args: Record<string, unknown>) => {
      const { id, folder, name, newName, target } = args as Record<string, string>, items = args.items as { folder: string; names: string[] };
      const job = (kind: ServerJob['kind'], done: () => void) => beginJob(newJob({ id: id!, kind, server: serverOf(items.folder), rootsTotal: items.names.length }), done);
      switch (command) {
        case 'plan_transfer': return planned(args as Parameters<typeof planned>[0]);
        case 'start_transfer': {
          const plan = plans.get(id!);
          if (!plan) throw { code: 'stale_request' };
          plans.delete(id!);
          const { done, ...job } = plan;
          return beginJob(job, done);
        }
        case 'cancel_transfer':
          // One that nobody knows yet can be a command that still comes.
          if (!plans.delete(id!) && !state.jobs.some(job => job.id === id)) givenUp.add(id!);
          for (const job of state.jobs) if (job.id === id && job.status === 'running') job.status = 'cancelled';
          tellJobs();
          return null;
        case 'list_transfers': return structuredClone(state.jobs);
        case 'read_transfer_outcomes': {
          const { offset, limit, filter, shown } = args as { offset: number; limit: number; filter: string; shown?: boolean }, all = state.outcomes[id!] ?? [];
          const kept = all.slice(offset).filter(({ status, reason }) => filter === 'all' || status !== 'changed' || reason !== null).slice(0, limit);
          const nextOffset = kept.length === limit ? all.indexOf(kept[limit - 1]!) + 1 : all.length;
          const job = state.jobs.find(job => job.id === id);
          if (shown && job?.unseen && kept.some(({ status, reason }) => status === 'unknown' || reason === 'partly_written' || reason === 'part_left')) { job.unseen = false; tellJobs(); }
          return { items: kept, nextOffset, done: nextOffset >= all.length };
        }
        case 'remote_create': {
          if (!isAllowed(name!)) throw { code: 'name_not_allowed' };
          if (isTaken(folder!, name!)) throw { code: 'destination_exists' };
          add(folder!, [entry(name!, args.kind as Entry['kind'])]);
          return pathIn(folder!, name!);
        }
        case 'remote_rename': {
          if (!isAllowed(newName!)) throw { code: 'name_not_allowed' };
          if (!isTaken(folder!, name!)) throw { code: 'not_found' };
          if (isTaken(folder!, newName!)) throw { code: 'destination_exists' };
          change(folder!, before => before.map(entry => entry.name === name ? { ...entry, name: newName!, id: idOf(newName!) } : entry));
          return pathIn(folder!, newName!);
        }
        case 'remote_move': return job('server_move', () => { const moved = state.folders[items.folder]?.filter(isIn(items.names)) ?? []; change(items.folder, before => before.filter(entry => !moved.includes(entry))); add(target!, moved); });
        case 'remote_delete': return job('server_delete', () => change(items.folder, before => before.filter(entry => !isIn(items.names)(entry))));
        default: {
          const { set, clear } = args.change as { set: number; clear: number };
          return job('server_mode', () => change(items.folder, before => before.map(entry => isIn(items.names)(entry) ? { ...entry, remote: { ...entry.remote!, mode: entry.remote!.mode & ~clear | set } } : entry)));
        }
      }
    };
    const tellEdits = () => (Reflect.get(window, 'p3Emit') as (event: string, payload: unknown) => void)('projectpane-edits', null);
    // As the core: one copy for each file, and one that the run before has left ends with its upload.
    const onEdits = (command: string, args: Record<string, unknown>) => {
      if (command === 'list_edits') return state.edited ? structuredClone({ edits: state.edits, lost: state.lost }) : null;
      if (command === 'begin_edit') {
        const known = state.edits.find(({ path }) => path === args.path), edit = known ?? newEdit({ path: args.path as string });
        state.edited = true;
        if (!known) { state.edits.push(edit); tellEdits(); }
        return structuredClone(edit);
      }
      const isIt = ({ id }: { readonly id: string }) => id === args.id, one = [...state.edits, ...state.lost].find(isIt);
      if (!one || (command === 'discard_edit' && one.version !== args.version)) throw { code: 'stale_request' };
      const end = () => { state.edits = state.edits.filter(edit => !isIt(edit)); state.lost = state.lost.filter(file => !isIt(file)); };
      switch (command) {
        case 'upload_edit':
        case 'resolve_edit': {
          const edit = one as Edit;
          if (args.answer === 'new_name') edit.path = edit.path.replace(/(\.[^./]*)?$/, `${args.language === 'ko' ? ' (내 수정본)' : ' (my changes)'}$1`);
          if (edit.leftover) end();
          else Object.assign(edit, { state: { kind: 'watching' }, unsent: false, broken: false, uploadedAtMs: (edit.uploadedAtMs ?? 1_798_700_000_000) + 60_000 });
          break;
        }
        case 'cancel_edit_opening':
          if ((one as Edit).state.kind !== 'opening') throw { code: 'stale_request' };
          end();
          break;
        case 'finish_edit':
        case 'discard_edit': end(); break;
        // An editor is opened, and nothing is another than before.
        default: return null;
      }
      tellEdits();
      return null;
    };
    const idOf = (name: string) => `r-${[...new TextEncoder().encode(name)].map(byte => byte.toString(16).padStart(2, '0')).join('')}`;
    const entry = (name: string, kind: Entry['kind']): Entry => ({ id: idOf(name), name, kind, sizeBytes: kind === 'file' ? 0 : null, modifiedAtMs: 0, remote: { mode: kind === 'file' ? 0o644 : 0o755, link: false, locked: false } });
    const fileCommands = ['plan_transfer', 'start_transfer', 'cancel_transfer', 'list_transfers', 'read_transfer_outcomes', 'remote_create', 'remote_rename', 'remote_move', 'remote_delete', 'remote_set_mode'];
    const editCommands = ['begin_edit', 'cancel_edit_opening', 'list_edits', 'reopen_edit', 'resolve_edit', 'compare_edit', 'upload_edit', 'finish_edit', 'discard_edit'];
    bridge.invoke = async (command, args = {}) => {
      if (command === 'start_listing' && String(args.path).startsWith('sftp://')) { calls.push([command, structuredClone(args)]); return startListing(args as Parameters<typeof startListing>[0]); }
      const { path: branch = '', root = '' } = (args.request ?? {}) as { path?: string; root?: string };
      if ((command === 'read_tree_folder' && branch.startsWith('sftp://')) || (command === 'start_name_search' && root.startsWith('sftp://'))) {
        calls.push([command, structuredClone(args)]);
        if (state.faults[command]) throw { code: state.faults[command] };
        return branch ? readTree(args.request as Parameters<typeof readTree>[0]) : startSearch(args.request as Parameters<typeof startSearch>[0]);
      }
      if (['read_name_search', 'cancel_name_search'].includes(command) && isSearched(args.request)) {
        calls.push([command, structuredClone(args)]);
        if (command === 'cancel_name_search') { state.search = undefined; return null; }
        const { offset } = args.request as { offset: number };
        // Nothing more is found after its end.
        if (!state.search!.end && offset >= state.search!.told) state.search!.told += searchStep!;
        return searchPage(offset);
      }
      const place = listings.findIndex(({ identity }) => identity.requestId === (args.identity as Identity | undefined)?.requestId), shown = listings[place];
      if (shown) switch (command) {
        case 'read_listing': return page(shown, (args.offset as number | null) ?? 0);
        case 'cancel_listing': listings.splice(place, 1); return null;
        case 'set_listing_view': {
          const view = args.view as { filter: string; direction: string };
          const entries = state.folders[shown.path]!.filter(({ name }) => name.toLowerCase().includes(view.filter.toLowerCase()));
          Object.assign(shown, { entries: view.direction === 'desc' ? [...entries].reverse() : entries, revision: shown.revision + 1 });
          return page(shown, 0);
        }
        case 'activate_entry': {
          const entry = shown.entries.find(({ id }) => id === args.entryId), fault = state.faults[command] ?? (entry?.remote?.locked ? 'invalid_path' : entry?.kind === 'link' ? 'not_found' : entry?.kind === 'unknown' ? 'special_file' : undefined);
          if (fault) throw { code: fault };
          return { identity: shown.identity, kind: entry!.kind, path: `${shown.path.replace(/\/$/, '')}/${entry!.name}` };
        }
        case 'locate_entry': { if (state.faults[command]) throw { code: state.faults[command] }; const index = shown.entries.findIndex(({ id }) => id === args.entryId); return { identity: shown.identity, revision: shown.revision, index: index < 0 ? null : index }; }
        default: refused.push(command); throw { code: 'unsupported_provider' };
      }
      const own = [...fileCommands, ...editCommands, 'list_servers', 'save_server', 'remove_server', 'connect_server', 'disconnect_server', 'server_start_folder', 'open_server_terminal', 'save_server_favorite', 'remove_server_favorite', 'set_server_tabs', 'forget_server_login', 'try_server', 'end_server_trial', 'login_prompts', 'answer_login_prompt', 'outdated_ssh_version', 'open_optional_features', 'pick_folder', 'pick_key_file'];
      if (!own.includes(command)) {
        // Neither Windows nor a document of a project knows such an address.
        if (JSON.stringify(args).includes('sftp://')) { refused.push(command); throw { code: 'unsupported_provider' }; }
        return previous(command, args);
      }
      calls.push([command, structuredClone(args)]);
      if (state.faults[command]) throw { code: state.faults[command] };
      if (fileCommands.includes(command)) return onFiles(command, args);
      if (editCommands.includes(command)) return onEdits(command, args);
      switch (command) {
        case 'login_prompts': return open.map(({ prompt }) => prompt);
        case 'answer_login_prompt': {
          const place = open.findIndex(({ prompt }) => prompt.id === args.id);
          if (place < 0) throw { code: 'stale_request' };
          open.splice(place, 1)[0].answer(args.answer as string | null);
          changed();
          return null;
        }
        case 'try_server': return logIn(args.server as { name: string; user: string; host: string });
        case 'end_server_trial': end(); return null;
        case 'list_servers': await held; return { servers: structuredClone(rows), favorites: structuredClone(state.favorites), fault: null };
        case 'save_server_favorite': {
          const favorite = args.favorite as { name: string; path: string }, old = state.favorites.findIndex(({ path }) => path === args.replaces);
          if (state.favorites.some(({ path }, index) => path === favorite.path && index !== old)) throw { code: 'destination_exists' };
          state.favorites.splice(old < 0 ? state.favorites.length : old, old < 0 ? 0 : 1, favorite);
          changed();
          return null;
        }
        case 'remove_server_favorite': state.favorites = state.favorites.filter(({ path }) => path !== args.path); changed(); return null;
        case 'connect_server': {
          const row = known(args.name as string);
          return args.how === 'silent' ? silently(row) : enter(row, () => logIn({ name: row.name, user: row.saved?.user ?? 'deploy', host: row.saved?.host ?? 'web.example.com' }));
        }
        case 'disconnect_server': Object.assign(known(args.name as string), { state: 'idle', fault: 'remote_disconnected' }); state.end(); end(); return null;
        case 'save_server': {
          const saved = args.server as NonNullable<ServerRow['saved']>, row = rows.find(row => row.name === saved.name);
          const login = (server: ServerRow['saved']) => server && JSON.stringify([server.host, server.port, server.user, server.auth]);
          if (!row) rows.unshift({ name: saved.name, saved, state: 'idle', fault: null, savedLogin: false });
          // As the core: the connection and the stored password are only for this login.
          else Object.assign(row, { saved }, login(row.saved) === login(saved) ? {} : { state: 'idle', fault: null, savedLogin: false });
          changed();
          return null;
        }
        case 'remove_server': rows.splice(rows.indexOf(known(args.name as string)), 1); changed(); return null;
        case 'server_start_folder': return state.starts[known(args.name as string).name] ?? `sftp://${args.name as string}/`;
        case 'outdated_ssh_version': return '7.7p1';
        case 'pick_key_file': return 'C:\\keys\\id_ed25519';
        case 'pick_folder': return state.picked;
        default: return null;
      }
    };
  }, world);
}

/** What the next logins ask and how they end. */
export const nextLogin = (page: Page, login: RemoteLogin) => page.evaluate(login => { Reflect.get(window, 'remote').login = login; }, login);
/** The login that is `late` ends now. */
export const endLogin = (page: Page, login: Pick<RemoteLogin, 'fault' | 'notStored'> = {}) => page.evaluate(login => { const remote = Reflect.get(window, 'remote'); remote.login = login; remote.end(); }, login);
/** The command fails with this code from now on, or works again. */
export const remoteFault = (page: Page, command: string, code?: string) => page.evaluate(([command, code]) => { Reflect.get(window, 'remote').faults[command!] = code; }, [command, code]);
/** The list that is `slowList` is there now. */
export const showList = (page: Page) => page.evaluate(() => Reflect.get(window, 'remote').showList());
/** Folders on servers wait from now on, once the server is connected, until `goOn`. */
export const holdReadings = (page: Page) => page.evaluate(() => { const remote = Reflect.get(window, 'remote'); remote.reading = new Promise<void>(resolve => { remote.goOn = resolve; }); });
export const goOn = (page: Page) => page.evaluate(() => { const remote = Reflect.get(window, 'remote'); remote.reading = undefined; remote.goOn(); });
const turnServer = (page: Page, name: string, state: ServerRow['state'], fault: ServerRow['fault']) => page.evaluate(([name, state, fault]) => {
  const remote = Reflect.get(window, 'remote');
  Object.assign(remote.rows.find((row: ServerRow) => row.name === name), { state, fault });
  remote.changed();
}, [name, state, fault] as const);
/** The connection to a server ends by itself. With a fault it waits for the person. */
export const loseServer = (page: Page, name: string, fault: ServerRow['fault'] = null) => turnServer(page, name, 'lost', fault);
/** The core has made another connection by itself, as it does for one on which nothing comes any more. */
export const serverIsBack = (page: Page, name: string) => turnServer(page, name, 'connected', null);
/** Whether, and why, a login without the person fails from now on. */
export const silentLogin = (page: Page, name: string, fault?: string) => page.evaluate(([name, fault]) => { Reflect.get(window, 'remote').silent[name!] = fault; }, [name, fault]);
/** Something else on the server has changed the folder, or removed it. */
export const changeFolder = (page: Page, path: string, entries?: readonly Entry[]) => page.evaluate(([path, entries]) => { Reflect.get(window, 'remote').folders[path] = entries; }, [path, entries] as const);
/** The folders on servers that were read, and whether that was to connect again. */
export const remoteReads = async (page: Page) => (await remoteCalls(page)).filter(([command]) => command === 'start_listing').map(([, args]) => [args?.path, args?.again === true]);
/** The folders on servers that a tree has read. */
export const treeReads = async (page: Page) => (await callsOf(page, 'read_tree_folder')).map(args => (args!.request as { path: string }).path);
/** The search of `searchStep` is over, with what it has told by now if that says so. */
export const endSearch = (page: Page, end: Partial<Pick<SearchBatch, 'status' | 'capReason' | 'fault' | 'skippedDirectories'>> = {}) => page.evaluate(end => {
  const { search } = Reflect.get(window, 'remote');
  if (!end.status || end.status === 'complete') search.told = search.items.length;
  search.end = end;
}, end);
/** The folders on servers that were searched, and for what. */
export const searches = async (page: Page) => (await callsOf(page, 'start_name_search')).map(args => args!.request as { root: string; query: string }).map(({ root, query }) => [root, query]);
/** For the end of each test: nothing was asked for a folder on a server that only works for folders of this PC. */
export const nothingRefused = async ({ page }: { readonly page: Page }) => { expect(await page.evaluate(() => Reflect.get(window, 'remote').refused as string[])).toEqual([]); };
/** The texts put on the clipboard by the window itself. */
export const copiedTexts = (page: Page): Promise<string[]> => page.evaluate(() => Reflect.get(window, 'remote').copied as string[]);
/** The calls of the commands for servers so far, without those that only read the questions, the jobs or the edits. */
export const remoteCalls = (page: Page): Promise<RemoteCall[]> => page.evaluate(() => (Reflect.get(window, 'remote').calls as RemoteCall[]).filter(([command]) => !['login_prompts', 'set_server_tabs', 'list_transfers', 'list_edits'].includes(command)));
/** What was asked with one command. */
export const callsOf = async (page: Page, command: string) => (await remoteCalls(page)).filter(([name]) => name === command).map(([, args]) => args);
/** Changes what the jobs that go on say of themselves. */
export const changeJobs = (page: Page, more: Partial<ServerJob>) => page.evaluate(more => { for (const job of Reflect.get(window, 'remote').jobs) if (job.status === 'running') Object.assign(job, more); (Reflect.get(window, 'p3Emit') as (event: string, payload: unknown) => void)('projectpane-copy-jobs', null); }, more);
/** The jobs that go on have done everything, or have ended as `more` says. */
export const endJobs = (page: Page, more: Partial<ServerJob> = {}) => page.evaluate(more => Reflect.get(window, 'remote').endJobs(more), more);
const setEdits = (page: Page, more: Partial<EditView>, path: string | undefined, isTold: boolean) => page.evaluate(([more, path, isTold]) => {
  for (const edit of Reflect.get(window, 'remote').edits) if (path === undefined || edit.path === path) Object.assign(edit, more);
  if (isTold) (Reflect.get(window, 'p3Emit') as (event: string, payload: unknown) => void)('projectpane-edits', null);
}, [more, path, isTold] as const);
/** Changes what the core says of the edited files, or of the one at `path`. */
export const changeEdits = (page: Page, more: Partial<EditView>, path?: string) => setEdits(page, more, path, true);
/** The same, and nobody has told the window yet. */
export const changeEditsUntold = (page: Page, more: Partial<EditView>, path?: string) => setEdits(page, more, path, false);
/** The core has found one more, such as a copy that an editor has made again. */
export const addEdit = (page: Page, edit: RemoteEdit) => page.evaluate(edit => Reflect.get(window, 'remote').addEdit(edit), edit);
/** Holds back the answers to `command` from now on, in turn. `answerNext` lets the oldest one go. */
export const holdAnswers = (page: Page, command: string) => page.evaluate(held => {
  const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> }, { invoke } = bridge;
  const waiting: (() => void)[] = [];
  Object.assign(window, { answerNext: () => waiting.shift()!(), heldBack: () => waiting.length });
  bridge.invoke = async (command, args) => {
    if (command === held) await new Promise<void>(answer => waiting.push(answer));
    return invoke(command, args);
  };
}, command);
export const answerNext = (page: Page) => page.evaluate(() => Reflect.get(window, 'answerNext')());
/** Gives the window the time to do something that it should not do. */
export const nothingComes = (page: Page) => page.evaluate(() => new Promise(done => setTimeout(done, 300)));
/** What became of the items of a job. */
export const jobOutcomes = (page: Page, id: string, outcomes: readonly RemoteOutcome[]) => page.evaluate(([id, outcomes]) => { Reflect.get(window, 'remote').outcomes[id] = outcomes; }, [id, outcomes] as const);
/** What the next plans find in the target folder: the names that are taken. */
export const takenNames = (page: Page, names: readonly string[], folder = false) => page.evaluate(([names, folder]) => { Reflect.get(window, 'remote').plan = { conflictCount: names.length, conflicts: names.slice(0, 100).map(name => ({ name, folder })) }; }, [names, folder] as const);
/** The Windows dialog for a folder is answered with `path` from now on; before, it is cancelled. */
export const pickedFolder = (page: Page, path: string | null) => page.evaluate(path => { Reflect.get(window, 'remote').picked = path; }, path);
/** Plans wait from now on until `endPlanning`. */
export const holdPlanning = (page: Page) => page.evaluate(() => { const remote = Reflect.get(window, 'remote'); remote.planning = new Promise<void>(resolve => { remote.endPlanning = resolve; }); });
export const endPlanning = (page: Page) => page.evaluate(() => { const remote = Reflect.get(window, 'remote'); remote.planning = undefined; remote.endPlanning(); });
/** What the core was told about the servers in tabs: those of the project on the screen, and of the other ones. */
export const serversInUse = (page: Page) => page.evaluate(() => (Reflect.get(window, 'remote').calls as RemoteCall[]).filter(([command]) => command === 'set_server_tabs').map(([, args]) => [args!.active, args!.parked]));
