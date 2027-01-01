import { describe, expect, it, vi } from 'vitest';
import { IpcFault } from '../../shared/fault';
import type { EditList, EditView, LostEdit } from '../../shared/remote-edit-ipc';
import { RemoteEditList } from './remote-edits';
import { tellServerChange } from './server-changes';

const edit = (id: string, state: EditView['state'] = { kind: 'watching' }, more: Partial<EditView> = {}): EditView => ({
  id, path: `sftp://test-server/srv/${id}.txt`, to: null, state, uploadedAtMs: null, opened: { size: 3, mtime: 1_798_000_000 },
  mine: { size: 3, modifiedMs: 1_798_000_000_000 }, unsent: false, held: false, broken: false, leftover: state.kind === 'leftover', version: '3 1', ...more,
});
const lost: LostEdit = { id: 'x/notes.txt', name: 'notes.txt', mine: { size: 4, modifiedMs: 1_798_000_000_000 }, version: '4 1' };

function core(edits: readonly EditView[] = [], isUsed = true) {
  const told: (() => void)[] = [];
  const service = {
    edits, lost: [] as readonly LostEdit[], isUsed, fault: null as string | null,
    listen: vi.fn(async (changed: () => void) => { told.push(changed); }),
    list: vi.fn(async (): Promise<EditList | null> => {
      if (service.fault) throw { code: service.fault };
      return service.isUsed ? { edits: [...service.edits], lost: [...service.lost] } : null;
    }),
    begin: vi.fn(async (path: string) => { service.isUsed = true; return service.edits.find(edit => edit.path === path) ?? edit('new'); }),
  };
  const tell = () => { for (const changed of told) changed(); };
  /** The core has changed something, and the window has read it. */
  const change = async (next: readonly EditView[]) => { service.edits = next; tell(); await vi.waitFor(() => expect(list.current()).toEqual(next)); };
  const list = new RemoteEditList(service);
  return { service, list, change, tell };
}

describe('the files on servers that are edited on this PC', () => {
  it('costs one question at the start when none was ever edited', async () => {
    const { service, list } = core([], false);
    await list.look();
    expect(service.list).toHaveBeenCalledTimes(1);
    expect(service.listen).not.toHaveBeenCalled();
    expect(list.shown()).toEqual({ list: false, conflict: null });
  });

  it('hears of a copy that an editor makes again after the app was started again', async () => {
    const { list, change } = core();
    await list.look();
    expect(list.shown().list).toBe(false);
    await change([edit('a', { kind: 'leftover' })]);
    expect(list.current()).toHaveLength(1);
  });

  it('shows what nothing is written down about', async () => {
    const { service, list } = core();
    service.lost = [lost];
    await list.look();
    expect(list.lost()).toEqual([lost]);
    expect(list.shown().list).toBe(true);
  });

  it('tells when it cannot be read, and keeps what it knew', async () => {
    const { service, list, change, tell } = core();
    service.fault = 'newer_data';
    await list.look();
    expect([list.fault(), list.shown().list]).toEqual(['newer_data', true]);
    service.fault = null;
    await change([edit('a')]);
    expect(list.fault()).toBeNull();
    service.fault = 'io_error';
    tell();
    await vi.waitFor(() => expect(list.fault()).toBe('io_error'));
    expect(list.current()).toEqual([edit('a')]);
  });

  it('shows once what was saved while the app was closed', async () => {
    const { list, change } = core([edit('a', { kind: 'leftover' })]);
    await list.look();
    expect(list.shown().list).toBe(true);
    list.show({ list: false });
    await change([edit('a', { kind: 'leftover' }), edit('b')]);
    expect(list.shown().list).toBe(false);
  });

  it('hears of changes from the first file that is opened on', async () => {
    const { service, list, change } = core([], false);
    await list.begin('sftp://test-server/srv/new.txt', 'auto');
    expect(service.begin).toHaveBeenCalledWith('sftp://test-server/srv/new.txt', 'auto');
    expect(service.listen.mock.invocationCallOrder[0]).toBeLessThan(service.begin.mock.invocationCallOrder[0] ?? 0);
    await change([edit('new', { kind: 'uploading' })]);
    expect(list.shown()).toEqual({ list: false, conflict: null });
  });

  it('opens nothing from another server that has got the name since the click', async () => {
    const { service, list } = core();
    // The first file waits until the window hears of changes.
    service.listen.mockImplementationOnce(async () => { tellServerChange('test-server'); });
    await expect(list.begin('sftp://test-server/srv/a.txt', 'auto')).rejects.toEqual(new IpcFault('server_changed'));
    // It was clicked before that, too.
    await expect(list.begin('sftp://test-server/srv/a.txt', 'auto', () => true)).rejects.toEqual(new IpcFault('server_changed'));
    expect(service.begin).not.toHaveBeenCalled();
    await list.begin('sftp://test-server/srv/a.txt', 'auto');
    expect(service.begin).toHaveBeenCalledTimes(1);
  });

  it('asks what should become of a file instead of opening it', async () => {
    const { list } = core([edit('a', { kind: 'conflict', server: null, blocked: false }), edit('b', { kind: 'leftover' }), edit('c', { kind: 'failed', code: 'access_denied' }, { leftover: true })]);
    await list.begin('sftp://test-server/srv/a.txt', 'auto');
    expect(list.shown()).toEqual({ list: false, conflict: 'a' });
    // The last upload of `c` has not worked, and nobody has it open.
    for (const name of ['b', 'c']) {
      list.show({ list: false, conflict: null });
      await list.begin(`sftp://test-server/srv/${name}.txt`, 'auto');
      expect(list.shown(), name).toEqual({ list: true, conflict: null });
    }
  });

  it('knows the file that it asks about', async () => {
    const { service, list } = core(), asked = edit('a', { kind: 'conflict', server: null, blocked: false });
    // It has come there since the window has read the list, and the window has not heard of it yet.
    service.begin.mockImplementation(async () => { service.edits = [asked]; return asked; });
    await list.begin(asked.path, 'auto');
    expect(list.shown().conflict).toBe('a');
    expect(list.current()).toEqual([asked]);
  });

  it('tells in which folder something has changed on the server', async () => {
    const at = (path: string) => ({ path: `sftp://test-server/${path}` });
    const others = [edit('c', { kind: 'uploading' }, at('etc/c.conf')), edit('d', { kind: 'watching' }, at('home/d.txt')), edit('e', { kind: 'watching' }, { ...at('opt/e.txt'), unsent: true })];
    const { list, change } = core([edit('a'), edit('b'), ...others]);
    await list.begin('sftp://test-server/srv/a.txt', 'auto');
    const uploaded = vi.fn();
    const stop = list.onUploaded(uploaded);
    await change([edit('a', { kind: 'uploading' }), edit('b'), ...others]);
    expect(uploaded).not.toHaveBeenCalled();
    // Two in one folder are one change. `c` has ended with its upload, `e` as well, and `d` without one.
    await change([edit('a', { kind: 'watching' }, { uploadedAtMs: 5 }), edit('b', { kind: 'watching' }, { uploadedAtMs: 6 })]);
    expect(uploaded.mock.calls).toEqual([['sftp://test-server/srv'], ['sftp://test-server/etc'], ['sftp://test-server/opt']]);
    stop();
    await change([edit('a', { kind: 'watching' }, { uploadedAtMs: 7 })]);
    expect(uploaded).toHaveBeenCalledTimes(3);
  });
});
