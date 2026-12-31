import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const tauri = vi.hoisted(() => ({ invoke: vi.fn(), isTauri: vi.fn(() => true) }));
vi.mock('@tauri-apps/api/core', () => tauri);

// `the_window_reads_what_it_gets` in Rust compares its own replies with the same file.
import replies from '../../tests/fixtures/remote-replies.json';
import { resetClientLogForTest } from './client-log';
import { IpcFault } from './fault';
import { answerLoginPrompt, connectServer, disconnectServer, endServerTrial, forgetServerLogin, listServers, loginPrompts, openOptionalFeatures, outdatedSshVersion, removeServer, saveServer, openServerTerminal, removeServerFavorite, saveServerFavorite, serverStartFolder, setServerTabs, tryServer, type SavedServer } from './remote-ipc';

const server: SavedServer = { name: 'test-server', host: 'web.example.com', port: 22, user: 'deploy', startPath: '/var/www', auth: { kind: 'key_file', path: 'C:\\keys\\id' } };
const question = { id: 'q-1', server: 'test-server', address: 'deploy@web.example.com', text: 'Password: ' };
const code = async (work: Promise<unknown>) => { try { await work; } catch (error) { return error instanceof IpcFault ? error.code : error; } return 'no error'; };

beforeEach(() => { tauri.invoke.mockReset(); resetClientLogForTest(); });
afterEach(() => vi.clearAllMocks());

describe('the commands for servers', () => {
  it('sends what each command takes', async () => {
    tauri.invoke.mockResolvedValue(null);
    await saveServer(server, true);
    await removeServer('test-server');
    await disconnectServer('test-server');
    await setServerTabs(['a'], ['b', 'c']);
    await forgetServerLogin('test-server');
    await endServerTrial();
    await answerLoginPrompt('q-1', null, false);
    await openOptionalFeatures();
    tauri.invoke.mockResolvedValue({ notStored: true });
    expect(await connectServer('test-server', 'silent')).toEqual({ notStored: true });
    expect(await tryServer(server)).toEqual({ notStored: true });
    expect(tauri.invoke.mock.calls).toEqual([
      ['save_server', { server, replace: true }],
      ['remove_server', { name: 'test-server' }],
      ['disconnect_server', { name: 'test-server' }],
      ['set_server_tabs', { active: ['a'], parked: ['b', 'c'] }],
      ['forget_server_login', { name: 'test-server' }],
      ['end_server_trial'],
      ['answer_login_prompt', { id: 'q-1', answer: null, save: false }],
      ['open_optional_features'],
      ['connect_server', { name: 'test-server', how: 'silent' }],
      ['try_server', { server }],
    ]);
  });

  it('reads the list, the note about a login and every kind of question', async () => {
    tauri.invoke.mockResolvedValueOnce(replies.list);
    expect(await listServers()).toEqual(replies.list);
    tauri.invoke.mockResolvedValueOnce(replies.note);
    expect(await connectServer('test-server', 'ask')).toEqual(replies.note);
    tauri.invoke.mockResolvedValueOnce(replies.prompts);
    expect(await loginPrompts()).toEqual(replies.prompts);
  });

  it('reads the folder a server opens with', async () => {
    tauri.invoke.mockResolvedValueOnce('sftp://test-server/var/www');
    expect(await serverStartFolder('test-server')).toBe('sftp://test-server/var/www');
    expect(tauri.invoke.mock.calls).toEqual([['server_start_folder', { name: 'test-server' }]]);
  });

  it('adds, changes and removes a favorite', async () => {
    tauri.invoke.mockResolvedValue(null);
    const favorite = { name: 'Web', path: 'sftp://test-server/var/www' };
    await saveServerFavorite(favorite, null);
    await saveServerFavorite(favorite, 'sftp://test-server/var');
    await removeServerFavorite('sftp://test-server/var/www');
    expect(tauri.invoke.mock.calls).toEqual([
      ['save_server_favorite', { favorite, replaces: null }],
      ['save_server_favorite', { favorite, replaces: 'sftp://test-server/var' }],
      ['remove_server_favorite', { path: 'sftp://test-server/var/www' }],
    ]);
  });

  it('opens a terminal in a folder', async () => {
    tauri.invoke.mockResolvedValueOnce(null);
    await openServerTerminal('sftp://test-server/var/www');
    expect(tauri.invoke.mock.calls).toEqual([['open_server_terminal', { path: 'sftp://test-server/var/www' }]]);
  });

  it('reads the version of an old OpenSSH, which can be unknown', async () => {
    for (const version of ['7.7p1', null]) {
      tauri.invoke.mockResolvedValueOnce(version);
      expect(await outdatedSshVersion()).toBe(version);
    }
    expect(tauri.invoke.mock.calls).toEqual([['outdated_ssh_version'], ['outdated_ssh_version']]);
  });

  it('says why a command failed, and refuses an answer it does not know', async () => {
    tauri.invoke.mockRejectedValueOnce({ code: 'auth_failed' });
    expect(await code(connectServer('test-server', 'ask'))).toBe('auth_failed');
    tauri.invoke.mockRejectedValueOnce('no such command');
    expect(await code(listServers())).toBe('ipc_error');
    tauri.invoke.mockResolvedValueOnce({ servers: [{ name: 'test-server' }], fault: null });
    expect(await code(listServers())).toBe('protocol_error');
    tauri.invoke.mockResolvedValueOnce([{ ...question, kind: 'yes_or_no' }]);
    expect(await code(loginPrompts())).toBe('protocol_error');
  });
});
