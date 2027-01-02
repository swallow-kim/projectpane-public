import { describe, expect, it, vi } from 'vitest';
import type { LoginPrompt } from '../../shared/remote-ipc';
import { LoginQuestions, type LoginService } from './remote-client';

const question = (id: string): LoginPrompt => ({ id, server: 'test-server', address: 'deploy@web.example.com', text: 'Password: ', kind: 'password', refused: null });
const settle = () => new Promise<void>(resolve => setTimeout(resolve, 0));

/** The desktop side: `open` are the questions that are not answered yet. */
function desk(...open: LoginPrompt[]) {
  let changed = () => { /* Nobody listens yet. */ };
  const state = { open, answers: [] as unknown[][], inUse: false, unwanted: [] as string[] };
  const service = {
    listen: vi.fn(async (handler: () => void) => { changed = handler; }),
    prompts: vi.fn(async (): Promise<readonly LoginPrompt[]> => [...state.open]),
    answer: vi.fn(async (id: string, answer: string | null, save: boolean) => {
      state.answers.push([id, answer, save]);
      state.open = state.open.filter(prompt => prompt.id !== id);
    }),
  } satisfies LoginService;
  const questions = new LoginQuestions(service, () => state.inUse, server => state.unwanted.includes(server));
  return { state, service, questions, shown: () => questions.current()?.id ?? null, change: (...now: LoginPrompt[]) => { state.open = now; changed(); } };
}

describe('the questions of logins', () => {
  it('shows them one after another, the oldest first', async () => {
    const { questions, state, shown, change } = desk(question('a'));
    await questions.start();
    expect(shown()).toBe('a');
    change(question('a'), question('b'));
    await settle();
    expect(shown()).toBe('a');
    const sending = questions.answer('a', 'secret', true);
    // Without a wait for the desktop side.
    expect(shown()).toBe('b');
    await sending;
    expect(shown()).toBe('b');
    await questions.answer('b', null, false);
    expect(shown()).toBeNull();
    expect(state.answers).toEqual([['a', 'secret', true], ['b', null, false]]);
  });

  it('takes a question away when its login has ended', async () => {
    const { questions, shown, change } = desk(question('a'));
    await questions.start();
    change();
    await settle();
    expect(shown()).toBeNull();
  });

  it('does not show an answered question again because of an older reading', async () => {
    const { questions, service, shown } = desk(question('a'));
    await questions.start();
    const arrive: ((prompts: readonly LoginPrompt[]) => void)[] = [];
    const slow = () => new Promise<readonly LoginPrompt[]>(resolve => { arrive.push(resolve); });
    service.prompts.mockImplementationOnce(slow).mockImplementationOnce(slow);
    void questions.read();
    const sending = questions.answer('a', 'secret', false);
    await settle();
    arrive[0]([question('a')]);
    await settle();
    // The older reading is here, and the one after the answer is still on its way.
    expect(arrive).toHaveLength(2);
    expect(shown()).toBeNull();
    arrive[1]([]);
    await sending;
    expect(shown()).toBeNull();
  });

  it('shows a question again when the answer did not arrive', async () => {
    const { questions, service, shown } = desk(question('a'));
    await questions.start();
    service.answer.mockRejectedValueOnce(new Error('lost'));
    await questions.answer('a', 'secret', false);
    expect(shown()).toBe('a');
  });

  it('reads once more when something changes during a reading', async () => {
    const { questions, service, shown, change } = desk();
    await questions.start();
    service.prompts.mockClear();
    change(question('a')); change(question('b')); change(question('c'));
    await settle();
    expect(shown()).toBe('c');
    expect(service.prompts).toHaveBeenCalledTimes(2);
  });

  it('keeps the question on the screen when a reading fails', async () => {
    const { questions, service, shown } = desk(question('a'));
    await questions.start();
    service.prompts.mockRejectedValueOnce(new Error('lost'));
    await questions.read();
    expect(shown()).toBe('a');
  });

  it('does nothing before the first server is used, and listens once', async () => {
    const { questions, service } = desk();
    const listener = vi.fn();
    const stop = questions.subscribe(listener);
    await settle();
    expect(service.listen).not.toHaveBeenCalled();
    expect(service.prompts).not.toHaveBeenCalled();
    await Promise.all([questions.start(), questions.start()]);
    expect(service.listen).toHaveBeenCalledTimes(1);
    stop();
  });

  it('can be started again after it failed', async () => {
    const { questions, service, shown } = desk(question('a'));
    service.listen.mockRejectedValueOnce(new Error('refused'));
    await expect(questions.start()).rejects.toThrow('refused');
    await questions.start();
    expect(shown()).toBe('a');
  });

  it('tells who watches when the question changes, and only then', async () => {
    const { questions, change } = desk(question('a'));
    const listener = vi.fn();
    const stop = questions.subscribe(listener);
    await questions.start();
    expect(listener).toHaveBeenCalledTimes(1);
    const shown = questions.current();
    change(question('a'), question('b'));
    await settle();
    expect(listener).toHaveBeenCalledTimes(1);
    expect(questions.current()).toBe(shown);
    stop();
    change();
    await settle();
    expect(listener).toHaveBeenCalledTimes(1);
  });
});

