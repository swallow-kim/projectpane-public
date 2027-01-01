import { describe, expect, it, vi } from 'vitest';
import { ListingController, type ListingSeed } from './listing';
import { PageCache } from './page-cache';
import { syntheticRow } from './synthetic';
import { CACHE_PAGES, PAGE_SIZE, parseIdentity, sameRequest, type Identity, type Reply, type SyncReply, type Transport } from '../../shared/contracts';
import { IpcFault, toFaultCode } from '../../shared/fault';
import { DEFAULT_VIEW } from '../../shared/listing-view';

const reply = (identity: Identity, name = 'file'): Reply => ({ identity, batch: { offset: 0, entries: [{ id: 'entry', name, kind: 'file', modifiedAtMs: null, sizeBytes: null }], total: 1, complete: true, capped: false, snapshotBytes: 256, capReason: null, revision: 0 } });
const settle = () => new Promise(resolve => setTimeout(resolve, 0));
describe('bounded listing state', () => {
  it('counts how many times the pane called api.start', async () => {
    const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(), start: vi.fn(async identity => reply(identity)), read: vi.fn(), cancel: vi.fn(async () => {}) };
    const listing = new ListingController(0, api, () => {});
    expect(listing.starts).toBe(0);
    listing.navigate('/one', 'tab-1'); await settle();
    listing.refresh('/one', 'tab-1'); await settle();
    expect(listing.starts).toBe(2);
    listing.dispose();
  });
  it('only captures file operation identity for the settled current tab and path', async () => {
    const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(), start: vi.fn(async identity => reply(identity)), read: vi.fn(), cancel: vi.fn(async () => {}) };
    const listing = new ListingController(0, api, () => {});
    expect(() => listing.operationIdentity('tab-1', '/one')).toThrow();
    listing.navigate('/one', 'tab-1'); await settle();
    expect(listing.operationIdentity('tab-1', '/one').tabId).toBe('tab-1');
    expect(() => listing.operationIdentity('tab-2', '/one')).toThrow();
    expect(() => listing.operationIdentity('tab-1', '/two')).toThrow();
    listing.state = { ...listing.state, viewPending: true };
    expect(() => listing.operationIdentity('tab-1', '/one')).toThrow();
    listing.dispose();
  });
  /** A folder of so many pages, and the requests for its rows. */
  const folderOf = (pages: number) => {
    const entries = Array.from({ length: PAGE_SIZE * pages }, (_, index) => ({ id: `entry-${index}`, name: `file-${index}`, kind: 'file' as const, modifiedAtMs: null, sizeBytes: null }));
    const page = (identity: Identity, offset: number): Reply => ({ identity, batch: { ...reply(identity).batch, offset, entries: entries.slice(offset, offset + PAGE_SIZE), total: entries.length } });
    const locate = vi.fn(async (identity: Identity, entryId: string) => { const index = entries.findIndex(entry => entry.id === entryId); return { identity, revision: 0, index: index < 0 ? null : index }; });
    const read = vi.fn(async (identity: Identity, offset: number | null) => page(identity, offset ?? 0));
    const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate, find: vi.fn(), activate: vi.fn(), start: vi.fn(async identity => page(identity, 0)), read, cancel: vi.fn(async () => {}) };
    return { entries, locate, read, listing: new ListingController(0, api, () => {}) };
  };
  it('tells whether every entry is still listed, asking less for many than one by one', async () => {
    const { entries, locate, read, listing } = folderOf(3);
    listing.navigate('/one', 'tab-1'); await settle();
    expect(await listing.listsAll(new Set())).toBe(true);
    expect(await listing.listsAll(new Set(['entry-1', 'entry-190']))).toBe(true);
    expect(await listing.listsAll(new Set(['entry-1', 'gone']))).toBe(false);
    expect(locate).toHaveBeenCalledTimes(4);
    read.mockClear();
    const all = entries.map(entry => entry.id);
    expect(await listing.listsAll(new Set(all))).toBe(true);
    expect(await listing.listsAll(new Set([...all.slice(1), 'gone']))).toBe(false);
    expect(locate).toHaveBeenCalledTimes(4);
    expect(read).toHaveBeenCalledTimes(6);
    listing.dispose();
  });
  it('finds entries that are not kept, asking less for many than one by one', async () => {
    const { entries, locate, read, listing } = folderOf(12);
    listing.navigate('/one', 'tab-1'); await settle();
    const kept = listing.cache.entries();
    expect(await listing.entriesOf(['entry-3', 'entry-1'])).toEqual([entries[3], entries[1]]);
    expect([locate.mock.calls.length, read.mock.calls.length]).toEqual([0, 0]);
    // Two of them are on one page.
    expect(await listing.entriesOf(['entry-700', 'entry-1', 'entry-701'])).toEqual([entries[700], entries[1], entries[701]]);
    expect([locate.mock.calls.length, read.mock.calls.length]).toEqual([2, 1]);
    const most = entries.slice(5).reverse();
    expect(await listing.entriesOf(most.map(entry => entry.id))).toEqual(most);
    expect([locate.mock.calls.length, read.mock.calls.length]).toEqual([2, 13]);
    // What is on the screen stays where it is.
    expect(listing.cache.entries()).toEqual(kept);
    listing.dispose();
  });
  it('does not take an entry for known that is not listed any more', async () => {
    const { entries, listing } = folderOf(12);
    const fault = (ids: readonly string[]) => listing.entriesOf(ids).then(() => null, toFaultCode);
    listing.navigate('/one', 'tab-1'); await settle();
    expect(await fault(['entry-1', 'gone'])).toBe('stale_request');
    expect(await fault([...entries.map(entry => entry.id), 'gone'])).toBe('stale_request');
    // The folder is read again meanwhile.
    for (const ids of [['entry-700'], entries.map(entry => entry.id)]) {
      const found = fault(ids);
      listing.refresh('/one', 'tab-1');
      expect(await found).toBe('stale_request');
      await settle();
      expect(listing.state.status).toBe('complete');
    }
    listing.dispose();
  });
  it('coalesces cancellation floods while retaining only the newest navigation', async () => {
    let finishStart: ((value: Reply) => void) | undefined;
    let firstIdentity: Identity | undefined;
    let finishCancel: (() => void) | undefined;
    const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(),
      start: vi.fn((identity, path) => path === '/first' ? new Promise<Reply>(resolve => { firstIdentity = identity; finishStart = resolve; }) : Promise.resolve(reply(identity, path))),
      read: vi.fn(),
      cancel: vi.fn(() => new Promise<void>(resolve => { finishCancel = resolve; })),
    };
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/first');
    for (let i = 0; i < 500; i++) listing.navigate(`/new-${i}`);
    expect(api.start).toHaveBeenCalledTimes(1);
    expect(api.cancel).toHaveBeenCalledTimes(1);
    if (!finishStart || !firstIdentity || !finishCancel) throw new Error('Missing pending operation');
    finishStart(reply(firstIdentity));
    await settle();
    expect(api.start).toHaveBeenCalledTimes(2);
    expect(listing.cache.row(0)?.name).toBe('/new-499');
    finishCancel();
    await settle();
    expect(api.cancel).toHaveBeenCalledTimes(2);
    finishCancel();
    await settle();
  });
  it('disposes without repainting or admitting new work after unmount', async () => {
    let finish: ((value: Reply) => void) | undefined;
    let request: Identity | undefined;
    const changed = vi.fn();
    const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(), start: vi.fn(identity => new Promise<Reply>(resolve => { request = identity; finish = resolve; })), read: vi.fn(), cancel: vi.fn(async () => {}) };
    const listing = new ListingController(0, api, changed);
    listing.navigate('/first');
    listing.dispose();
    const paints = changed.mock.calls.length;
    listing.navigate('/ignored'); listing.window(0, 100);
    if (!request || !finish) throw new Error('Missing pending listing');
    finish(reply(request)); await settle();
    expect(changed).toHaveBeenCalledTimes(paints);
    expect(api.start).toHaveBeenCalledTimes(1);
    expect(listing.cache.size).toBe(0);
  });
  it('surfaces a current cancellation failure without copying private rejection text', async () => {
    const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(), start: vi.fn(async identity => reply(identity)), read: vi.fn(), cancel: vi.fn(async () => { throw new Error('private-fixture-path'); }) };
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/first'); await settle();
    listing.stop(); await settle();
    expect(listing.state.status).toBe('error');
    expect(listing.state.error).toBe('ipc_error');
  });
  it('keeps display pages at 64 rows and checks partial-page completeness', () => {
    expect(PAGE_SIZE).toBe(64);
    const cache = new PageCache();
    cache.put({ offset: 0, entries: Array.from({ length: 256 }, (_, i) => syntheticRow(i)), total: 256, complete: false, capped: false, snapshotBytes: 25600, capReason: null, revision: 0 });
    expect(cache.row(63)?.id).toBe('synthetic-63');
    expect(cache.row(64)).toBeUndefined();
    cache.put({ offset: 64, entries: Array.from({ length: 10 }, (_, i) => syntheticRow(64 + i)), total: 74, complete: false, capped: false, snapshotBytes: 25600, capReason: null, revision: 0 });
    expect(cache.has(64, 10)).toBe(true);
    expect(cache.has(64, 64)).toBe(false);
  });
  it('fills four missing viewport pages and discards a late window after navigation', async () => {
    let finishWindow!: (value: Reply) => void;
    let pendingIdentity!: Identity;
    let defer = false;
    const page = (identity: Identity, offset: number): Reply => ({ identity, batch: { offset, entries: Array.from({ length: Math.min(64, 1001 - offset) }, (_, i) => syntheticRow(offset + i)), total: 1001, complete: true, capped: false, snapshotBytes: 256000, capReason: null, revision: 0 } });
    const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(),
      start: vi.fn(async identity => page(identity, 0)),
      read: vi.fn((identity, offset) => defer ? new Promise<Reply>(resolve => { finishWindow = resolve; pendingIdentity = identity; }) : Promise.resolve(page(identity, offset ?? 0))),
      cancel: vi.fn(async () => {}),
    };
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/A'); await settle();
    listing.window(64, 319); await settle();
    for (const row of [63, 64, 127, 128, 191, 192, 255, 256, 319]) expect(listing.cache.row(row)?.id).toBe(`synthetic-${row}`);
    expect(api.read).toHaveBeenCalledTimes(4);
    defer = true;
    listing.window(960, 1000);
    listing.navigate('/B');
    finishWindow(page(pendingIdentity, 960));
    await settle();
    expect(listing.cache.row(960)).toBeUndefined();
    expect(listing.cache.row(0)?.id).toBe('synthetic-0');
  });
  it('keeps at most eight pages and calculates synthetic rows on demand', () => {
    const cache = new PageCache();
    for (let i = 0; i < 40; i++) cache.put({ offset: i * PAGE_SIZE, entries: [syntheticRow(i)], total: 100_000, complete: false, capped: false, snapshotBytes: 8_100_000, capReason: null, revision: 0 });
    expect(cache.size).toBe(CACHE_PAGES);
    expect(cache.row(0)).toBeUndefined();
    expect(syntheticRow(99_999).id).toBe('synthetic-99999');
  });
  it('compares all identity fields, including tab and request', () => {
    const a = parseIdentity({ pane: 0, tabId: 'a', requestId: 'a', generation: 1 });
    expect(sameRequest(a, { ...a })).toBe(true);
    for (const b of [{ ...a, pane: 1 }, { ...a, tabId: 'b' }, { ...a, requestId: 'b' }, { ...a, generation: 2 }]) expect(sameRequest(a, parseIdentity(b))).toBe(false);
  });
  it('coalesces A→B→C and discards late A; idle tabs make no request', async () => {
    let finishA!: (value: Reply) => void;
    let idA!: Identity;
    const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(),
      start: vi.fn((identity: Identity, path: string) => path === '/A' ? new Promise<Reply>(resolve => { finishA = resolve; idA = identity; }) : Promise.resolve(reply(identity, path))),
      read: vi.fn(), cancel: vi.fn(async () => {}),
    };
    const listing = new ListingController(0, api, () => {});
    expect(api.start).not.toHaveBeenCalled();
    listing.navigate('/A'); listing.navigate('/B'); listing.navigate('/C');
    finishA(reply(idA, 'late-A'));
    await settle();
    expect(api.start).toHaveBeenCalledTimes(2);
    expect(listing.cache.row(0)?.name).toBe('/C');
    expect(listing.state.status).toBe('complete');
    listing.stop();
    expect(listing.cache.size).toBe(0);
  });
  it('settled is true at once when the listing is complete', async () => {
    const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(), start: vi.fn(async identity => reply(identity)), read: vi.fn(), cancel: vi.fn(async () => {}) };
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/one', 'tab-1'); await settle();
    expect(listing.state.status).toBe('complete');
    expect(await listing.settled(3000)).toBe(true);
    listing.dispose();
  });
  it('settled resolves true after a retained refresh swaps', async () => {
    let finish: ((value: Reply) => void) | undefined;
    let held: Identity | undefined;
    let hold = false;
    const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(),
      start: vi.fn(identity => hold ? new Promise<Reply>(resolve => { held = identity; finish = resolve; }) : Promise.resolve(reply(identity))),
      read: vi.fn(), cancel: vi.fn(async () => {}) };
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/one', 'tab-1'); await settle();
    hold = true;
    listing.refresh('/one', 'tab-1');
    expect(listing.state.refreshing).toBe(true);
    let verdict: boolean | undefined;
    void listing.settled(3000).then(value => { verdict = value; });
    await settle();
    expect(verdict).toBeUndefined();
    if (!finish || !held) throw new Error('Missing held refresh');
    finish(reply(held, 'fresh')); await settle();
    expect(listing.cache.row(0)?.name).toBe('fresh');
    expect(verdict).toBe(true);
    listing.dispose();
  });
  it('settled resolves false when the path changes', async () => {
    let finish: ((value: Reply) => void) | undefined;
    let held: Identity | undefined;
    const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(),
      start: vi.fn((identity, path) => path === '/one' ? new Promise<Reply>(resolve => { held = identity; finish = resolve; }) : Promise.resolve(reply(identity, path))),
      read: vi.fn(), cancel: vi.fn(async () => {}) };
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/one', 'tab-1');
    const verdict = listing.settled(3000);
    listing.navigate('/two', 'tab-1');
    expect(await verdict).toBe(false);
    if (finish && held) finish(reply(held));
    await settle();
    listing.dispose();
  });
  it('settled resolves false after the timeout', async () => {
    vi.useFakeTimers();
    try {
      const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(), start: vi.fn(() => new Promise<Reply>(() => {})), read: vi.fn(), cancel: vi.fn(async () => {}) };
      const listing = new ListingController(0, api, () => {});
      listing.navigate('/one', 'tab-1');
      let verdict: boolean | undefined;
      void listing.settled(3000).then(value => { verdict = value; });
      await vi.advanceTimersByTimeAsync(2999);
      expect(verdict).toBeUndefined();
      await vi.advanceTimersByTimeAsync(1);
      expect(verdict).toBe(false);
      listing.dispose();
    } finally { vi.useRealTimers(); }
  });
  it('does not resurrect a stopped tab after pending start resolves', async () => {
    let finish!: (value: Reply) => void;
    let id!: Identity;
    const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(), start: vi.fn((identity: Identity) => new Promise<Reply>(resolve => { id = identity; finish = resolve; })), read: vi.fn(), cancel: vi.fn(async () => {}) };
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/A'); listing.stop(); finish(reply(id)); await settle();
    expect(listing.state.status).toBe('idle');
    expect(listing.cache.size).toBe(0);
    expect(api.cancel).toHaveBeenCalledWith(id);
  });
});

