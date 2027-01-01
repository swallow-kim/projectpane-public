import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const tauri = vi.hoisted(() => ({ invoke: vi.fn(), isTauri: vi.fn(() => true) }));
vi.mock('@tauri-apps/api/core', () => tauri);

// `the_window_reads_what_it_gets` in Rust compares its own replies with the same file.
import replies from '../../tests/fixtures/remote-replies.json';
import { resetClientLogForTest } from './client-log';
import { IpcFault } from './fault';
import { setLanguage } from './i18n';
import { beginEdit, cancelEditOpening, compareEdit, discardEdit, finishEdit, listEdits, reopenEdit, resolveEdit, uploadEdit } from './remote-edit-ipc';

beforeEach(() => { tauri.invoke.mockReset(); resetClientLogForTest(); });
afterEach(() => { setLanguage('ko'); vi.clearAllMocks(); });

describe('the commands for files that are edited on this PC', () => {
  it('sends what each command takes', async () => {
    tauri.invoke.mockResolvedValue(null);
    await cancelEditOpening('edit-1');
    await reopenEdit('edit-2', 'open_with');
    await resolveEdit('edit-3', 'new_name');
    setLanguage('en');
    await resolveEdit('edit-4', 'overwrite');
    await compareEdit('edit-5');
    await uploadEdit('edit-6');
    await finishEdit('edit-7');
    await discardEdit('edit-8', '12 5');
    expect(tauri.invoke.mock.calls).toEqual([
      ['cancel_edit_opening', { id: 'edit-1' }],
      ['reopen_edit', { id: 'edit-2', editor: 'open_with' }],
      ['resolve_edit', { id: 'edit-3', answer: 'new_name', language: 'ko' }],
      ['resolve_edit', { id: 'edit-4', answer: 'overwrite', language: 'en' }],
      ['compare_edit', { id: 'edit-5' }],
      ['upload_edit', { id: 'edit-6' }],
      ['finish_edit', { id: 'edit-7' }],
      ['discard_edit', { id: 'edit-8', version: '12 5' }],
    ]);
  });

  it('reads the list', async () => {
    tauri.invoke.mockResolvedValue(replies.edits);
    expect(await listEdits()).toEqual(replies.edits);
    // Nobody has ever edited a file of a server on this PC.
    tauri.invoke.mockResolvedValue(null);
    expect(await listEdits()).toBeNull();
    tauri.invoke.mockResolvedValue({ ...replies.edits, lost: undefined });
    await expect(listEdits()).rejects.toEqual(new IpcFault('protocol_error'));
  });

  it('reads the edit that was opened', async () => {
    const [edit] = replies.edits.edits;
    tauri.invoke.mockResolvedValue(edit);
    expect(await beginEdit(edit!.path, 'auto')).toEqual(edit);
    expect(tauri.invoke).toHaveBeenCalledWith('begin_edit', { path: edit!.path, editor: 'auto' });
  });
});
