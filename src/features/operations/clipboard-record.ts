import type { TransferMode, TransferPreview } from '../../shared/operations';
import type { ServerItems } from '../../shared/remote-files-ipc';
import type { ClipboardState } from './clipboard-client';

export type WindowsWrite =
  | { readonly kind: 'written'; readonly sequence: number }
  | { readonly kind: 'not_written'; readonly sequenceBefore: number | null };
/** Items on a server: they are not collected, only remembered, and no other program gets them. */
export type ServerTransfer = { readonly mode: TransferMode; readonly count: number; readonly items: ServerItems };
export type ClipboardRecord = {
  readonly transfer: TransferPreview | ServerTransfer;
  readonly copyFallback?: TransferPreview;
  /** Set when a cut was switched to a copy: pasting it always asks first. */
  readonly fallbackCode?: string;
  readonly marker: string;
  readonly windows: WindowsWrite;
};
export type PasteSource = 'record' | 'cut_expired' | 'stale_marker' | 'windows_copy' | 'windows_cut' | 'unsupported' | 'nothing' | 'unavailable';

/**
 * Decides whether a paste uses the app's own record or what Windows holds, from the record and the clipboard's current state.
 * `before` is the clipboard's number before that was read, which raises it when another program makes its list of files for it.
 */
export function choosePasteSource(record: ClipboardRecord | null, state: ClipboardState | null, before = state?.sequence ?? null): PasteSource {
  if (state === null) return 'unavailable';
  if (record) {
    // The clipboard number may advance after the app's own write, so its marker decides, even
    // when the write was reported as failed after the marker reached Windows.
    if (state.marker === record.marker) return 'record';
    if (record.windows.kind === 'not_written' && record.windows.sequenceBefore !== null && before === record.windows.sequenceBefore) return 'record';
    if (record.transfer.mode === 'move') return 'cut_expired';
  }
  if (state.marker !== null && !state.files) return 'stale_marker';
  if (!state.files) return 'nothing';
  if (state.intent === 'move') return 'windows_cut';
  if (state.intent === 'link') return 'unsupported';
  return 'windows_copy';
}
