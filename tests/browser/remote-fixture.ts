import type { Page } from '@playwright/test';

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

export async function installRemote(page: Page, { servers = true }: { readonly servers?: boolean } = {}) {
  if (servers) await page.route('**/src/shared/features.ts', route => route.fulfill({ contentType: 'text/javascript', body: 'export const REMOTE_SERVERS = true;' }));
  await page.addInitScript(() => {
    type Open = { prompt: Record<string, unknown>; answer: (answer: string | null) => void };
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: Record<string, unknown>) => Promise<unknown> };
    const previous = bridge.invoke;
    const calls: [string, Record<string, unknown>?][] = [];
    const open: Open[] = [];
    const state = { calls, login: {} as { asks?: Record<string, unknown>[]; fault?: string; notStored?: boolean; late?: boolean }, faults: {} as Record<string, string | undefined>, end: () => { /* No late login yet. */ } };
    Object.assign(window, { remote: state });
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
    bridge.invoke = async (command, args = {}) => {
      const own = ['list_servers', 'save_server', 'remove_server', 'connect_server', 'disconnect_server', 'set_server_tabs', 'forget_server_login', 'try_server', 'end_server_trial', 'login_prompts', 'answer_login_prompt', 'outdated_ssh_version', 'open_optional_features', 'pick_key_file'];
      if (!own.includes(command)) return previous(command, args);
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
        case 'list_servers': return { servers: [], fault: null };
        case 'outdated_ssh_version': return '7.7p1';
        case 'pick_key_file': return 'C:\\keys\\id_ed25519';
        default: return null;
      }
    };
  });
}

/** What the next logins ask and how they end. */
export const nextLogin = (page: Page, login: RemoteLogin) => page.evaluate(login => { Reflect.get(window, 'remote').login = login; }, login);
/** The login that is `late` ends now. */
export const endLogin = (page: Page, login: Pick<RemoteLogin, 'fault' | 'notStored'> = {}) => page.evaluate(login => { const remote = Reflect.get(window, 'remote'); remote.login = login; remote.end(); }, login);
/** The command fails with this code from now on, or works again. */
export const remoteFault = (page: Page, command: string, code?: string) => page.evaluate(([command, code]) => { Reflect.get(window, 'remote').faults[command!] = code; }, [command, code]);
/** The calls of the commands for servers so far, without those that only read the questions. */
export const remoteCalls = (page: Page): Promise<RemoteCall[]> => page.evaluate(() => (Reflect.get(window, 'remote').calls as RemoteCall[]).filter(([command]) => command !== 'login_prompts'));
