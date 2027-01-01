import { afterEach, expect, test, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
afterEach(() => vi.resetAllMocks());
import { clipboardSequence, markCutClipboard, newClipboardMarker, publishCopyCapture, readClipboardState } from './clipboard-client';

const invokeReturns = (value: unknown) => vi.mocked(invoke).mockResolvedValueOnce(value);
const lastInvoke = () => vi.mocked(invoke).mock.calls.at(-1);

test('readClipboardState accepts a well-formed state', async () => {
  invokeReturns({ sequence: 5, marker: '0f8fad5b-d9cb-469f-a165-70867728950e', files: true, intent: 'copy' });
  await expect(readClipboardState()).resolves.toEqual({ sequence: 5, marker: '0f8fad5b-d9cb-469f-a165-70867728950e', files: true, intent: 'copy' });
});
test('the state is that of a certain number only when files are to go to a server', async () => {
  const state = { sequence: 5, marker: null, files: true, intent: 'copy' };
  invokeReturns(state);
  await readClipboardState();
  expect(lastInvoke()).toEqual(['clipboard_state', {}]);
  invokeReturns(state);
  await expect(readClipboardState(4)).resolves.toEqual(state);
  expect(lastInvoke()).toEqual(['clipboard_state', { sequence: 4 }]);
});
test('readClipboardState rejects a zero sequence and unknown intents', async () => {
  invokeReturns({ sequence: 0, marker: null, files: true, intent: 'copy' });
  await expect(readClipboardState()).rejects.toMatchObject({ code: 'protocol_error' });
  invokeReturns({ sequence: 3, marker: null, files: true, intent: 'steal' });
  await expect(readClipboardState()).rejects.toMatchObject({ code: 'protocol_error' });
});
test('publishCopyCapture and markCutClipboard send the marker and return the sequence', async () => {
  invokeReturns(9);
  await expect(publishCopyCapture('capture-1', '0f8fad5b-d9cb-469f-a165-70867728950e')).resolves.toBe(9);
  expect(lastInvoke()).toEqual(['publish_copy_capture', { request: { id: 'capture-1', marker: '0f8fad5b-d9cb-469f-a165-70867728950e' } }]);
  invokeReturns(10);
  await expect(markCutClipboard('0f8fad5b-d9cb-469f-a165-70867728950e')).resolves.toBe(10);
  expect(lastInvoke()).toEqual(['mark_cut_clipboard', { marker: '0f8fad5b-d9cb-469f-a165-70867728950e' }]);
});
test('newClipboardMarker makes a fresh UUID each time', () => {
  const first = newClipboardMarker();
  expect(first).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/);
  expect(newClipboardMarker()).not.toBe(first);
});
test('clipboardSequence reads only the clipboard number', async () => {
  invokeReturns(12);
  await expect(clipboardSequence()).resolves.toBe(12);
  expect(lastInvoke()).toEqual(['clipboard_sequence', {}]);
  invokeReturns(0);
  await expect(clipboardSequence()).rejects.toMatchObject({ code: 'protocol_error' });
});
test('readClipboardState accepts any lowercase UUID-shaped marker, as the backend does', async () => {
  invokeReturns({ sequence: 5, marker: '00000000-0000-0000-0000-000000000000', files: false, intent: 'unspecified' });
  await expect(readClipboardState()).resolves.toMatchObject({ marker: '00000000-0000-0000-0000-000000000000' });
  invokeReturns({ sequence: 5, marker: '0F8FAD5B-D9CB-469F-A165-70867728950E', files: false, intent: 'unspecified' });
  await expect(readClipboardState()).rejects.toMatchObject({ code: 'protocol_error' });
});