describe('a question that comes while somebody does something else', () => {
  it('waits until that is over', async () => {
    const { questions, state, shown } = desk(question('a'));
    state.inUse = true;
    await questions.start();
    expect(shown()).toBeNull();
    state.inUse = false;
    await vi.waitFor(() => expect(shown()).toBe('a'));
  });

  it('keeps its place once it is on the screen, and the next one waits', async () => {
    const { questions, state, shown, change } = desk(question('a'));
    await questions.start();
    state.inUse = true;
    change(question('a'), question('b'));
    await settle();
    expect(shown()).toBe('a');
    change(question('b'));
    await settle();
    expect(shown()).toBeNull();
    state.inUse = false;
    await vi.waitFor(() => expect(shown()).toBe('b'));
  });

  it('does not come any more when its login has ended meanwhile', async () => {
    const { questions, state, shown, change } = desk(question('a'));
    const listener = vi.fn();
    questions.subscribe(listener);
    state.inUse = true;
    await questions.start();
    change();
    await settle();
    state.inUse = false;
    await new Promise(resolve => setTimeout(resolve, 250));
    expect(shown()).toBeNull();
    expect(listener).not.toHaveBeenCalled();
  });
});

describe('a question of a login that nobody waits for any more', () => {
  const other = { ...question('b'), server: 'other-server' };

  it('is cancelled without a word, and another one is shown', async () => {
    const { questions, state, service, shown } = desk(question('a'), other, question('c'));
    const listener = vi.fn();
    questions.subscribe(listener);
    state.unwanted = ['test-server'];
    await questions.start();
    expect(shown()).toBe('b');
    await settle();
    expect(listener).toHaveBeenCalledTimes(1);
    expect(state.answers).toEqual([['a', null, false], ['c', null, false]]);
    await questions.read();
    expect(service.answer).toHaveBeenCalledTimes(2);
  });

  it('goes away when it waits for its turn, or is on the screen', async () => {
    for (const inUse of [true, false]) {
      const { questions, state, shown } = desk(question('a'));
      state.inUse = inUse;
      await questions.start();
      expect(shown()).toBe(inUse ? null : 'a');
      state.unwanted = ['test-server'];
      questions.again();
      state.inUse = false;
      await new Promise(resolve => setTimeout(resolve, 150));
      expect([shown(), state.answers]).toEqual([null, [['a', null, false]]]);
    }
  });

  it('is not cancelled twice when that did not arrive', async () => {
    const { questions, state, service, shown } = desk(question('a'));
    state.unwanted = ['test-server'];
    service.answer.mockRejectedValue(new Error('lost'));
    await questions.start();
    for (let time = 0; time < 3; time++) { await questions.read(); await settle(); }
    expect([shown(), service.answer.mock.calls.length]).toEqual([null, 1]);
  });
});
