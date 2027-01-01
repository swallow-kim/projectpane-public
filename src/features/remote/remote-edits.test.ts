import { describe, expect, it, vi } from 'vitest';
import type { EditView } from '../../shared/remote-edit-ipc';
import { RemoteEditList } from './remote-edits';

const edit = (id: string, state: EditView['state'] = { kind: 'watching' }, more: Partial<EditView> = {}): EditView => ({
  id, path: `sftp://test-server/srv/${id}.txt`, state, uploadedAtMs: null,
  opened: { size: 3, mtime: 1_798_000_000 }, mine: { size: 3, modifiedMs: 1_798_000_000_000 }, unsent: false, broken: false, ...more,
});

function core(edits: readonly EditView[] = []) {
  const told: (() => void)[] = [];
  const service = {
    edits,
    listen: vi.fn(async (changed: () => void) => { told.push(changed); }),
    list: vi.fn(async () => service.edits),
    begin: vi.fn(async (path: string) => service.edits.find(edit => edit.path === path) ?? edit('new')),
  };
  /** The core has changed something, and the window has read it. */
  const change = async (next: readonly EditView[]) => { service.edits = next; for (const changed of told) changed(); await vi.waitFor(() => expect(list.current()).toEqual(next)); };
  const list = new RemoteEditList(service);
  return { service, list, change };
}

describe('the files on servers that are edited on this PC', () => {
  it('costs one question at the start when there are none', async () => {
    const { service, list } = core();
    await list.look();
    await list.refresh();
    expect(service.list).toHaveBeenCalledTimes(1);
    expect(service.listen).not.toHaveBeenCalled();
    expect(list.shown()).toEqual({ list: false, conflict: null });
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
    const { service, list, change } = core();
    await list.begin('sftp://test-server/srv/new.txt', 'auto');
    expect(service.begin).toHaveBeenCalledWith('sftp://test-server/srv/new.txt', 'auto');
    expect(service.listen.mock.invocationCallOrder[0]).toBeLessThan(service.begin.mock.invocationCallOrder[0] ?? 0);
    await change([edit('new', { kind: 'uploading' })]);
    expect(list.shown()).toEqual({ list: false, conflict: null });
    // The editor can have made an ended one again.
    service.edits = [edit('new', { kind: 'leftover' })];
    await list.refresh();
    expect(list.current()).toEqual(service.edits);
  });

  it('asks what should become of a file instead of opening it', async () => {
    const { list } = core([edit('a', { kind: 'conflict', server: null }), edit('b', { kind: 'leftover' })]);
    await list.begin('sftp://test-server/srv/a.txt', 'auto');
    expect(list.shown()).toEqual({ list: false, conflict: 'a' });
    list.show({ conflict: null });
    await list.begin('sftp://test-server/srv/b.txt', 'auto');
    expect(list.shown()).toEqual({ list: true, conflict: null });
  });

  it('knows the file that it asks about', async () => {
    const { service, list } = core(), asked = edit('a', { kind: 'conflict', server: null });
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