// One page of a `total`-row folder whose rows are named `${prefix}-${index}`.
const rows = (identity: Identity, offset: number, total: number, prefix: string, complete = true): Reply => ({ identity, batch: {
  offset, total, revision: 0, complete, capped: false, capReason: null, snapshotBytes: total * 100,
  entries: Array.from({ length: Math.min(PAGE_SIZE, Math.max(0, total - offset)) }, (_, index) => ({ id: `${prefix}-${offset + index}`, name: `${prefix}-${offset + index}`, kind: 'file', sizeBytes: 1, modifiedAtMs: null })) } });
const seedOf = (offsets: readonly number[], total = 200, first = 70, last = 140): ListingSeed => ({ total, first, last,
  pages: offsets.map(offset => ({ offset, entries: rows(parseIdentity({ pane: 0, tabId: 't', requestId: 'r', generation: 1 }), offset, total, 'seed').batch.entries })) });
// Holds every start and read until the test answers it.
function heldListing() {
  const starts: { identity: Identity; answer: (value: Reply | Error) => void }[] = [];
  const reads: { identity: Identity; offset: number | null; answer: (value: Reply) => void }[] = [];
  const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(), cancel: vi.fn(async () => {}),
    start: vi.fn(identity => new Promise<Reply>((resolve, reject) => { starts.push({ identity, answer: value => value instanceof Error ? reject(value) : resolve(value) }); })),
    read: vi.fn((identity, offset) => new Promise<Reply>(resolve => { reads.push({ identity, offset, answer: resolve }); })) };
  return { api, starts, reads, listing: new ListingController(0, api, () => {}) };
}

