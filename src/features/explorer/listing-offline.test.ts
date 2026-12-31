import { describe, expect, it, vi } from 'vitest';
import { ListingController } from './listing';
import { PAGE_SIZE, sameRequest, type Identity, type Reply, type Transport } from '../../shared/contracts';
import { IpcFault, type FaultCode } from '../../shared/fault';
import { DEFAULT_VIEW } from '../../shared/listing-view';

const FOLDER = 'sftp://test-server/srv';
const tick = async () => { for (let i = 0; i < 5; i++) await new Promise(resolve => setTimeout(resolve, 0)); };
const page = (identity: Identity, offset: number, prefix: string, total = 640): Reply => ({ identity,
  batch: { offset, total, revision: 1, complete: true, capped: false, capReason: null, snapshotBytes: 0,
    entries: Array.from({ length: Math.min(PAGE_SIZE, Math.max(0, total - offset)) }, (_, index) => ({ id: `${prefix}-${offset + index}`, name: `${prefix}-${offset + index}`, kind: 'file', sizeBytes: 1, modifiedAtMs: null })) } });

/** A server as the core keeps it: the listing of a folder that is read again stays until the new one is complete. */
function server() {
  const open: { identity: Identity; prefix: string }[] = [];
  let down: FaultCode | null = null, reading = 0;
  let hold: Promise<void> | null = null;
  const of = (identity: Identity) => {
    const found = open.find(listing => sameRequest(listing.identity, identity));
    if (!found) throw new IpcFault('stale_request');
    return found;
  };
  const api: Transport = {
    start: vi.fn(async (identity: Identity) => {
      await hold;
      if (down) throw new IpcFault(down);
      open.splice(0, open.length, { identity, prefix: `read-${++reading}` });
      return page(identity, 0, of(identity).prefix);
    }),
    read: vi.fn(async (identity: Identity, offset: number | null) => page(identity, offset ?? 0, of(identity).prefix)),
    cancel: vi.fn(async (identity: Identity) => { const at = open.findIndex(listing => sameRequest(listing.identity, identity)); if (at >= 0) open.splice(at, 1); }),
    setView: vi.fn(async (identity: Identity) => ({ ...page(identity, 0, of(identity).prefix), batch: { ...page(identity, 0, of(identity).prefix).batch, revision: 2 } })),
    sync: vi.fn(), locate: vi.fn(), find: vi.fn(), activate: vi.fn(),
  };
  return { api, open, fail: (code: FaultCode | null) => { down = code; }, holdStarts: () => { let release = () => {}; hold = new Promise(resolve => { release = () => { hold = null; resolve(); }; }); return release; } };
}

