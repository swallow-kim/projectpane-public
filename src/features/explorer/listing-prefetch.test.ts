import { describe, expect, it, vi } from 'vitest';
import { ListingController, type ListingSeed } from './listing';
import { PAGE_SIZE, type Entry, type Identity, type Reply, type Transport } from '../../shared/contracts';
import { IpcFault } from '../../shared/fault';
import { DEFAULT_VIEW } from '../../shared/listing-view';

const settle = async (rounds = 20) => { for (let i = 0; i < rounds; i++) await new Promise(resolve => setTimeout(resolve, 0)); };
const entry = (path: string, index: number): Entry => ({ id: `${path}#${index}`, name: `${path}-${index}`, kind: 'file', modifiedAtMs: null, sizeBytes: null });

// A folder of `rows` entries enumerated as the backend does: the start has `first`
// rows, each progress read `step` more. One listing per pane: a newer start makes
// the older listing stale. `hold` keeps a read of that offset waiting until released.
// With `sorted`, as the backend's worker: rows come in directory order as revision 1,
// and the read that ends the enumeration sorts them as revision 2 and answers from the top.
function streamed(rows: number, first = 10, step = 500, sorted = false) {
  const listings = new Map<string, { path: string; enumerated: number }>();
  let current: string | undefined;
  const held = new Map<number | null, () => void>();
  const hold = new Set<number | null>();
  const answer = (identity: Identity, listing: { path: string; enumerated: number }, offset: number, withRows: boolean): Reply => ({ identity, batch: {
    offset, entries: withRows ? Array.from({ length: Math.max(0, Math.min(offset + PAGE_SIZE, listing.enumerated) - offset) }, (_, index) => entry(listing.path, offset + index)) : [],
    total: listing.enumerated, complete: listing.enumerated >= rows, capped: false, snapshotBytes: 0, capReason: null, revision: sorted ? (listing.enumerated >= rows ? 2 : 1) : 0 } });
  const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(),
    start: vi.fn(async (identity: Identity, path: string) => {
      current = identity.requestId;
      const listing = { path, enumerated: Math.min(rows, first) };
      listings.set(identity.requestId, listing);
      return answer(identity, listing, 0, true);
    }),
    read: vi.fn(async (identity: Identity, offset: number | null) => {
      if (hold.has(offset)) { hold.delete(offset); await new Promise<void>(resolve => held.set(offset, resolve)); }
      const listing = listings.get(identity.requestId);
      if (!listing || current !== identity.requestId) throw new IpcFault('stale_request');
      if (offset === null) {
        listing.enumerated = Math.min(rows, listing.enumerated + step);
        return answer(identity, listing, sorted && listing.enumerated >= rows ? 0 : listing.enumerated, false);
      }
      return answer(identity, listing, offset, true);
    }),
    cancel: vi.fn(async () => {}),
  };
  return { api, hold: (offset: number | null) => hold.add(offset), release: (offset: number | null) => held.get(offset)?.() };
}

describe('reading the next folder ahead of a project switch', () => {
  it('reads until the saved rows are cached, then is taken over without a second start', async () => {
    const { api } = streamed(3000);
    const listing = new ListingController(0, api, () => {});
    const prefetch = listing.prefetch('/next', 'tab', DEFAULT_VIEW, { first: 1200, last: 1230 });
    if (!prefetch) throw new Error('No prefetch');
    await prefetch.ready;
    expect(prefetch.isReady).toBe(true);
    expect(prefetch.cache.row(1200)?.name).toBe('/next-1200');
    expect(prefetch.cache.row(1230)?.name).toBe('/next-1230');
    listing.navigate('/next', 'tab', DEFAULT_VIEW, undefined, prefetch);
    expect(api.start).toHaveBeenCalledTimes(1);
    // The rows are there in the same update the pane changes in.
    expect(listing.shownRow(1200)?.name).toBe('/next-1200');
    expect(listing.state).toMatchObject({ status: 'loading', quiet: true });
    await settle();
    expect(listing.state.status).toBe('complete');
    expect(listing.state.total).toBe(3000);
    expect(api.start).toHaveBeenCalledTimes(1);
    listing.dispose();
  });

  it('keeps the shown rows unchanged while the next folder is read ahead', async () => {
    const { api, hold, release } = streamed(3000, 10, 100);
    const listing = new ListingController(0, api, () => {});
    hold(null);
    listing.navigate('/old', 'old-tab');
    await settle();
    expect(listing.shownRow(0)?.name).toBe('/old-0');
    const before = listing.state;
    const prefetch = listing.prefetch('/next', 'tab', DEFAULT_VIEW, { first: 0, last: 30 });
    release(null);
    await prefetch?.ready;
    await settle();
    // The old listing's read in flight was answered after the freeze and ignored; the prefetch started after it.
    expect(listing.held).toBe(true);
    expect(listing.state).toBe(before);
    expect(listing.path).toBe('/old');
    expect(listing.shownRow(0)?.name).toBe('/old-0');
    listing.dispose();
  });

  it('gives a reply still on its way at the takeover to the pane', async () => {
    const { api, hold, release } = streamed(3000);
    const listing = new ListingController(0, api, () => {});
    hold(null);
    const prefetch = listing.prefetch('/next', 'tab', DEFAULT_VIEW, { first: 1200, last: 1230 });
    await settle();
    listing.navigate('/next', 'tab', DEFAULT_VIEW, undefined, prefetch ?? undefined);
    expect(listing.state.total).toBe(10);
    release(null);
    await settle();
    expect(listing.state.status).toBe('complete');
    expect(api.start).toHaveBeenCalledTimes(1);
    listing.dispose();
  });

  it('cancels a prefetch of another folder and starts its own listing', async () => {
    const { api } = streamed(100);
    const listing = new ListingController(0, api, () => {});
    const prefetch = listing.prefetch('/next', 'tab', DEFAULT_VIEW, { first: 0, last: 10 });
    await prefetch?.ready;
    listing.navigate('/other', 'tab', DEFAULT_VIEW, undefined, prefetch ?? undefined);
    await settle();
    expect(api.cancel).toHaveBeenCalledWith(prefetch?.identity);
    expect(api.start).toHaveBeenCalledTimes(2);
    expect(listing.shownRow(0)?.name).toBe('/other-0');
    listing.dispose();
  });

  it('settles as failed when the start fails, and the pane then reads the folder itself', async () => {
    const { api } = streamed(100);
    const start = api.start;
    api.start = vi.fn(async () => { throw new IpcFault('io_error'); });
    const listing = new ListingController(0, api, () => {});
    const prefetch = listing.prefetch('/next', 'tab', DEFAULT_VIEW, { first: 0, last: 10 });
    await prefetch?.ready;
    expect(prefetch?.failed).toBe(true);
    api.start = start;
    listing.navigate('/next', 'tab', DEFAULT_VIEW, undefined, prefetch ?? undefined);
    await settle();
    expect(listing.state.status).toBe('complete');
    expect(listing.shownRow(0)?.name).toBe('/next-0');
    listing.dispose();
  });
});

