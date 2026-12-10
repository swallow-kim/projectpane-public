import { describe, expect, it, vi } from 'vitest';
import { ListingController } from './listing';
import { PAGE_SIZE, type Entry, type Identity, type Reply, type Transport } from '../../shared/contracts';
import { toFaultCode } from '../../shared/fault';

const settle = () => new Promise(resolve => setTimeout(resolve, 0));
const rows = (count: number, prefix = 'f'): Entry[] => Array.from({ length: count }, (_, index) => ({ id: `${prefix}-${index}`, name: `${prefix}-${index}.txt`, kind: 'file' as const, modifiedAtMs: index, sizeBytes: index }));
const page = (identity: Identity, all: readonly Entry[], offset: number, revision = 0): Reply => ({ identity, batch: { offset, entries: all.slice(offset, offset + PAGE_SIZE), total: all.length, complete: true, capped: false, snapshotBytes: 256, capReason: null, revision } });
function transport(folders: Record<string, Entry[]>, revision = { value: 0 }) {
  const paths = new Map<string, string>();
  const read = vi.fn(async (identity: Identity, offset: number | null) => page(identity, folders[paths.get(identity.requestId)!]!, offset ?? 0, revision.value));
  const api: Transport = { setView: vi.fn(), sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(), cancel: vi.fn(async () => {}), read,
    start: vi.fn(async (identity: Identity, path: string) => { paths.set(identity.requestId, path); return page(identity, folders[path]!, 0, revision.value); }) };
  return { api, read };
}
const fault = async (promise: Promise<unknown>) => promise.then(() => null, error => toFaultCode(error));

describe('reading every entry of a listing for a comparison', () => {
  it('reads nothing until asked, then every page in order without touching what the list shows', async () => {
    const all = rows(PAGE_SIZE * 3 + 5);
    const { api, read } = transport({ '/a': all });
    const changed = vi.fn();
    const listing = new ListingController(0, api, changed);
    listing.navigate('/a', 'tab'); await settle();
    expect(read).not.toHaveBeenCalled();
    const paints = changed.mock.calls.length, cached = listing.cache.size;
    const entries = await listing.readAll();
    expect(entries.map(entry => entry.id)).toEqual(all.map(entry => entry.id));
    expect(read.mock.calls.map(call => call[1])).toEqual([0, PAGE_SIZE, PAGE_SIZE * 2, PAGE_SIZE * 3]);
    expect(changed.mock.calls.length).toBe(paints);
    expect(listing.cache.size).toBe(cached);
    expect(listing.state.status).toBe('complete');
    listing.dispose();
  });
  it('answers an empty folder without a read', async () => {
    const { api, read } = transport({ '/empty': [] });
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/empty', 'tab'); await settle();
    expect(await listing.readAll()).toEqual([]);
    expect(read).not.toHaveBeenCalled();
    listing.dispose();
  });
  it('is busy before the listing has settled', async () => {
    const { api } = transport({ '/a': rows(3) });
    const listing = new ListingController(0, api, () => {});
    expect(await fault(listing.readAll())).toBe('busy');
    listing.navigate('/a', 'tab');
    expect(await fault(listing.readAll())).toBe('busy');
    listing.dispose();
  });
  it('ends as stale when the pane goes elsewhere, and as cancelled when aborted or replaced', async () => {
    const { api } = transport({ '/a': rows(PAGE_SIZE * 4), '/b': rows(2, 'b') });
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/a', 'tab'); await settle();
    const left = fault(listing.readAll());
    listing.navigate('/b', 'tab');
    expect(await left).toBe('stale_request');
    await settle();
    expect(listing.state.status).toBe('complete');
    listing.navigate('/a', 'tab'); await settle();
    const controller = new AbortController();
    const aborted = fault(listing.readAll(controller.signal));
    controller.abort();
    expect(await aborted).toBe('cancelled');
    const replaced = fault(listing.readAll());
    const second = listing.readAll();
    expect(await replaced).toBe('cancelled');
    expect(await second).toHaveLength(PAGE_SIZE * 4);
    listing.dispose();
  });
  it('ends as stale when the folder changes under it, and a failed page leaves the list as it was', async () => {
    const revision = { value: 0 };
    const { api, read } = transport({ '/a': rows(PAGE_SIZE * 2) }, revision);
    const listing = new ListingController(0, api, () => {});
    listing.navigate('/a', 'tab'); await settle();
    revision.value = 1;
    expect(await fault(listing.readAll())).toBe('stale_request');
    await settle();
    revision.value = listing.state.revision;
    read.mockImplementationOnce(async () => { throw { code: 'io_error' }; });
    expect(await fault(listing.readAll())).toBe('io_error');
    expect(listing.state.status).toBe('complete');
    expect(listing.state.error).toBeFalsy();
    listing.dispose();
  });
});