describe('remembered rows', () => {
  it('snapshot returns the pages under the viewport', async () => {
    const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(), cancel: vi.fn(async () => {}),
      start: vi.fn(async identity => rows(identity, 0, 200, 'a')), read: vi.fn(async (identity, offset) => rows(identity, offset ?? 0, 200, 'a')) };
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/a', 'tab'); await settle();
    listing.window(70, 140); await settle();
    const seed = listing.snapshot();
    expect(seed?.pages.map(page => page.offset)).toEqual([64, 128]);
    expect(seed?.pages[0]?.entries[6]?.id).toBe('a-70');
    expect(seed).toMatchObject({ total: 200, first: 70, last: 140 });
    expect(listing.path).toBe('/a');
    expect(listing.tabId).toBe('tab');
    listing.stop();
    expect(listing.path).toBe('');
    expect(listing.tabId).toBeUndefined();
  });
  it('snapshot is null while loading or view pending', async () => {
    const { listing, starts } = heldListing();
    listing.navigate('/a', 'tab');
    expect(listing.snapshot()).toBeNull();
    starts[0]!.answer(rows(starts[0]!.identity, 0, 50, 'a')); await settle();
    expect(listing.snapshot()).not.toBeNull();
    void listing.setView(DEFAULT_VIEW).catch(() => {});
    expect(listing.snapshot()).toBeNull();
    listing.dispose();
  });
  it('snapshot is null while a refresh waits to swap', async () => {
    const { listing, starts } = heldListing();
    listing.navigate('/a', 'tab');
    starts[0]!.answer(rows(starts[0]!.identity, 0, 50, 'a')); await settle();
    listing.refresh('/a', 'tab');
    expect(listing.snapshot()).toBeNull();
    listing.dispose();
  });
  it('a seeded navigation shows seed rows before the first reply', () => {
    const { listing } = heldListing();
    listing.navigate('/a', 'tab', DEFAULT_VIEW, seedOf([64, 128]));
    expect(listing.cache.row(64)?.id).toBe('seed-64');
    expect(listing.state).toMatchObject({ status: 'loading', total: 200, refreshing: true, seeded: true });
    listing.dispose();
  });
  it('a seeded navigation swaps to the real listing when it completes', async () => {
    const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(), cancel: vi.fn(async () => {}),
      start: vi.fn(async identity => rows(identity, 0, 200, 'new')), read: vi.fn(async (identity, offset) => rows(identity, offset ?? 0, 200, 'new')) };
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/a', 'tab', DEFAULT_VIEW, seedOf([64, 128])); await settle();
    expect(listing.cache.row(0)?.id).toBe('new-0');
    expect(listing.cache.row(64)?.id).toBe('new-64');
    expect(listing.state).toMatchObject({ status: 'complete', total: 200 });
    expect(listing.state.refreshing).toBeUndefined();
    expect(listing.state.seeded).toBeUndefined();
    listing.dispose();
  });
  it('a seeded navigation that fails clears the seed rows', async () => {
    const { listing, starts } = heldListing();
    listing.navigate('/a', 'tab', DEFAULT_VIEW, seedOf([64, 128]));
    starts[0]!.answer(Object.assign(new Error('gone'), { code: 'not_found' })); await settle();
    expect(listing.cache.row(64)).toBeUndefined();
    expect(listing.state.status).toBe('error');
    expect(listing.state.seeded).toBeUndefined();
    listing.dispose();
  });
  it('a seeded navigation swaps only after the seed pages are ready', async () => {
    const { listing, starts, reads } = heldListing();
    listing.navigate('/a', 'tab', DEFAULT_VIEW, seedOf([64, 128]));
    listing.window(0, 20);
    starts[0]!.answer(rows(starts[0]!.identity, 0, 200, 'new')); await settle();
    expect(listing.cache.row(64)?.id).toBe('seed-64');
    expect(listing.state.seeded).toBe(true);
    expect(reads.map(read => read.offset)).toEqual([64]);
    reads[0]!.answer(rows(reads[0]!.identity, 64, 200, 'new')); await settle();
    expect(listing.state.seeded).toBe(true);
    expect(reads.map(read => read.offset)).toEqual([64, 128]);
    reads[1]!.answer(rows(reads[1]!.identity, 128, 200, 'new')); await settle();
    expect(listing.cache.row(64)?.id).toBe('new-64');
    expect(listing.cache.row(0)?.id).toBe('new-0');
    expect(listing.state.seeded).toBeUndefined();
    expect(listing.state.refreshing).toBeUndefined();
    listing.dispose();
  });
  it('a seeded navigation of a shorter folder skips pages past its end', async () => {
    const { listing, starts, reads } = heldListing();
    listing.navigate('/a', 'tab', DEFAULT_VIEW, seedOf([64, 128]));
    starts[0]!.answer(rows(starts[0]!.identity, 0, 70, 'new')); await settle();
    expect(reads.map(read => read.offset)).toEqual([64]);
    reads[0]!.answer(rows(reads[0]!.identity, 64, 70, 'new')); await settle();
    expect(reads.map(read => read.offset)).toEqual([64]);
    expect(listing.state).toMatchObject({ status: 'complete', total: 70 });
    expect(listing.state.seeded).toBeUndefined();
    expect(listing.cache.row(69)?.id).toBe('new-69');
    listing.dispose();
  });
  it('a seeded navigation falls back to progressive loading when the first reply is incomplete', async () => {
    const { listing, starts } = heldListing();
    listing.navigate('/a', 'tab', DEFAULT_VIEW, seedOf([64, 128]));
    starts[0]!.answer(rows(starts[0]!.identity, 0, 64, 'new', false)); await settle();
    expect(listing.state.seeded).toBeUndefined();
    expect(listing.state.refreshing).toBeUndefined();
    expect(listing.state).toMatchObject({ status: 'loading', total: 64 });
    expect(listing.cache.row(0)?.id).toBe('new-0');
    expect(listing.cache.row(64)).toBeUndefined();
    listing.dispose();
  });
});

