import { z } from 'zod';
import { nativeFaultCodes } from './fault';
import { getLanguage } from './i18n';
import { call, run } from './remote-ipc';

// The commands for files on servers that are edited with a program on this PC.
// Each has a copy here, and what is saved into that goes to the server by
// itself. After each change the core sends EDITS_EVENT.

const count = z.number().int().nonnegative();
/** How a file on a server was at some time. What the server does not tell is `null`; `mtime` counts seconds since 1970. */
const stampSchema = z.strictObject({ size: count.nullable(), mtime: count.nullable() });
const stateSchema = z.discriminatedUnion('kind', [
  z.strictObject({ kind: z.literal('opening') }),
  /** What is saved goes to the server. */
  z.strictObject({ kind: z.literal('watching') }),
  z.strictObject({ kind: z.literal('uploading') }),
  /** The file on the server is another one than the one that was opened; `null` when it is gone. */
  z.strictObject({ kind: z.literal('conflict'), server: stampSchema.nullable() }),
  z.strictObject({ kind: z.literal('failed'), code: z.enum(nativeFaultCodes) }),
  /** It was saved while the app was closed, or after the edit had ended. Nobody is known to have it open. */
  z.strictObject({ kind: z.literal('leftover') }),
]);
const editSchema = z.strictObject({
  id: z.string(), path: z.string(), state: stateSchema,
  uploadedAtMs: z.number().int().nullable(),
  /** The file on the server as it was opened or uploaded last. */
  opened: stampSchema,
  /** The copy; `null` when somebody has removed it. */
  mine: z.strictObject({ size: count, modifiedMs: z.number().int() }).nullable(),
  /** Something in the copy is not on the server yet. */
  unsent: z.boolean(),
  /** An upload has stopped halfway, so the file on the server is not whole until the next one. */
  broken: z.boolean(),
}).readonly();

export type RemoteStamp = z.infer<typeof stampSchema>;
export type EditView = z.infer<typeof editSchema>;
/** What files are edited with. `open_with` lets Windows ask, for one file. */
export type Editor = 'auto' | 'vscode' | 'notepad' | 'windows' | 'open_with';

/** Opens a file in an editor. One that waits for the person is only told. */
export const beginEdit = (path: string, editor: Editor) => call(editSchema, 'begin_edit', { path, editor });
export const listEdits = () => call(z.array(editSchema), 'list_edits');
/** Opens the copy once more, also when the server does not answer. */
export const reopenEdit = (id: string, editor: Editor) => run('reopen_edit', { id, editor });
/** Uploads after a conflict: beside the file, or into the place of what was shown. */
export const resolveEdit = (id: string, answer: 'new_name' | 'overwrite') => run('resolve_edit', { id, answer, language: getLanguage() });
/** Shows the file of the server beside the copy in VS Code. The question is about this version then. */
export const compareEdit = (id: string) => run('compare_edit', { id });
/** Uploads what was saved without waiting. */
export const uploadEdit = (id: string) => run('upload_edit', { id });
/** Ends an edit, after an upload when something was saved. */
export const finishEdit = (id: string) => run('finish_edit', { id });
/** Ends an edit and removes what was saved. */
export const discardEdit = (id: string) => run('discard_edit', { id });
