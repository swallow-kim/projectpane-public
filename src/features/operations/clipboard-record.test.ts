import { describe, expect, test } from 'vitest';
import type { TransferPreview } from '../../shared/operations';
import type { ClipboardState } from './clipboard-client';
import { choosePasteSource } from './clipboard-record';

const M = '0f8fad5b-d9cb-469f-a165-70867728950e';
const copy: TransferPreview = { token: 'c1', mode: 'copy', count: 2 };
const move: TransferPreview = { token: 'm1', mode: 'move', count: 2 };
const state = (sequence: number, marker: string | null, files = true, intent: ClipboardState['intent'] = 'copy'): ClipboardState => ({ sequence, marker, files, intent });

describe('choosePasteSource', () => {
  test('uses the record while the clipboard still holds its own write', () =>
    expect(choosePasteSource({ transfer: copy, marker: M, windows: { kind: 'written', sequence: 7 } }, state(7, M))).toBe('record'));
  test('trusts its own marker even after the clipboard number advanced', () =>
    expect(choosePasteSource({ transfer: copy, marker: M, windows: { kind: 'written', sequence: 7 } }, state(8, M))).toBe('record'));
  test('uses Windows once another program changed the clipboard', () =>
    expect(choosePasteSource({ transfer: copy, marker: M, windows: { kind: 'written', sequence: 7 } }, state(8, null))).toBe('windows_copy'));
  test('does not trust an equal sequence with a foreign marker', () =>
    expect(choosePasteSource({ transfer: copy, marker: M, windows: { kind: 'written', sequence: 7 } }, state(7, '11111111-1111-4111-8111-111111111111'))).toBe('windows_copy'));
  test('uses an app-only record while the clipboard is unchanged since the failed write', () =>
    expect(choosePasteSource({ transfer: copy, marker: M, windows: { kind: 'not_written', sequenceBefore: 4 } }, state(4, null))).toBe('record'));
  test('drops an app-only record without a known sequence', () =>
    expect(choosePasteSource({ transfer: copy, marker: M, windows: { kind: 'not_written', sequenceBefore: null } }, state(4, null))).toBe('windows_copy'));
  test('expires a cut once the clipboard changed', () =>
    expect(choosePasteSource({ transfer: move, marker: M, windows: { kind: 'written', sequence: 7 } }, state(9, null))).toBe('cut_expired'));
  test('uses a cut while its marker is current', () =>
    expect(choosePasteSource({ transfer: move, marker: M, windows: { kind: 'written', sequence: 7 } }, state(7, M, false, 'unspecified'))).toBe('record'));
  test('explains a cut marker left without its record', () =>
    expect(choosePasteSource(null, state(7, M, false, 'unspecified'))).toBe('stale_marker'));
  test('reports nothing to paste when the clipboard has no files', () =>
    expect(choosePasteSource(null, state(3, null, false, 'unspecified'))).toBe('nothing'));
  test('asks before copying an external cut', () =>
    expect(choosePasteSource(null, state(3, null, true, 'move'))).toBe('windows_cut'));
  test('refuses a link request', () =>
    expect(choosePasteSource(null, state(3, null, true, 'link'))).toBe('unsupported'));
  test('uses an app-only record whose own marker reached Windows', () =>
    expect(choosePasteSource({ transfer: move, marker: M, windows: { kind: 'not_written', sequenceBefore: 4 } }, state(6, M, false, 'unspecified'))).toBe('record'));
  test('uses Windows once the clipboard changed after an app-only copy', () =>
    expect(choosePasteSource({ transfer: copy, marker: M, windows: { kind: 'not_written', sequenceBefore: 4 } }, state(6, null))).toBe('windows_copy'));
  test('expires an app-only cut once the clipboard changed', () =>
    expect(choosePasteSource({ transfer: move, marker: M, windows: { kind: 'not_written', sequenceBefore: 4 } }, state(6, null))).toBe('cut_expired'));
  test('uses an app-only cut while the clipboard is unchanged', () =>
    expect(choosePasteSource({ transfer: move, marker: M, windows: { kind: 'not_written', sequenceBefore: 4 } }, state(4, null))).toBe('record'));
  test('keeps an app-only record when only asking for the files of another program has raised the number', () => {
    const record = { transfer: copy, marker: M, windows: { kind: 'not_written', sequenceBefore: 4 } } as const;
    expect(choosePasteSource(record, state(6, null), 4)).toBe('record');
    // Another program had copied something before that.
    expect(choosePasteSource(record, state(6, null), 5)).toBe('windows_copy');
    expect(choosePasteSource(record, state(4, null), null)).toBe('windows_copy');
  });
  test('refuses to paste when the clipboard cannot be read', () =>
    expect(choosePasteSource({ transfer: copy, marker: M, windows: { kind: 'written', sequence: 7 } }, null)).toBe('unavailable'));
});
