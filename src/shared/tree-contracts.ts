import { z } from 'zod';
import { IpcFault } from './fault';
import { parsePath } from './contracts';
import { isRemotePath } from './remote-path';

// Folder trees: the names of the folders directly inside one folder. Mirrors src-tauri/src/domain/tree.rs.
export const MAX_TREE_FOLDERS = 10_000;

/** Names one read of one tree. A tree has its own id, never a pane's; a later read carries a higher `generation`. */
export const treeIdentitySchema = z.strictObject({
  treeId: z.string().regex(/^[A-Za-z0-9-]{1,80}$/), generation: z.number().int().min(1).max(Number.MAX_SAFE_INTEGER),
}).readonly();
export type TreeIdentity = z.infer<typeof treeIdentitySchema>;
export function parseTreeIdentity(value: unknown): TreeIdentity {
  const parsed = treeIdentitySchema.safeParse(value);
  if (!parsed.success) throw new IpcFault('invalid_request');
  return parsed.data;
}
export type ReadTreeFolder = Readonly<{ identity: TreeIdentity; path: string }>;
/** Checks a read before it is sent; the backend refuses the same things. */
export function parseReadTreeFolder(identity: TreeIdentity, path: string): ReadTreeFolder {
  return { identity: parseTreeIdentity(identity), path: parsePath(path) };
}

const replySchema = z.strictObject({
  identity: treeIdentitySchema,
  // Sorted as a file list sorts names.
  folders: z.array(z.string().min(1).max(32_768).refine(name => !/[/\0]/.test(name))).max(MAX_TREE_FOLDERS).readonly(),
  // A limit ended the read; the folder may hold more folders.
  capped: z.boolean(),
}).readonly();
export type TreeFolders = Readonly<{ folders: readonly string[]; capped: boolean }>;
/** The reply to the read `expected`. A reply to another read is stale. */
export function parseTreeFolders(value: unknown, expected: ReadTreeFolder): TreeFolders {
  const parsed = replySchema.safeParse(value);
  if (!parsed.success) throw new IpcFault('protocol_error');
  const { identity, folders, capped } = parsed.data;
  if (identity.treeId !== expected.identity.treeId || identity.generation !== expected.identity.generation) throw new IpcFault('stale_request');
  // On a server it is an ordinary character.
  if (!isRemotePath(expected.path) && folders.some(name => name.includes('\\'))) throw new IpcFault('protocol_error');
  return { folders, capped };
}

export interface TreeTransport {
  /** Reads the folder names in `path`, ending the tree's read before it. The tree's worker process starts with its first read. */
  read(identity: TreeIdentity, path: string): Promise<TreeFolders>;
  /** Ends the read `identity` if it is still running. */
  cancel(identity: TreeIdentity): Promise<void>;
  /** Ends the tree's worker and refuses its reads older than `identity`. */
  close(identity: TreeIdentity): Promise<void>;
}
