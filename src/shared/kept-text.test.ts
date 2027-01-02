import { beforeEach, expect, it, vi } from 'vitest';

// What one window remembers, so each test has a module of its own.
const stored = new Map<string, string>(), asked: string[] = [];
let isFull = false, tellOthers: () => void;
const change = (what: string, run: () => void) => { asked.push(what); if (isFull) throw new Error('full'); run(); };
async function open() {
  vi.resetModules();
  return import('./kept-text');
}
beforeEach(() => {
  stored.clear(); asked.length = 0; isFull = false;
  vi.stubGlobal('window', { addEventListener: (type: string, listener: () => void) => { if (type === 'storage') tellOthers = listener; } });
  vi.stubGlobal('localStorage', { getItem: (key: string) => { asked.push(`read ${key}`); return stored.get(key) ?? null; },
    setItem: (key: string, value: string) => change(`write ${key}`, () => stored.set(key, value)), removeItem: (key: string) => change(`remove ${key}`, () => stored.delete(key)) });
});

it('is read once, and written when it changes', async () => {
  const { keepText, keptText } = await open();
  stored.set('a', 'one');
  expect([keptText('a'), keptText('a'), keptText('b')]).toEqual(['one', 'one', '']);
  expect([keepText('a', 'one'), keepText('b', ''), keepText('a', 'two'), keepText('a', '')]).toEqual([true, true, true, true]);
  expect(asked).toEqual(['read a', 'read b', 'write a', 'remove a']);
  expect([keptText('a'), stored.size]).toEqual(['', 0]);
});

it('counts for this run when it could not be stored, and is stored with the next try', async () => {
  const { keepText, keptText } = await open();
  stored.set('a', 'one');
  isFull = true;
  expect([keepText('a', 'two'), keptText('a'), stored.get('a')]).toEqual([false, 'two', 'one']);
  // The same text again is no change, and is tried all the same.
  expect(keepText('a', 'two')).toBe(false);
  // Another window does not make this one forget what it alone knows.
  tellOthers();
  expect(keptText('a')).toBe('two');
  isFull = false;
  expect([keepText('a', 'two'), stored.get('a')]).toEqual([true, 'two']);
  asked.length = 0;
  expect([keepText('a', 'two'), asked]).toEqual([true, []]);
});

it('is read again when another window has changed something', async () => {
  const { keepText, keptText } = await open();
  keepText('a', 'one');
  stored.set('a', 'two');
  expect(keptText('a')).toBe('one');
  tellOthers();
  expect(keptText('a')).toBe('two');
  stored.delete('a');
  tellOthers();
  expect(keptText('a')).toBe('');
});
