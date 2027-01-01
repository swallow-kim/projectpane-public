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
  /** The file on the server is another one than the one that was opened; `null` when it is gone. `blocked` when something that is no file is in its place. */
  z.strictObject({ kind: z.literal('conflict'), server: stampSchema.nullable(), blocked: z.boolean() }),
  z.strictObject({ kind: z.literal('failed'), code: z.enum(nativeFaultCodes) }),
  /** It was saved while the app was closed, or after the edit had ended. Nobody is known to have it open. */
  z.strictObject({ kind: z.literal('leftover') }),
]);
const copySchema = z.strictObject({ size: count, modifiedMs: z.number().int() });
const editSchema = z.strictObject({
  id: z.string(), path: z.string(),
  /** Where the copy goes instead, as the person has decided. It is not there yet. */
  to: z.string().nullable(),
  state: stateSchema,
  uploadedAtMs: z.number().int().nullable(),
  /** The file on the server as it was opened or uploaded last. */
  opened: stampSchema,
  /** The copy; `null` when somebody has removed it. */
  mine: copySchema.nullable(),
  /** Something in the copy is not on the server yet. */
  unsent: z.boolean(),
  /** A program lets nobody read what was saved. */
  held: z.boolean(),
  /** An upload has stopped halfway, so the file on the server is not whole until the next one. */
  broken: z.boolean(),
  /** An earlier run has left it, and nobody has opened it in this one. */
  leftover: z.boolean(),
  /** What `discardEdit` needs to throw away nothing but this. */
  version: z.string(),
}).readonly();
/** A file of an earlier run that the app has no record of, so nobody knows its server. It can be opened and discarded as an edit. */
const lostSchema = z.strictObject({ id: z.string(), name: z.string(), mine: copySchema, version: z.string() }).readonly();
const listSchema = z.strictObject({ edits: z.array(editSchema), lost: z.array(lostSchema) }).readonly();

export type RemoteStamp = z.infer<typeof stampSchema>;
export type EditView = z.infer<typeof editSchema>;
export type LostEdit = z.infer<typeof lostSchema>;
export type EditList = z.infer<typeof listSchema>;
/** What files are edited with. `open_with` lets Windows ask, for one file. */
export type Editor = 'auto' | 'vscode' | 'notepad' | 'windows' | 'open_with';

/** Opens a file in an editor. One that waits for the person is only told. */
export const beginEdit = (path: string, editor: Editor) => call(editSchema, 'begin_edit', { path, editor });
/** Gives up a file that is still on its way here. */
export const cancelEditOpening = (id: string) => run('cancel_edit_opening', { id });
/** `null` when no file of a server was ever edited here. */
export const listEdits = () => call(listSchema.nullable(), 'list_edits');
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
/** Ends an edit and removes what was saved, if that still is the `version` that the person has seen. */
export const discardEdit = (id: string, version: string) => run('discard_edit', { id, version });