describe('syncing a watched listing', () => {
  const path = '/watched', tab = 'tab-sync';
  const page = (identity: Identity, total: number, revision: number, prefix: string, complete = true): Reply => ({ identity, batch: {
    offset: 0, entries: Array.from({ length: Math.min(total, PAGE_SIZE) }, (_, i) => ({ id: `${prefix}-${i}`, name: `${prefix}-${i}`, kind: 'file' as const, modifiedAtMs: null, sizeBytes: null })),
    total, complete, capped: false, snapshotBytes: 256, capReason: null, revision } });
  const syncAnswer = (identity: Identity, over: Partial<SyncReply> = {}): SyncReply => ({ identity, revision: 3, total: 4, applied: 1, fullReason: null, ...over });
  function syncing(over: (identity: Identity) => Partial<SyncReply> = () => ({})) {
    const reads: { identity: Identity; offset: number | null; answer: (value: Reply) => void }[] = [];
    const api = { setView: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(), read: vi.fn(), cancel: vi.fn(async () => {}),
      start: vi.fn(async (identity: Identity, _path?: string, _view?: unknown, _track?: boolean) => page(identity, 3, 2, 'old')),
      sync: vi.fn(async (identity: Identity) => syncAnswer(identity, over(identity))),
    } satisfies Transport;
    api.read.mockImplementation((identity: Identity, offset: number | null) => new Promise<Reply>(resolve => { reads.push({ identity, offset, answer: value => resolve(value) }); }));
    const changed = vi.fn();
    const listing = new ListingController(0, api as Transport, changed);
    return { api, listing, reads, changed };
  }
  it('applied sync swaps in the new revision only after the visible pages are ready', async () => {
    const { api, listing, reads } = syncing();
    listing.navigate(path, tab); await settle();
    expect(listing.state).toMatchObject({ status: 'complete', revision: 2, total: 3 });
    const pending = listing.sync(path, tab, DEFAULT_VIEW);
    await settle();
    expect(api.sync).toHaveBeenCalledTimes(1);
    expect(reads.map(read => read.offset)).toEqual([0]);
    expect(listing.state.refreshing).toBe(true);
    expect(listing.cache.row(0)?.id).toBe('old-0');
    expect(listing.state.revision).toBe(2);
    reads[0]!.answer(page(reads[0]!.identity, 4, 3, 'new')); await settle();
    expect(await pending).toBe('applied');
    expect(listing.state).toMatchObject({ status: 'complete', revision: 3, total: 4 });
    expect(listing.state.refreshing).toBeUndefined();
    expect(listing.cache.row(0)?.id).toBe('new-0');
    expect(listing.cache.row(3)?.id).toBe('new-3');
    listing.dispose();
  });
  it('a full reason falls back to a retained refresh', async () => {
    const { api, listing } = syncing(() => ({ fullReason: 'overflow', applied: 0 }));
    listing.navigate(path, tab); await settle();
    api.start.mockImplementationOnce(() => new Promise<Reply>(() => {}));
    expect(await listing.sync(path, tab, DEFAULT_VIEW)).toBe('full');
    expect(api.start).toHaveBeenCalledTimes(2);
    expect(listing.state.refreshing).toBe(true);
    expect(listing.cache.row(0)?.id).toBe('old-0');
    listing.dispose();
  });
  it('unchanged sync does not repaint', async () => {
    const { api, listing, changed } = syncing(identity => ({ identity, revision: 2, total: 3, applied: 0 }));
    listing.navigate(path, tab); await settle();
    const paints = changed.mock.calls.length;
    expect(await listing.sync(path, tab, DEFAULT_VIEW)).toBe('unchanged');
    expect(api.sync).toHaveBeenCalledTimes(1);
    expect(api.read).not.toHaveBeenCalled();
    expect(changed).toHaveBeenCalledTimes(paints);
    listing.dispose();
  });
  it('sync_is_busy_while_a_view_change_is_pending', async () => {
    const { api, listing } = syncing();
    listing.navigate(path, tab); await settle();
    api.setView.mockImplementation(() => new Promise<Reply>(() => {}));
    void listing.setView(DEFAULT_VIEW).catch(() => {});
    await settle();
    expect(listing.state.viewPending).toBe(true);
    expect(await listing.sync(path, tab, DEFAULT_VIEW)).toBe('busy');
    expect(api.sync).not.toHaveBeenCalled();
    listing.dispose();
  });
  it('sync is busy while a listing is loading or being replaced', async () => {
    const { api, listing } = syncing();
    api.start.mockImplementationOnce(() => new Promise<Reply>(() => {}));
    listing.navigate(path, tab); await settle();
    expect(listing.state.status).toBe('loading');
    expect(await listing.sync(path, tab, DEFAULT_VIEW)).toBe('busy');
    listing.dispose();
    const second = syncing();
    second.listing.navigate(path, tab); await settle();
    second.api.start.mockImplementationOnce(() => new Promise<Reply>(() => {}));
    second.listing.refresh(path, tab);
    expect(await second.listing.sync(path, tab, DEFAULT_VIEW)).toBe('busy');
    expect(await second.listing.sync('/other', tab, DEFAULT_VIEW)).toBe('busy');
    expect(await second.listing.sync(path, 'other-tab', DEFAULT_VIEW)).toBe('busy');
    expect(second.api.sync).not.toHaveBeenCalled();
    second.listing.dispose();
  });
  it('an errored listing is read again by sync and a replacement in progress stays busy', async () => {
    const { api, listing } = syncing();
    api.start.mockImplementationOnce(async () => { throw new IpcFault('ipc_error'); });
    listing.navigate(path, tab); await settle();
    expect(listing.state.status).toBe('error');
    expect(await listing.sync(path, tab, DEFAULT_VIEW)).toBe('full');
    expect(api.start).toHaveBeenCalledTimes(2);
    expect(api.sync).not.toHaveBeenCalled();
    await settle();
    expect(listing.state.status).toBe('complete');
    api.start.mockImplementationOnce(() => new Promise<Reply>(() => {}));
    listing.refresh(path, tab);
    expect(await listing.sync(path, tab, DEFAULT_VIEW)).toBe('busy');
    expect(api.start).toHaveBeenCalledTimes(3);
    listing.dispose();
  });
  it('an answer for another request is busy and a failed sync falls back to a refresh', async () => {
    const stale = syncing(identity => ({ identity: parseIdentity({ ...identity, requestId: crypto.randomUUID() }) }));
    stale.listing.navigate(path, tab); await settle();
    expect(await stale.listing.sync(path, tab, DEFAULT_VIEW)).toBe('busy');
    stale.listing.dispose();
    const failing = syncing();
    failing.listing.navigate(path, tab); await settle();
    failing.api.sync.mockRejectedValueOnce(new IpcFault('ipc_error'));
    expect(await failing.listing.sync(path, tab, DEFAULT_VIEW)).toBe('full');
    expect(failing.api.start).toHaveBeenCalledTimes(2);
    failing.listing.dispose();
  });
  const deferred = () => { let resolve!: (value: SyncReply) => void; const promise = new Promise<SyncReply>(r => { resolve = r; }); return { promise, resolve }; };
  it('a full-read answer that arrives during a view change is kept for the next sync', async () => {
    const { api, listing } = syncing();
    listing.navigate(path, tab); await settle();
    const held = deferred();
    api.sync.mockImplementationOnce(() => held.promise);
    const first = listing.sync(path, tab, DEFAULT_VIEW);
    await settle();
    let finishView: ((value: Reply) => void) | undefined;
    api.setView.mockImplementation((identity: Identity) => new Promise<Reply>(resolve => { finishView = value => resolve(value); void identity; }));
    void listing.setView(DEFAULT_VIEW).catch(() => {});
    await settle();
    expect(listing.state.viewPending).toBe(true);
    held.resolve(syncAnswer(api.start.mock.calls.at(-1)![0], { applied: 0, revision: 2, fullReason: 'overflow' }));
    expect(await first).toBe('busy');
    finishView?.(page(api.start.mock.calls.at(-1)![0], 3, 2, 'old')); await settle();
    expect(listing.state.viewPending).toBe(false);
    api.start.mockImplementationOnce(() => new Promise<Reply>(() => {}));
    expect(await listing.sync(path, tab, DEFAULT_VIEW)).toBe('full');
    expect(api.sync).toHaveBeenCalledTimes(1);
    expect(api.start).toHaveBeenCalledTimes(2);
    expect(listing.state.refreshing).toBe(true);
    listing.dispose();
  });
  it('overlapping syncs send one request to the backend', async () => {
    const { api, listing } = syncing();
    listing.navigate(path, tab); await settle();
    const held = deferred();
    api.sync.mockImplementationOnce(() => held.promise);
    const first = listing.sync(path, tab, DEFAULT_VIEW);
    await settle();
    expect(await listing.sync(path, tab, DEFAULT_VIEW)).toBe('busy');
    expect(api.sync).toHaveBeenCalledTimes(1);
    held.resolve(syncAnswer(api.start.mock.calls.at(-1)![0], { applied: 0, revision: 2 }));
    expect(await first).toBe('unchanged');
    api.sync.mockImplementationOnce(async identity => syncAnswer(identity, { applied: 0, revision: 2 }));
    expect(await listing.sync(path, tab, DEFAULT_VIEW)).toBe('unchanged');
    expect(api.sync).toHaveBeenCalledTimes(2);
    listing.dispose();
  });
  it('an answer for a folder that was left does not refresh the old path', async () => {
    const { api, listing } = syncing();
    listing.navigate(path, tab); await settle();
    const held = deferred();
    api.sync.mockImplementationOnce(() => held.promise);
    const old = api.start.mock.calls.at(-1)![0];
    const first = listing.sync(path, tab, DEFAULT_VIEW);
    await settle();
    listing.navigate('/elsewhere', tab); await settle();
    held.resolve(syncAnswer(old, { applied: 0, fullReason: 'overflow' }));
    expect(await first).toBe('busy'); await settle();
    expect(api.start).toHaveBeenCalledTimes(2);
    expect(api.start.mock.calls.map(call => call[1])).toEqual([path, '/elsewhere']);
    api.sync.mockImplementationOnce(async identity => syncAnswer(identity, { applied: 0, revision: 2 }));
    expect(await listing.sync('/elsewhere', tab, DEFAULT_VIEW)).toBe('unchanged');
    listing.dispose();
  });
  it('a failed first read falls back to a retained refresh and keeps the old rows', async () => {
    const { api, listing } = syncing();
    listing.navigate(path, tab); await settle();
    api.read.mockImplementationOnce(async () => { throw new IpcFault('ipc_error'); });
    api.start.mockImplementationOnce(() => new Promise<Reply>(() => {}));
    expect(await listing.sync(path, tab, DEFAULT_VIEW)).toBe('full');
    expect(api.start).toHaveBeenCalledTimes(2);
    expect(listing.state.refreshing).toBe(true);
    expect(listing.cache.row(0)?.id).toBe('old-0');
    listing.dispose();
  });
  it('reads the page under the scrolled viewport and swaps the pages together, clamped to a shrunk total', async () => {
    const reads: { offset: number | null; answer: (value: Reply) => void }[] = [];
    const api = { setView: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(), cancel: vi.fn(async () => {}),
      start: vi.fn(async (identity: Identity) => page(identity, 200, 2, 'old')),
      sync: vi.fn(async (identity: Identity) => syncAnswer(identity, { revision: 3, total: 70 })),
      read: vi.fn((identity: Identity, offset: number | null) => new Promise<Reply>(resolve => { reads.push({ offset, answer: value => resolve(value) }); void identity; })),
    } satisfies Transport;
    const listing = new ListingController(0, api as Transport, () => {});
    listing.navigate(path, tab); await settle();
    listing.window(150, 160); await settle();
    expect(reads.map(read => read.offset)).toEqual([128]);
    const identity = api.start.mock.calls.at(-1)![0];
    const rows = (offset: number, total: number, revision: number, prefix: string): Reply => ({ identity, batch: { ...page(identity, total, revision, prefix).batch,
      offset, entries: Array.from({ length: Math.min(PAGE_SIZE, total - offset) }, (_, i) => ({ id: `${prefix}-${offset + i}`, name: 'n', kind: 'file' as const, modifiedAtMs: null, sizeBytes: null })) } });
    reads[0]!.answer(rows(128, 200, 2, 'old')); await settle();
    const pending = listing.sync(path, tab, DEFAULT_VIEW);
    await settle();
    // The viewport's page is clamped to the last page of the new total.
    expect(reads.map(read => read.offset)).toEqual([128, 64]);
    reads[1]!.answer(rows(64, 70, 3, 'new')); await settle();
    // Page 0 is still needed because the viewport clamps to the shorter list; nothing is swapped yet.
    expect(reads.map(read => read.offset)).toEqual([128, 64, 0]);
    expect(listing.state).toMatchObject({ revision: 2, total: 200, refreshing: true });
    expect(listing.cache.row(128)?.id).toBe('old-128');
    reads[2]!.answer(rows(0, 70, 3, 'new')); await settle();
    expect(await pending).toBe('applied');
    expect(listing.state).toMatchObject({ revision: 3, total: 70 });
    expect(listing.state.refreshing).toBeUndefined();
    expect(listing.cache.row(5)?.id).toBe('new-5');
    expect(listing.cache.row(69)?.id).toBe('new-69');
    listing.dispose();
  });
  it('track changes is passed to start only when switched on', async () => {
    const { api, listing } = syncing();
    listing.navigate(path, tab); await settle();
    expect(api.start.mock.calls[0]?.[3]).toBe(false);
    listing.setTrackChanges(true);
    listing.navigate('/next', tab); await settle();
    expect(api.start.mock.calls[1]?.[3]).toBe(true);
    listing.dispose();
  });
});
