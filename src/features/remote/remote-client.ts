import { useSyncExternalStore } from 'react';
import { listen } from '@tauri-apps/api/event';
import { REMOTE_EVENT } from '../../shared/push-events';
import { IpcFault } from '../../shared/fault';
import { answerLoginPrompt, connectServer, loginPrompts, tryServer, type ConnectHow, type LoginPrompt, type SavedServer } from '../../shared/remote-ipc';

export interface LoginService {
  listen(changed: () => void): Promise<unknown>;
  prompts(): Promise<readonly LoginPrompt[]>;
  answer(id: string, answer: string | null, save: boolean): Promise<void>;
}

/**
 * What logins ask the person, one question at a time and the oldest first. It
 * does nothing before the first server is used.
 */
export class LoginQuestions {
  private open: readonly LoginPrompt[] = [];
  private shown: LoginPrompt | null = null;
  /** Answered here, but maybe still in a list that is on its way. */
  private readonly answered = new Set<string>();
  private readonly listeners = new Set<() => void>();
  private started: Promise<void> | null = null;
  private reading: Promise<void> | null = null;
  private next: Promise<void> | null = null;

  constructor(private readonly service: LoginService) {}

  readonly current = (): LoginPrompt | null => this.shown;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  /** Resolves once questions are noticed. */
  start(): Promise<void> {
    this.started ??= this.service.listen(() => { void this.read(); }).then(() => this.read(), error => {
      this.started = null;
      throw error;
    });
    return this.started;
  }

  /** Resolves after a reading that has begun after this call. */
  read(): Promise<void> {
    if (this.reading) {
      this.next ??= this.reading.then(() => { this.next = null; return this.read(); });
      return this.next;
    }
    this.reading = this.service.prompts().then(open => { this.open = open; }, () => { /* The next change reads again. */ })
      .then(() => { this.reading = null; this.show(); });
    return this.reading;
  }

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

  private show(): void {
    const next = this.open.find(prompt => !this.answered.has(prompt.id)) ?? null;
    if (next?.id === this.shown?.id) return;
    this.shown = next;
    for (const listener of [...this.listeners]) listener();
  }
}

export const loginQuestions = new LoginQuestions({ listen: changed => listen(REMOTE_EVENT, changed), prompts: loginPrompts, answer: answerLoginPrompt });

export function useLoginQuestion(): LoginPrompt | null {
  return useSyncExternalStore(loginQuestions.subscribe, loginQuestions.current, loginQuestions.current);
}

/** Connects to a server. What the login asks comes up in `LoginDialog`. */
export async function connect(name: string, how: ConnectHow) {
  await loginQuestions.start();
  return connectServer(name, how);
}

/** Logs in to a server that is not in the list yet, to see whether that works. */
export async function tryLogin(server: SavedServer, isWanted: () => boolean) {
  await loginQuestions.start();
  // Nobody would end one that begins after it was stopped.
  if (!isWanted()) throw new IpcFault('cancelled');
  return tryServer(server);
}
