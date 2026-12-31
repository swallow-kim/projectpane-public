import { describe, expect, it, vi } from 'vitest';
import type { ServerList, ServerRow } from '../../shared/remote-ipc';
import { Servers, type ServerListService } from './server-list';

const row = (name: string, more: Partial<ServerRow> = {}): ServerRow => ({ name, saved: null, state: 'idle', fault: null, savedLogin: false, ...more });
const settle = () => new Promise<void>(resolve => setTimeout(resolve, 0));

/** The core: `now` is what it knows, and `change` tells the window that this has changed. */
function core(...rows: ServerRow[]) {
  let changed = () => { /* Nobody listens yet. */ };
  const state = { now: { servers: rows, favorites: [], fault: null } as ServerList };
  const service = { listen: vi.fn(async (handler: () => void) => { changed = handler; }), list: vi.fn(async () => state.now) } satisfies ServerListService;
  return { service, servers: new Servers(service), change: async (...rows: ServerRow[]) => { state.now = { servers: rows, favorites: [], fault: null }; changed(); await settle(); } };
}

describe('the list of servers', () => {
  it('asks nothing before somebody wants to know', async () => {
    const { service, servers } = core(row('test-server'));
    const stop = servers.subscribe(() => { /* Only to be there. */ });
    await settle();
    expect(service.listen).not.toHaveBeenCalled();
    expect(service.list).not.toHaveBeenCalled();
    expect(servers.current()).toEqual({ list: null, failed: false });
    await servers.start();
    expect(servers.current().list?.servers.map(({ name }) => name)).toEqual(['test-server']);
    stop();
  });

  it('follows the connections', async () => {
    const { servers, change } = core(row('test-server'));
    await servers.start();
    const listener = vi.fn();
    servers.subscribe(listener);
    await change(row('test-server', { state: 'connected' }));
    expect(servers.current().list?.servers[0]?.state).toBe('connected');
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it('says nothing when a question of a login has changed and no server has', async () => {
    const { servers, change } = core(row('test-server'));
    await servers.start();
    const listener = vi.fn();
    servers.subscribe(listener);
    const before = servers.current();
    await change(row('test-server'));
    expect(listener).not.toHaveBeenCalled();
    expect(servers.current()).toBe(before);
  });

  it('keeps the list when it cannot be read again, and says so', async () => {
    const { service, servers, change } = core(row('test-server'));
    await servers.start();
    service.list.mockRejectedValueOnce(new Error('lost'));
    await servers.refresh();
    expect(servers.current()).toMatchObject({ list: { servers: [{ name: 'test-server' }] }, failed: true });
    await change(row('test-server'));
    expect(servers.current().failed).toBe(false);
  });

  it('is read again on demand, also as the first thing', async () => {
    const { service, servers } = core(row('test-server'));
    await servers.refresh();
    expect(service.listen).toHaveBeenCalledTimes(1);
    expect(service.list).toHaveBeenCalledTimes(1);
    await servers.refresh();
    expect(service.listen).toHaveBeenCalledTimes(1);
    expect(service.list).toHaveBeenCalledTimes(2);
  });

  it('is read at the next chance when the first one failed', async () => {
    const { service, servers } = core(row('test-server'));
    service.listen.mockRejectedValueOnce(new Error('refused'));
    await servers.start();
    expect(servers.current()).toEqual({ list: null, failed: true });
    await servers.start();
    expect(servers.current().list?.servers).toHaveLength(1);
    expect(servers.current().failed).toBe(false);
  });
});