describe('remembered rows under a listing still being read', () => {
  const seedOf = (path: string, first: number): ListingSeed => {
    const offset = Math.floor(first / PAGE_SIZE) * PAGE_SIZE;
    return { total: 3000, first, last: first + 20, pages: [offset, offset + PAGE_SIZE].map(at => ({ offset: at, entries: Array.from({ length: PAGE_SIZE }, (_, index) => entry(path, at + index)) })) };
  };

  it('keeps the remembered rows and length until the listing delivers its own', async () => {
    const { api, hold, release } = streamed(3000, 10, 500);
    const listing = new ListingController(0, api, () => {});
    hold(null);
    listing.navigate('/folder', 'tab', DEFAULT_VIEW, seedOf('/folder', 1200));
    listing.window(1194, 1220);
    await settle();
    // The start delivered ten rows of an incomplete listing: the list shows them, and the remembered rows elsewhere.
    expect(listing.state).toMatchObject({ status: 'loading', total: 10, kept: 3000, quiet: true });
    expect(listing.rowCount).toBe(3000);
    expect(listing.shownRow(5)?.name).toBe('/folder-5');
    expect(listing.shownRow(1200)?.name).toBe('/folder-1200');
    expect(() => listing.cachedEntryAt(1200)).not.toThrow();
    expect(listing.cachedEntryAt(1200)).toBeUndefined();
    release(null);
    await settle(60);
    expect(listing.state.status).toBe('complete');
    expect(listing.state.kept).toBeUndefined();
    expect(listing.rowCount).toBe(3000);
    expect(listing.shownRow(1200)?.name).toBe('/folder-1200');
    expect(listing.cachedEntryAt(1200)?.name).toBe('/folder-1200');
    listing.dispose();
  });

  it('keeps every row it has shown when the completed listing is sorted as a new revision', async () => {
    const { api, hold, release } = streamed(3000, 20, 512, true);
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/folder', 'tab');
    listing.window(0, 20);
    await settle();
    expect(listing.shownRow(0)?.name).toBe('/folder-0');
    // Hold the window read after the completion: until it is answered, the rows on screen stay.
    hold(0);
    await settle(60);
    expect(listing.state).toMatchObject({ status: 'complete', revision: 2, total: 3000 });
    for (let index = 0; index <= 19; index++) expect(listing.shownRow(index)?.name).toBe(`/folder-${index}`);
    release(0);
    await settle();
    expect(listing.cachedEntryAt(0)?.name).toBe('/folder-0');
    listing.dispose();
  });

  it('drops the shown rows when a finished listing changes its order', async () => {
    const { api } = streamed(100, 100, 500, true);
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/folder', 'tab');
    listing.window(0, 20);
    await settle();
    expect(listing.state.status).toBe('complete');
    expect(listing.shownRow(0)?.name).toBe('/folder-0');
    listing.window(0, 20);
    // A sync that reorders the finished listing is not a completion: its old rows no longer apply.
    Reflect.apply(Reflect.get(listing, 'accept'), listing, [{ identity: { pane: 0, tabId: 'tab', requestId: listing.requestId, generation: Reflect.get(listing, 'generation') }, batch: { offset: 0, entries: [], total: 100, complete: true, capped: false, snapshotBytes: 0, capReason: null, revision: 3 } }, false]);
    expect(listing.shownRow(0)).toBeUndefined();
    listing.dispose();
  });

  it('never draws a remembered row past the end of a listing that turned out shorter', async () => {
    const { api } = streamed(100, 10, 500);
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/folder', 'tab', DEFAULT_VIEW, seedOf('/folder', 1200));
    listing.window(1194, 1220);
    await settle(60);
    expect(listing.state.status).toBe('complete');
    expect(listing.rowCount).toBe(100);
    expect(listing.shownRow(1200)).toBeUndefined();
    listing.dispose();
  });
});

it('identity of a taken-over listing is the prefetch identity', async () => {
  const { api } = streamed(10);
  const listing = new ListingController(2, api, () => {});
  const prefetch = listing.prefetch('/a', 'tab', DEFAULT_VIEW, { first: 0, last: 5 });
  await prefetch?.ready;
  listing.navigate('/a', 'tab', DEFAULT_VIEW, undefined, prefetch ?? undefined);
  expect(listing.requestId).toBe(prefetch?.identity.requestId);
  listing.dispose();
});
