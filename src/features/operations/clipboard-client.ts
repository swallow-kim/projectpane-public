import { invoke } from '../../shared/client-log';
import { z } from 'zod';
import { IpcFault } from '../../shared/fault';

// The same shape the backend accepts: lowercase hyphenated hex, version and variant bits unchecked.
const markerSchema = z.string().regex(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/);
export const clipboardIntentSchema = z.enum(['unspecified', 'copy', 'move', 'link']);
export const clipboardStateSchema = z.object({
  sequence: z.number().int().min(1).max(0xffff_ffff),
  marker: markerSchema.nullable(),
  files: z.boolean(),
  intent: clipboardIntentSchema,
}).strict();
export type ClipboardState = z.infer<typeof clipboardStateSchema>;
const sequenceSchema = z.number().int().min(1).max(0xffff_ffff);

async function parsed<T>(command: string, args: Record<string, unknown>, schema: z.ZodType<T>): Promise<T> {
  const result = schema.safeParse(await invoke(command, args));
  if (!result.success) throw new IpcFault('protocol_error');
  return result.data;
}
/** Only the clipboard's number; the backend never opens the clipboard for it. */
export function clipboardSequence(): Promise<number> {
  return parsed('clipboard_sequence', {}, sequenceSchema);
}
/**
 * The clipboard's number, this app's marker on it, whether it offers files and its drop effect; never the file list.
 * With `sequence`, for files that go to a server, it is about those that were there with that number. Their program makes its list
 * now, if it has not done so yet, and the new number that this gives stays.
 */
export function readClipboardState(sequence?: number): Promise<ClipboardState> {
  return parsed('clipboard_state', sequence === undefined ? {} : { sequence }, clipboardStateSchema);
}
/**
 * Puts a sealed capture's items on the Windows clipboard as a copy, tagged with `marker`.
 * The returned number is informational: the clipboard's number can still advance afterwards.
 */
export function publishCopyCapture(id: string, marker: string): Promise<number> {
  return parsed('publish_copy_capture', { request: { id, marker } }, sequenceSchema);
}
/** Puts only `marker` on the Windows clipboard to claim it for a cut held inside the app. The number is informational. */
export function markCutClipboard(marker: string): Promise<number> {
  return parsed('mark_cut_clipboard', { marker }, sequenceSchema);
}
export function newClipboardMarker(): string {
  return crypto.randomUUID();
}
