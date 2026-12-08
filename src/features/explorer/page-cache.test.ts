import { describe, expect, it } from 'vitest';
import { PageCache } from './page-cache';
import type { Entry } from '../../shared/contracts';

describe('page cache', () => {
  it('returns a stored page by its offset', () => {
    const cache = new PageCache();
    const entries: Entry[] = [{ id: 'a', name: 'a', kind: 'file', sizeBytes: 1, modifiedAtMs: null }];
    cache.put({ offset: 64, entries });
    expect(cache.page(64)).toBe(entries);
    expect(cache.page(0)).toBeUndefined();
  });
});
