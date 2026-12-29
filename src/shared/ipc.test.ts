import { beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import fixture from '../../tests/fixtures/ipc-contract.json';
import { parseIdentity } from './contracts';
import { IpcFault } from './fault';
import { listExtensionItems, openItemsIn, runExtensionItem, transport } from './ipc';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(), isTauri: () => true }));
beforeEach(() => vi.resetAllMocks());
const identity = parseIdentity(fixture.validReply.identity);

it('validates responses through the real adapter and preserves structured errors', async () => {
  vi.mocked(invoke).mockResolvedValueOnce(fixture.validReply);
  expect((await transport.start(identity, '/fixture')).batch.total).toBe(1);
  vi.mocked(invoke).mockRejectedValueOnce({ code: 'timeout' });
  await expect(transport.read(identity, null)).rejects.toEqual(new IpcFault('timeout'));
  vi.mocked(invoke).mockResolvedValueOnce({ ...fixture.validReply, batch: { ...fixture.validReply.batch, total: -1 } });
  await expect(transport.read(identity, 0)).rejects.toEqual(new IpcFault('protocol_error'));
});

it('never sends invalid requests and checks cancellation acknowledgement', async () => {
  await expect(transport.start(identity, '')).rejects.toEqual(new IpcFault('invalid_path'));
  await expect(transport.read(identity, -1)).rejects.toEqual(new IpcFault('invalid_request'));
  expect(invoke).not.toHaveBeenCalled();
  vi.mocked(invoke).mockResolvedValueOnce(null);
  await expect(transport.cancel(identity)).resolves.toBeUndefined();
  vi.mocked(invoke).mockResolvedValueOnce(true);
  await expect(transport.cancel(identity)).rejects.toEqual(new IpcFault('protocol_error'));
});

it('opens entries in a program by their ids only, and never an empty or oversized selection', async () => {
  vi.mocked(invoke).mockResolvedValueOnce(null);
  await openItemsIn(identity, ['entry-0', 'entry-1'], 'vscode');
  expect(invoke).toHaveBeenCalledExactlyOnceWith('open_items_in', { identity, entryIds: ['entry-0', 'entry-1'], program: 'vscode' });
  vi.mocked(invoke).mockRejectedValueOnce({ code: 'not_found' });
  await expect(openItemsIn(identity, ['entry-0'], 'visual_studio')).rejects.toEqual(new IpcFault('not_found'));
  vi.mocked(invoke).mockClear();
  await expect(openItemsIn(identity, [], 'vscode')).rejects.toEqual(new IpcFault('invalid_request'));
  await expect(openItemsIn(identity, Array.from({ length: 129 }, (_, index) => `entry-${index}`), 'vscode')).rejects.toEqual(new IpcFault('invalid_request'));
  expect(invoke).not.toHaveBeenCalled();
});

it('asks for the items of extensions and runs one by entry and program ids only', async () => {
  const zip = { label: 'Zip', command: 1, disabled: false, children: [] };
  const found = [{ program: 'ext:alzip', class: '{4EB37360-49E8-11D3-95B5-004033382980}', items: [zip] }];
  vi.mocked(invoke).mockResolvedValueOnce(found);
  expect(await listExtensionItems(identity, ['entry-1', 'entry-0'], ['ext:alzip'])).toEqual(found);
  expect(invoke).toHaveBeenLastCalledWith('list_extension_items', { identity, entryIds: ['entry-1', 'entry-0'], programs: ['ext:alzip'] });
  const item = { program: 'ext:alzip', class: '{4EB37360-49E8-11D3-95B5-004033382980}', command: 1, label: 'Zip' };
  vi.mocked(invoke).mockResolvedValueOnce(true);
  expect(await runExtensionItem(identity, [], item)).toBe(true);
  expect(invoke).toHaveBeenLastCalledWith('run_extension_item', { identity, entryIds: [], ...item });
  vi.mocked(invoke).mockClear();
  const many = Array.from({ length: 129 }, (_, index) => `entry-${index}`);
  await expect(listExtensionItems(identity, many, ['ext:alzip'])).rejects.toEqual(new IpcFault('invalid_request'));
  await expect(listExtensionItems(identity, [], [])).rejects.toEqual(new IpcFault('invalid_request'));
  await expect(runExtensionItem(identity, many, item)).rejects.toEqual(new IpcFault('invalid_request'));
  expect(invoke).not.toHaveBeenCalled();
});
