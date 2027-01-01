import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const tauri = vi.hoisted(() => ({ invoke: vi.fn(), isTauri: vi.fn(() => true) }));
vi.mock('@tauri-apps/api/core', () => tauri);

// `the_window_reads_what_it_gets` in Rust compares its own replies with the same file.
import replies from '../../tests/fixtures/remote-replies.json';
import { resetClientLogForTest } from './client-log';
import { IpcFault } from './fault';
import { setLanguage } from './i18n';
import { cancelTransfer, createOnServer, deleteOnServer, moveOnServer, planTransfer, renameOnServer, setServerMode, startTransfer } from './remote-files-ipc';

const items = { folder: 'sftp://test-server/srv', names: ['a.txt', '사진'] }, known = { ...items, kinds: ['file', 'link'] as const };

beforeEach(() => { tauri.invoke.mockReset(); resetClientLogForTest(); });
afterEach(() => { setLanguage('ko'); vi.clearAllMocks(); });

describe('the commands for files on servers', () => {
  it('sends what each command takes', async () => {
    tauri.invoke.mockResolvedValue(null);
    await startTransfer('plan-1', 'new_name');
    setLanguage('en');
    await startTransfer('plan-2', 'skip');
    await cancelTransfer('plan-3');
    await moveOnServer('job-1', items, 'sftp://test-server/etc');
    await deleteOnServer('job-2', known);
    await setServerMode('job-3', known, { set: 0o110, clear: 0o002 }, true);
    expect(tauri.invoke.mock.calls).toEqual([
      ['start_transfer', { id: 'plan-1', choice: 'new_name', language: 'ko' }],
      ['start_transfer', { id: 'plan-2', choice: 'skip', language: 'en' }],
      ['cancel_transfer', { id: 'plan-3' }],
      ['remote_move', { id: 'job-1', items, target: 'sftp://test-server/etc' }],
      ['remote_delete', { id: 'job-2', items: known }],
      ['remote_set_mode', { id: 'job-3', items: known, change: { set: 0o110, clear: 0o002 }, recursive: true }],
    ]);
  });

  it('reads a plan', async () => {
    tauri.invoke.mockResolvedValue(replies.plan);
    expect(await planTransfer('plan-1', items, 'C:\\work')).toEqual(replies.plan);
    expect(await planTransfer('plan-1', { capture: 'capture-1' }, 'sftp://test-server/srv')).toEqual(replies.plan);
    expect(tauri.invoke.mock.calls).toEqual([
      ['plan_transfer', { id: 'plan-1', items, target: 'C:\\work' }],
      ['plan_transfer', { id: 'plan-1', items: { capture: 'capture-1' }, target: 'sftp://test-server/srv' }],
    ]);
    tauri.invoke.mockResolvedValue({ ...replies.plan, conflicts: null });
    await expect(planTransfer('plan-1', items, 'C:\\work')).rejects.toEqual(new IpcFault('protocol_error'));
  });

  it('answers the path of what was made or renamed', async () => {
    tauri.invoke.mockResolvedValue('sftp://test-server/srv/b.txt');
    expect(await createOnServer('sftp://test-server/srv', 'b.txt', 'file')).toBe('sftp://test-server/srv/b.txt');
    expect(await renameOnServer('sftp://test-server/srv', 'C:\\..\\a.txt', 'b.txt')).toBe('sftp://test-server/srv/b.txt');
    expect(tauri.invoke.mock.calls).toEqual([
      ['remote_create', { folder: 'sftp://test-server/srv', name: 'b.txt', kind: 'file' }],
      ['remote_rename', { folder: 'sftp://test-server/srv', name: 'C:\\..\\a.txt', newName: 'b.txt' }],
    ]);
  });
});
