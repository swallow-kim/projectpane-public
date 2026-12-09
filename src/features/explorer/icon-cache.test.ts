import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createIconCache, iconKey, ICON_BATCH_MS } from './icon-cache';
import type { FileIcon } from '../../shared/icon-ipc';

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

const icon = (key: string): FileIcon => ({ key, typeName: `${key} type`, width: 1, height: 1, rgba: [1, 2, 3, 255] });
const toUrl = (value: FileIcon) => `url:${value.key}`;
const answer = vi.fn(async (keys: readonly string[]) => keys.map(icon));
beforeEach(() => { answer.mockClear(); });

describe('icon cache', () => {
  it('requests within 30 ms are sent together', async () => {
    const cache = createIconCache(answer, toUrl);
    cache.request('.txt');
    await vi.advanceTimersByTimeAsync(ICON_BATCH_MS - 1);
    cache.request('.md');
    expect(answer).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(answer).toHaveBeenCalledTimes(1);
    expect(answer).toHaveBeenCalledWith(['.txt', '.md']);
    expect(cache.get('.txt')).toEqual({ url: 'url:.txt', typeName: '.txt type' });
    expect(cache.get('.md')).toEqual({ url: 'url:.md', typeName: '.md type' });
  });

  it('a key is requested once', async () => {
    const cache = createIconCache(answer, toUrl);
    cache.request('.txt'); cache.request('.txt'); cache.request('.txt');
    await vi.advanceTimersByTimeAsync(ICON_BATCH_MS);
    expect(answer).toHaveBeenCalledTimes(1);
    expect(answer).toHaveBeenCalledWith(['.txt']);
    // Neither a cached key nor one still in flight is sent again.
    cache.request('.txt');
    await vi.advanceTimersByTimeAsync(ICON_BATCH_MS);
    expect(answer).toHaveBeenCalledTimes(1);
    let finish: ((icons: readonly FileIcon[]) => void) | undefined;
    const slow = vi.fn((_keys: readonly string[]) => new Promise<readonly FileIcon[]>(resolve => { finish = resolve; }));
    const pending = createIconCache(slow, toUrl);
    pending.request('.md');
    await vi.advanceTimersByTimeAsync(ICON_BATCH_MS);
    pending.request('.md');
    await vi.advanceTimersByTimeAsync(ICON_BATCH_MS);
    expect(slow).toHaveBeenCalledTimes(1);
    finish?.([icon('.md')]);
    await vi.advanceTimersByTimeAsync(0);
    expect(pending.get('.md')?.url).toBe('url:.md');
  });

  it('more than 64 keys are split', async () => {
    const cache = createIconCache(answer, toUrl, 512);
    const keys = Array.from({ length: 70 }, (_, index) => `.e${index}`);
    keys.forEach(key => cache.request(key));
    await vi.advanceTimersByTimeAsync(ICON_BATCH_MS);
    expect(answer).toHaveBeenCalledTimes(2);
    expect(answer.mock.calls[0]?.[0]).toEqual(keys.slice(0, 64));
    expect(answer.mock.calls[1]?.[0]).toEqual(keys.slice(64));
    expect(keys.every(key => cache.get(key) !== undefined)).toBe(true);
  });

  it('a failed key is not retried', async () => {
    const failing = vi.fn(async (_keys: readonly string[]): Promise<readonly FileIcon[]> => { throw new Error('unknown command'); });
    const cache = createIconCache(failing, toUrl);
    cache.request('.txt');
    await vi.advanceTimersByTimeAsync(ICON_BATCH_MS);
    expect(failing).toHaveBeenCalledTimes(1);
    cache.request('.txt');
    await vi.advanceTimersByTimeAsync(ICON_BATCH_MS * 4);
    expect(failing).toHaveBeenCalledTimes(1);
    expect(cache.get('.txt')).toBeUndefined();
  });

  it('marks keys the reply left out, and icons that cannot be drawn, as failed', async () => {
    const partial = vi.fn(async (_keys: readonly string[]) => [icon('.txt'), icon('.bad'), icon('.unasked')]);
    const cache = createIconCache(partial, value => { if (value.key === '.bad') throw new Error('no canvas'); return toUrl(value); });
    cache.request('.txt'); cache.request('.md'); cache.request('.bad');
    await vi.advanceTimersByTimeAsync(ICON_BATCH_MS);
    expect(cache.get('.txt')?.url).toBe('url:.txt');
    expect(cache.get('.md')).toBeUndefined();
    expect(cache.get('.bad')).toBeUndefined();
    expect(cache.get('.unasked')).toBeUndefined();
    cache.request('.md'); cache.request('.bad');
    await vi.advanceTimersByTimeAsync(ICON_BATCH_MS);
    expect(partial).toHaveBeenCalledTimes(1);
  });

  it('the cache evicts beyond its limit', async () => {
    const cache = createIconCache(answer, toUrl, 2);
    cache.request('.a'); cache.request('.b'); cache.request('.c');
    await vi.advanceTimersByTimeAsync(ICON_BATCH_MS);
    expect(cache.get('.a')).toBeUndefined();
    expect(cache.get('.b')?.url).toBe('url:.b');
    expect(cache.get('.c')?.url).toBe('url:.c');
  });

  it('tells subscribers once per arrived batch until they unsubscribe', async () => {
    const cache = createIconCache(answer, toUrl);
    const listener = vi.fn();
    const unsubscribe = cache.subscribe(listener);
    cache.request('.txt'); cache.request('.md');
    await vi.advanceTimersByTimeAsync(ICON_BATCH_MS);
    expect(listener).toHaveBeenCalledTimes(1);
    unsubscribe();
    cache.request('.pdf');
    await vi.advanceTimersByTimeAsync(ICON_BATCH_MS);
    expect(listener).toHaveBeenCalledTimes(1);
    expect(cache.get('.pdf')?.url).toBe('url:.pdf');
  });

  it('ignores keys that the body would reject', async () => {
    const cache = createIconCache(answer, toUrl);
    cache.request('../x'); cache.request('.한글'); cache.request('');
    await vi.advanceTimersByTimeAsync(ICON_BATCH_MS);
    expect(answer).not.toHaveBeenCalled();
  });
});

describe('iconKey', () => {
  it.each([
    ['folder', 'x', 'folder'],
    ['file', 'A.TXT', '.txt'],
    ['file', 'archive.tar.gz', '.gz'],
    ['file', 'README', null],
    ['file', '.gitignore', null],
    ['file', 'no-extension.', null],
    ['link', 'x.txt', null],
    ['unknown', 'x.txt', null],
    // Extensions the body would reject never become keys, so one name cannot fail a batch.
    ['file', '한글.한글', null],
    ['file', 'x.b c', null],
    ['file', `x.${'a'.repeat(33)}`, null],
    ['file', `x.${'a'.repeat(32)}`, `.${'a'.repeat(32)}`],
    ['file', 'x.a+b', null],
  ] as const)('(%s, %s) → %s', (kind, name, expected) => {
    expect(iconKey(kind, name)).toBe(expected);
  });
});
