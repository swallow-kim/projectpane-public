import { useSyncExternalStore } from 'react';
import { listen } from '@tauri-apps/api/event';
import { REMOTE_EVENT } from '../../shared/push-events';
import { IpcFault } from '../../shared/fault';
import { answerLoginPrompt, connectServer, loginPrompts, tryServer, type ConnectHow, type LoginPrompt, type SavedServer } from '../../shared/remote-ipc';
import { Followed } from './followed';
import { watchUse } from './watch-use';

export interface LoginService {
  listen(changed: () => void): Promise<unknown>;
  prompts(): Promise<readonly LoginPrompt[]>;
  answer(id: string, answer: string | null, save: boolean): Promise<void>;
}

const WAIT_MS = 100;

/**
 * What logins ask the person, one question at a time and the oldest first. It
 * does nothing before the first server is used. A question waits as long as the
 * window `isInUse` for something else: what is typed there would become a part
 * of the password, and Enter would send it. One of a login that `isUnwanted` by
 * now is cancelled and never shown.
 */
export class LoginQuestions {
  private open: readonly LoginPrompt[] = [];
  private shown: LoginPrompt | null = null;
  /** Answered here, but maybe still in a list that is on its way. */
  private readonly answered = new Set<string>();
  private readonly listeners = new Set<() => void>();
  private readonly followed: Followed<readonly LoginPrompt[]>;

  private waiting: ReturnType<typeof setTimeout> | null = null;

  constructor(private readonly service: LoginService, private readonly isInUse: () => boolean = () => false, private readonly isUnwanted: (server: string) => boolean = () => false) {
    this.followed = new Followed({ listen: changed => service.listen(changed), read: () => service.prompts() }, open => { this.open = open; this.show(); });
  }

  readonly current = (): LoginPrompt | null => this.shown;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  /** Resolves once questions are noticed. */
  start(): Promise<void> { return this.followed.start(); }

  /** Resolves after a reading that has begun after this call. */
  read(): Promise<void> { return this.followed.read(); }

  /** `null` cancels the login. The next question is shown at once. */
  async answer(id: string, answer: string | null, save: boolean): Promise<void> {
    this.answered.add(id);
    this.show();
    // A question whose answer did not arrive is still open, and shown again.
    await this.service.answer(id, answer, save).catch(() => undefined);
    await this.read();
    this.answered.delete(id);
    this.show();
  }

  /** Somebody does not want a login any more. */
  again(): void { this.show(); }

  private show(): void {
    for (const { id, server } of this.open) if (!this.answered.has(id) && this.isUnwanted(server)) {
      // It stays answered: nobody would notice whether that has arrived.
      this.answered.add(id);
      void this.service.answer(id, null, false).catch(() => undefined);
    }
    const next = this.open.find(prompt => !this.answered.has(prompt.id)) ?? null;
    if (next?.id === this.shown?.id) return;
    if (next && this.isInUse()) {
      this.waiting ??= setTimeout(() => { this.waiting = null; this.show(); }, WAIT_MS);
      this.put(null);
    } else this.put(next);
  }

  private put(question: LoginPrompt | null): void {
    if (question === this.shown) return;
    this.shown = question;
    for (const listener of [...this.listeners]) listener();
  }
}

/** The logins that may ask something, and what the person does meanwhile. `left` is aborted when whoever waits for one has gone. */
interface Asking { readonly server: string; readonly left?: AbortSignal }
const logins = new Set<Asking>();
let use: ReturnType<typeof watchUse> | null = null;
const again = () => loginQuestions.again();
async function asking<T>(login: Asking, run: () => Promise<T>): Promise<T> {
  use ??= watchUse({ own: '.login-dialog' });
  logins.add(login);
  login.left?.addEventListener('abort', again);
  try { return await run(); } finally {
    logins.delete(login);
    if (!logins.size) { use?.stop(); use = null; }
  }
}
/** The same login can be wanted from several places. */
const isUnwanted = (server: string) => {
  const those = [...logins].filter(login => login.server === server);
  return those.length > 0 && those.every(({ left }) => left?.aborted);
};

export const loginQuestions = new LoginQuestions({ listen: changed => listen(REMOTE_EVENT, changed), prompts: loginPrompts, answer: answerLoginPrompt }, () => use?.isInUse() ?? false, isUnwanted);

export function useLoginQuestion(): LoginPrompt | null {
  return useSyncExternalStore(loginQuestions.subscribe, loginQuestions.current, loginQuestions.current);
}

/** Connects to a server. What the login asks comes up in `LoginDialog`, as long as nobody has `left`. */
export async function connect(name: string, how: ConnectHow, left?: AbortSignal) {
  const login = async () => {
    await loginQuestions.start();
    if (left?.aborted) throw new IpcFault('cancelled');
    return connectServer(name, how);
  };
  return how === 'ask' ? asking({ server: name, left }, login) : login();
}

/** Logs in to a server that is not in the list yet, to see whether that works. */
export const tryLogin = (server: SavedServer, isWanted: () => boolean) => asking({ server: server.name }, async () => {
  await loginQuestions.start();
  // Nobody would end one that begins after it was stopped.
  if (!isWanted()) throw new IpcFault('cancelled');
  return tryServer(server);
});
