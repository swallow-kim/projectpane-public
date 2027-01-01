import { beforeEach, expect, it, vi } from 'vitest';
import type { LoginPrompt } from '../../shared/remote-ipc';

// Who waits for a login that asks something. The desktop side is made up.
type Login = { readonly name: string; readonly end: () => void };
const core = vi.hoisted(() => ({ open: [] as LoginPrompt[], answers: [] as unknown[][], logins: [] as Login[], changed: () => { /* Nobody listens yet. */ }, read: Promise.resolve() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: async (_: string, changed: () => void) => { core.changed = changed; return () => { /* It is listened to until the end. */ }; } }));
vi.mock('./watch-use', () => ({ watchUse: () => ({ isInUse: () => false, stop: () => { /* Nothing goes on. */ } }) }));
vi.mock('../../shared/remote-ipc', () => ({
  loginPrompts: async () => { await core.read; return [...core.open]; },
  answerLoginPrompt: async (...answer: unknown[]) => { core.answers.push(answer); core.open = core.open.filter(({ id }) => id !== answer[0]); },
  connectServer: (name: string) => new Promise(resolve => { core.logins.push({ name, end: () => resolve({ notStored: false }) }); }),
}));

const question = (id: string, server = 'web'): LoginPrompt => ({ id, server, address: `deploy@${server}.example.com`, text: 'Password: ', kind: 'password', refused: null });
const settle = () => new Promise<void>(resolve => setTimeout(resolve, 0));
let client: typeof import('./remote-client');
const shown = () => client.loginQuestions.current()?.id ?? null;
const ask = async (...open: LoginPrompt[]) => { core.open = open; core.changed(); await settle(); };
beforeEach(async () => {
  Object.assign(core, { open: [], answers: [], logins: [], read: Promise.resolve() });
  vi.resetModules();
  client = await import('./remote-client');
});

it('a question goes away from the screen with the last one who waits for the login', async () => {
  const [tree, search] = [new AbortController(), new AbortController()];
  const both = [client.connect('web', 'ask', tree.signal), client.connect('web', 'ask', search.signal)];
  await settle();
  await ask(question('a'), question('b', 'other'));
  expect(shown()).toBe('a');
  tree.abort();
  expect([shown(), core.answers]).toEqual(['a', []]);
  search.abort();
  // Nobody here has asked for the other one, so it is not known that nobody waits for it.
  expect([shown(), core.answers]).toEqual(['b', [['a', null, false]]]);
  for (const { end } of core.logins) end();
  await Promise.all(both);
});

it('a question stays for a tab that waits for the same login', async () => {
  const search = new AbortController();
  const both = [client.connect('web', 'ask', search.signal), client.connect('web', 'ask')];
  await settle();
  search.abort();
  await ask(question('a'));
  expect([shown(), core.answers]).toEqual(['a', []]);
  // Once that one has ended there is nobody who has left it either.
  core.logins[0]!.end(); await both[0];
  await ask(question('a'));
  expect(shown()).toBe('a');
  core.logins[1]!.end(); await both[1];
});

it('a login that was left before it begins does not begin', async () => {
  let go = () => { /* It is set below. */ };
  core.read = new Promise(resolve => { go = resolve; });
  const gone = new AbortController();
  const login = client.connect('web', 'ask', gone.signal);
  gone.abort();
  go();
  await expect(login).rejects.toMatchObject({ code: 'cancelled' });
  expect(core.logins).toEqual([]);
});
