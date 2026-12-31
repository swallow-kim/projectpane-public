import { describe, expect, it, vi } from 'vitest';
import type { SavedServer } from '../../shared/remote-ipc';
import { isSameLogin, onServerChange, tellServerChange } from './server-changes';

const server: SavedServer = { name: 'web', host: 'web.example.com', port: 22, user: 'deploy', startPath: '', auth: { kind: 'key_file', path: 'C:\\keys\\id_ed25519' } };

describe('an entry of the list of servers', () => {
  it.each<[string, Partial<SavedServer>]>([
    ['name', { name: 'other' }], ['folder to open first', { startPath: '/srv' }],
  ])('leads to the same server with another %s', (_, more) => expect(isSameLogin(server, { ...server, ...more })).toBe(true));

  it.each<[string, Partial<SavedServer>]>([
    ['address', { host: 'new.example.com' }], ['port', { port: 2222 }], ['user', { user: 'admin' }],
    ['way to log in', { auth: { kind: 'password' } }], ['key', { auth: { kind: 'key_file', path: 'C:\\keys\\other' } }],
  ])('leads somewhere else with another %s', (_, more) => expect(isSameLogin(server, { ...server, ...more })).toBe(false));

  it('is told to those who listen, by its name', () => {
    const listener = vi.fn(), stop = onServerChange(listener);
    tellServerChange('web');
    stop();
    tellServerChange('other');
    expect(listener.mock.calls).toEqual([['web']]);
  });
});
