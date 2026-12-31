import { expect, type Page } from '@playwright/test';
import type { Entry } from '../../src/shared/contracts';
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
};

const remoteEntry = (name: string, kind: Entry['kind'], mode: number, more: Partial<NonNullable<Entry['remote']>>): Entry => ({ id: entryIdForName(name, 'sftp://test-server/'), name, kind,
  sizeBytes: kind === 'file' ? 12 : null, modifiedAtMs: 0, remote: { mode, link: false, locked: false, ...more } });
export const remoteFile = (name: string, mode = 0o644, more: Partial<NonNullable<Entry['remote']>> = {}) => remoteEntry(name, 'file', mode, more);
export const remoteFolder = (name: string, mode = 0o755, more: Partial<NonNullable<Entry['remote']>> = {}) => remoteEntry(name, 'folder', mode, more);

export async function installRemote(page: Page, { servers = true, ...world }: { readonly servers?: boolean } & RemoteWorld = {}) {
  if (servers) await page.route('**/src/shared/features.ts', route => route.fulfill({ contentType: 'text/javascript', body: 'export const REMOTE_SERVERS = true;' }));
  await page.addInitScript(({ list = [], folders = {}, favorites = [], slowList = false, starts = {}, silent = {} }: RemoteWorld) => {
    type Open = { prompt: Record<string, unknown>; answer: (answer: string | null) => void };
    type Row = { -readonly [K in keyof ServerRow]: ServerRow[K] };
    type Identity = { pane: number; requestId: string };
    type Listing = { identity: Identity; path: string; entries: readonly Entry[]; revision: number };
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: Record<string, unknown>) => Promise<unknown> };
    const previous = bridge.invoke;
    const calls: [string, Record<string, unknown>?][] = [];
    const refused: string[] = [];
    const copied: string[] = [];
    const open: Open[] = [];
    const rows: Row[] = list.map(row => ({ saved: null, state: 'idle', fault: null, savedLogin: false, ...row }));
    const state = { calls, refused, copied, login: {} as { asks?: Record<string, unknown>[]; fault?: string; notStored?: boolean; late?: boolean }, faults: {} as Record<string, string | undefined>, end: () => { /* No late login yet. */ },
      rows, folders: { ...folders }, favorites: [...favorites], starts, silent: { ...silent } as Record<string, string | undefined>, changed: () => changed(), showList: () => { /* Not held. */ },
      reading: undefined as Promise<void> | undefined };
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
    const startListing = async ({ identity, path, again }: { identity: Identity; path: string; again?: boolean }) => {
      const row = known(path.slice('sftp://'.length).split('/')[0]!);
      if (row.state !== 'connected') {
        if (row.fault && !again) throw { code: row.fault };
        await silently(row);
      }
      await state.reading;
      const entries = state.folders[path];
      for (let index = listings.length - 1; index >= 0; index--) if (listings[index]!.identity.pane === identity.pane) listings.splice(index, 1);
      if (!entries) throw { code: 'not_found' };
      const listing = { identity, path, entries, revision: 1 };
      listings.push(listing);
      return page(listing, 0);
    };
    bridge.invoke = async (command, args = {}) => {
      if (command === 'start_listing' && String(args.path).startsWith('sftp://')) { calls.push([command, structuredClone(args)]); return startListing(args as Parameters<typeof startListing>[0]); }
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
          const entry = shown.entries.find(({ id }) => id === args.entryId), fault = state.faults[command] ?? (entry?.remote?.locked ? 'invalid_path' : entry?.kind !== 'folder' ? 'unsupported_provider' : undefined);
          if (fault) throw { code: fault };
          return { identity: shown.identity, kind: 'folder', path: `${shown.path.replace(/\/$/, '')}/${entry!.name}` };
        }
        case 'locate_entry': { const index = shown.entries.findIndex(({ id }) => id === args.entryId); return { identity: shown.identity, revision: shown.revision, index: index < 0 ? null : index }; }
        default: refused.push(command); throw { code: 'unsupported_provider' };
      }
      const own = ['list_servers', 'save_server', 'remove_server', 'connect_server', 'disconnect_server', 'server_start_folder', 'open_server_terminal', 'save_server_favorite', 'remove_server_favorite', 'set_server_tabs', 'forget_server_login', 'try_server', 'end_server_trial', 'login_prompts', 'answer_login_prompt', 'outdated_ssh_version', 'open_optional_features', 'pick_key_file'];
      if (!own.includes(command)) {
        // Neither Windows nor a document of a project knows such an address.
        if (JSON.stringify(args).includes('sftp://')) { refused.push(command); throw { code: 'unsupported_provider' }; }
        return previous(command, args);
      }
      calls.push([command, structuredClone(args)]);
      if (state.faults[command]) throw { code: state.faults[command] };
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
          if (row) row.saved = saved; else rows.unshift({ name: saved.name, saved, state: 'idle', fault: null, savedLogin: false });
          changed();
          return null;
        }
        case 'remove_server': rows.splice(rows.indexOf(known(args.name as string)), 1); changed(); return null;
        case 'server_start_folder': return state.starts[known(args.name as string).name] ?? `sftp://${args.name as string}/`;
        case 'outdated_ssh_version': return '7.7p1';
        case 'pick_key_file': return 'C:\\keys\\id_ed25519';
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
/** The connection to a server ends by itself. With a fault it waits for the person. */
export const loseServer = (page: Page, name: string, fault: ServerRow['fault'] = null) => page.evaluate(([name, fault]) => {
  const remote = Reflect.get(window, 'remote');
  Object.assign(remote.rows.find((row: ServerRow) => row.name === name), { state: 'lost', fault });
  remote.changed();
}, [name, fault] as const);
/** Whether, and why, a login without the person fails from now on. */
export const silentLogin = (page: Page, name: string, fault?: string) => page.evaluate(([name, fault]) => { Reflect.get(window, 'remote').silent[name!] = fault; }, [name, fault]);
/** Something else on the server has changed the folder, or removed it. */
export const changeFolder = (page: Page, path: string, entries?: readonly Entry[]) => page.evaluate(([path, entries]) => { Reflect.get(window, 'remote').folders[path] = entries; }, [path, entries] as const);
/** The folders on servers that were read, and whether that was to connect again. */
export const remoteReads = async (page: Page) => (await remoteCalls(page)).filter(([command]) => command === 'start_listing').map(([, args]) => [args?.path, args?.again === true]);
/** For the end of each test: nothing was asked for a folder on a server that only works for folders of this PC. */
export const nothingRefused = async ({ page }: { readonly page: Page }) => { expect(await page.evaluate(() => Reflect.get(window, 'remote').refused as string[])).toEqual([]); };
/** The texts put on the clipboard by the window itself. */
export const copiedTexts = (page: Page): Promise<string[]> => page.evaluate(() => Reflect.get(window, 'remote').copied as string[]);
/** The calls of the commands for servers so far, without those that only read the questions. */
export const remoteCalls = (page: Page): Promise<RemoteCall[]> => page.evaluate(() => (Reflect.get(window, 'remote').calls as RemoteCall[]).filter(([command]) => command !== 'login_prompts' && command !== 'set_server_tabs'));
/** What the core was told about the servers in tabs: those of the project on the screen, and of the other ones. */
export const serversInUse = (page: Page) => page.evaluate(() => (Reflect.get(window, 'remote').calls as RemoteCall[]).filter(([command]) => command === 'set_server_tabs').map(([, args]) => [args!.active, args!.parked]));