describe('a folder on a server that cannot be read again', () => {
  it('stays on screen and can be used when the server is out of reach', async () => {
    const { api, fail } = server();
    const listing = new ListingController(0, api, () => {});
    listing.navigate(FOLDER, 'tab'); await tick();
    const before = listing.operationIdentity('tab', FOLDER);
    fail('host_unreachable');
    listing.refresh(FOLDER, 'tab');
    expect(listing.state).toMatchObject({ refreshing: true, total: 640 });
    await tick();

    expect(listing.state).toMatchObject({ status: 'complete', total: 640, offline: 'host_unreachable' });
    expect(listing.state.refreshing).toBeUndefined();
    expect(listing.operationIdentity('tab', FOLDER)).toEqual(before);
    // What was not read before comes from the listing the core has kept.
    listing.window(300, 330); await tick();
    expect(listing.cache.row(330)?.id).toBe('read-1-330');
    expect(listing.state.offline).toBe('host_unreachable');
    await listing.setView({ ...DEFAULT_VIEW, filter: 'a' });
    expect(listing.state).toMatchObject({ revision: 2, status: 'complete', offline: 'host_unreachable' });
    listing.dispose();
  });

  it('is replaced once the server answers again', async () => {
    const { api, open, fail } = server();
    const listing = new ListingController(0, api, () => {});
    listing.navigate(FOLDER, 'tab'); await tick();
    fail('login_needed');
    listing.refresh(FOLDER, 'tab'); await tick();
    expect(listing.state.offline).toBe('login_needed');
    fail(null);
    listing.refresh(FOLDER, 'tab');
    // The reason stays until it is over.
    expect(listing.state).toMatchObject({ refreshing: true, offline: 'login_needed' });
    await tick();
    expect(listing.state).toMatchObject({ status: 'complete', total: 640 });
    expect(listing.state.offline).toBeUndefined();
    expect(listing.cache.row(0)?.id).toBe('read-2-0');
    expect(open).toHaveLength(1);
    listing.dispose();
  });

  it('shows the rows where the list was scrolled to meanwhile', async () => {
    const { api, fail, holdStarts } = server();
    const listing = new ListingController(0, api, () => {});
    listing.navigate(FOLDER, 'tab'); await tick();
    const release = holdStarts();
    fail('timeout');
    listing.refresh(FOLDER, 'tab');
    listing.window(400, 430); await tick();
    expect(listing.cache.row(400)).toBeUndefined();
    release(); await tick();
    expect(listing.cache.row(400)?.id).toBe('read-1-400');
    listing.dispose();
  });

  it('goes away when it is the folder that is gone', async () => {
    for (const code of ['not_found', 'access_denied'] as const) {
      const { api, open, fail } = server();
      const listing = new ListingController(0, api, () => {});
      listing.navigate(FOLDER, 'tab'); await tick();
      fail(code);
      listing.refresh(FOLDER, 'tab'); await tick();
      expect(listing.state).toMatchObject({ status: 'error', error: code, total: 0 });
      expect(listing.cache.size).toBe(0);
      // Nobody asks the core for it any more.
      expect(open).toHaveLength(0);
      listing.dispose();
    }
  });

  it('shows the fault alone when nothing was read before', async () => {
    const { api, fail } = server();
    const listing = new ListingController(0, api, () => {});
    fail('login_needed');
    listing.navigate(FOLDER, 'tab'); await tick();
    expect(listing.state).toMatchObject({ status: 'error', error: 'login_needed', total: 0 });
    expect(listing.state.offline).toBeUndefined();
    listing.dispose();
  });

  it('lets the core forget both listings when the tab leaves during the reading', async () => {
    const { api, open, holdStarts } = server();
    const listing = new ListingController(0, api, () => {});
    listing.navigate(FOLDER, 'tab'); await tick();
    const release = holdStarts();
    const first = listing.requestId;
    listing.refresh(FOLDER, 'tab');
    const second = listing.requestId;
    listing.stop(); await tick();
    expect(vi.mocked(api.cancel).mock.calls.map(([identity]) => identity.requestId).sort()).toEqual([first, second].sort());
    expect(open).toHaveLength(0);
    release(); await tick();
    listing.dispose();
  });

  it('comes back at once when the reading is cancelled', async () => {
    const { api, holdStarts } = server();
    const listing = new ListingController(0, api, () => {});
    listing.navigate(FOLDER, 'tab'); await tick();
    const before = listing.requestId;
    const release = holdStarts();
    listing.refresh(FOLDER, 'tab');
    const given = listing.requestId;
    listing.cancel();
    expect(listing.state).toMatchObject({ status: 'complete', total: 640 });
    expect(listing.requestId).toBe(before);
    await tick();
    expect(vi.mocked(api.cancel).mock.calls.map(([identity]) => identity.requestId)).toEqual([given]);
    release(); await tick();
    expect(listing.cache.row(0)?.id).toBe('read-1-0');
    // Without rows from before there is nothing to come back to.
    listing.navigate(`${FOLDER}/next`, 'tab');
    listing.cancel();
    expect(listing.state.status).toBe('idle');
    listing.dispose();
  });

  it('is given up as before on this PC', async () => {
    const { api, fail } = server();
    const listing = new ListingController(0, api, () => {});
    listing.navigate('C:\\one', 'tab'); await tick();
    fail('timeout');
    listing.refresh('C:\\one', 'tab'); await tick();
    expect(listing.state).toMatchObject({ status: 'error', error: 'timeout', total: 0 });
    expect(api.cancel).toHaveBeenCalledTimes(1);
    listing.dispose();
  });
});

describe('connecting again', () => {
  const again = (api: Transport) => vi.mocked(api.start).mock.calls.map(call => call[4]);
  it('is tried for what the person does and not for what the app does by itself', async () => {
    const { api } = server();
    const listing = new ListingController(0, api, () => {});
    listing.navigate(FOLDER, 'tab'); await tick();
    listing.refresh(FOLDER, 'tab', DEFAULT_VIEW, true); await tick();
    listing.refresh(FOLDER, 'tab'); await tick();
    expect(again(api)).toEqual([true, true, undefined]);
    listing.dispose();
  });
  it('is never said for a folder of this PC', async () => {
    const { api } = server();
    const listing = new ListingController(0, api, () => {});
    listing.navigate('C:\\one', 'tab'); await tick();
    listing.refresh('C:\\one', 'tab', DEFAULT_VIEW, true); await tick();
    expect(vi.mocked(api.start).mock.calls.map(call => call.length)).toEqual([4, 4]);
    listing.dispose();
  });
  it('is not tried twice when reading ahead has failed', async () => {
    const { api, fail } = server();
    const listing = new ListingController(0, api, () => {});
    fail('login_needed');
    const prefetch = listing.prefetch(FOLDER, 'tab', DEFAULT_VIEW, { first: 0, last: 30 });
    await prefetch?.ready;
    listing.navigate(FOLDER, 'tab', DEFAULT_VIEW, undefined, prefetch ?? undefined); await tick();
    expect(again(api)).toEqual([true, undefined]);
    expect(listing.state).toMatchObject({ status: 'error', error: 'login_needed' });
    listing.dispose();
  });
});
