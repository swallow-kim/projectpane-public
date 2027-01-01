import { z } from 'zod';
import type { Entry } from './contracts';
import { getLanguage } from './i18n';
import { call, run } from './remote-ipc';

// The commands for files on servers over SSH. What takes long goes on as a job
// under the id it was started with, see `features/operations/server-job-client.ts`.

/** Some of the items in a folder on a server. */
export interface ServerItems { readonly folder: string; readonly names: readonly string[] }
/**
 * `kinds` is what the row of each one showed: `link` for any link, also for one that leads to a folder. Nothing is
 * deleted, and no permissions change, when it is something else by then.
 */
export interface KnownItems extends ServerItems { readonly kinds: readonly Entry['kind'][] }
/** What is copied: items on a server, or those of this PC in a sealed capture. */
export type TransferItems = ServerItems | { readonly capture: string };
/** What to do with names that are taken. `skip` leaves out what they are of, a folder with everything in it. Folders only become one with `overwrite`, which there is not on this PC. */
export type TransferChoice = 'overwrite' | 'skip' | 'new_name';

const count = z.number().int().nonnegative();
const planSchema = z.strictObject({
  id: z.string(), files: count, folders: count, bytes: count,
  conflictCount: count,
  /** The first names that are taken, each from the chosen item on, such as `site/index.html`. */
  conflicts: z.array(z.strictObject({ name: z.string(), folder: z.boolean() })).max(100),
  /** Those that are not copied whatever the person chooses. */
  skippedCount: count,
}).readonly();
export type TransferPlan = z.infer<typeof planSchema>;

/** Looks at everything that would be copied to `target`, a folder of this PC or on a server. Nothing is copied yet. */
export const planTransfer = (id: string, items: TransferItems, target: string) => call(planSchema, 'plan_transfer', { id, items, target });
/** Copies what was planned. */
export const startTransfer = (id: string, choice: TransferChoice) => run('start_transfer', { id, choice, language: getLanguage() });
/** Ends a job, or gives up a plan or a job that was asked for and has not begun. */
export const cancelTransfer = (id: string) => run('cancel_transfer', { id });
/** Moves items into another folder of their server. Those whose name is taken there stay where they are. */
export const moveOnServer = (id: string, items: ServerItems, target: string) => run('remote_move', { id, items, target });
/** Deletes items for good, with everything in them. */
export const deleteOnServer = (id: string, items: KnownItems) => run('remote_delete', { id, items });
/** Changes the permissions of items, with `recursive` also of everything in the folders. */
export const setServerMode = (id: string, items: KnownItems, change: { readonly set: number; readonly clear: number }, recursive: boolean) => run('remote_set_mode', { id, items, change, recursive });
/** Makes an empty file or folder; its path is the answer. */
export const createOnServer = (folder: string, name: string, kind: 'file' | 'folder') => call(z.string(), 'remote_create', { folder, name, kind });
/** Gives the item `name` of a folder another name; the new path is the answer. */
export const renameOnServer = (folder: string, name: string, newName: string) => call(z.string(), 'remote_rename', { folder, name, newName });
