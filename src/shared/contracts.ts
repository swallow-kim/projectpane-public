import { z } from 'zod';
import { IpcFault } from './fault';
import { entryIdSchema, type ListingView } from './listing-view';
import { parseRemotePath } from './remote-path';

export const MAX_ENTRIES = 100_000;
export const MAX_FRAME = 256 * 1024;
/** The most names one sync applies; mirrors MAX_SYNC_CHANGES in src-tauri/src/domain/contracts.rs. */
export const MAX_SYNC_CHANGES = 1_500;
export const MAX_SNAPSHOT_BYTES = 32 * 1024 * 1024;
export const PAGE_SIZE = 64;
export const CACHE_PAGES = 8;
const integer = (max: number, min = 0) => z.number().int().min(min).max(max);
const token = z.string().regex(/^[A-Za-z0-9-]{1,80}$/);
const bytes = (value: string) => new TextEncoder().encode(value).byteLength;

export const identitySchema = z.strictObject({
  pane: integer(3), tabId: token.brand<'TabId'>(), requestId: token.brand<'RequestId'>(),
  generation: integer(Number.MAX_SAFE_INTEGER, 1),
}).readonly();
export type Identity = z.infer<typeof identitySchema>;

export function parseIdentity(value: unknown): Identity {
  const parsed = identitySchema.safeParse(value);
  if (!parsed.success) throw new IpcFault('invalid_request');
  return parsed.data;
}
export function sameRequest(a: Identity, b: Identity): boolean {
  return a.pane === b.pane && a.tabId === b.tabId && a.requestId === b.requestId && a.generation === b.generation;
}

/**
 * What only an entry on a server has: its permissions without the type, whether
 * it is a link (`kind` tells what that leads to), and whether its name cannot be
 * written in a path, so that nothing can be done with it.
 */
const remoteEntrySchema = z.strictObject({ mode: integer(0o7777), link: z.boolean(), locked: z.boolean() }).readonly();
export const entrySchema = z.strictObject({
  id: entryIdSchema, name: z.string().max(32_768),
  kind: z.enum(['file', 'folder', 'link', 'unknown']),
  modifiedAtMs: integer(8_640_000_000_000_000, -8_640_000_000_000_000).nullable(),
  sizeBytes: integer(Number.MAX_SAFE_INTEGER).nullable(),
  remote: remoteEntrySchema.optional(),
}).readonly();
export type Entry = z.infer<typeof entrySchema>;
export const capReasonSchema = z.enum(['entry_limit', 'snapshot_budget', 'payload_budget']);
export type CapReason = z.infer<typeof capReasonSchema>;
export const batchSchema = z.strictObject({
  offset: integer(MAX_ENTRIES), entries: z.array(entrySchema).max(PAGE_SIZE).readonly(),
  total: integer(MAX_ENTRIES), complete: z.boolean(), capped: z.boolean(),
  snapshotBytes: integer(MAX_SNAPSHOT_BYTES), capReason: capReasonSchema.nullable(),
  revision: integer(Number.MAX_SAFE_INTEGER),
}).superRefine((batch, context) => {
  if (batch.offset + batch.entries.length > batch.total || (batch.capped && !batch.complete) || batch.capped !== (batch.capReason !== null)) {
    context.addIssue({ code: 'custom', message: 'Inconsistent listing bounds' });
  }
  if (new Set(batch.entries.map(entry => entry.id)).size !== batch.entries.length) {
    context.addIssue({ code: 'custom', message: 'Repeated row identity' });
  }
}).readonly();
export type Batch = z.infer<typeof batchSchema>;
const replySchema = z.strictObject({ identity: identitySchema, batch: batchSchema }).readonly();
export type Reply = z.infer<typeof replySchema>;

export const fullReasonSchema = z.enum(['not_tracked', 'overflow', 'pending_limit', 'too_many', 'capped', 'root_changed', 'short_name', 'tracker_failed']);
export type FullReason = z.infer<typeof fullReasonSchema>;
export const syncReplySchema = z.strictObject({
  // `applied` is at most the backend's MAX_SYNC_CHANGES (domain/contracts.rs), and 0 when a full read is asked for.
  identity: identitySchema, revision: integer(Number.MAX_SAFE_INTEGER), total: integer(MAX_ENTRIES), applied: integer(MAX_SYNC_CHANGES),
  fullReason: fullReasonSchema.nullable(),
}).superRefine((reply, context) => {
  if (reply.fullReason !== null && reply.applied !== 0) context.addIssue({ code: 'custom', message: 'Applied changes with a full reason' });
}).readonly();
export type SyncReply = z.infer<typeof syncReplySchema>;
export function parseSyncReply(value: unknown, expected: Identity): SyncReply {
  const parsed = syncReplySchema.safeParse(value);
  if (!parsed.success) throw new IpcFault('protocol_error');
  if (!sameRequest(parsed.data.identity, expected)) throw new IpcFault('stale_request');
  return parsed.data;
}

const locatedSchema = z.strictObject({ identity: identitySchema, revision: integer(Number.MAX_SAFE_INTEGER), index: integer(MAX_ENTRIES - 1).nullable() }).readonly();
export type LocatedEntry = z.infer<typeof locatedSchema>;
export function parseLocated(value: unknown, expected: Identity): LocatedEntry {
  const parsed = locatedSchema.safeParse(value);
  if (!parsed.success) throw new IpcFault('protocol_error');
  if (!sameRequest(parsed.data.identity, expected)) throw new IpcFault('stale_request');
  return parsed.data;
}
/** The longest name prefix, in characters, a find-by-name request may carry. */
export const MAX_FIND_PREFIX = 64;
const findPrefixSchema = z.string().refine(value => { const length = Array.from(value).length; return length >= 1 && length <= MAX_FIND_PREFIX; });
export function parseFindPrefix(value: unknown): string {
  const parsed = findPrefixSchema.safeParse(value);
  if (!parsed.success) throw new IpcFault('invalid_request');
  return parsed.data;
}
// The position and id of the entry found are both null when no name matches.
const foundSchema = z.strictObject({ identity: identitySchema, revision: integer(Number.MAX_SAFE_INTEGER), index: integer(MAX_ENTRIES - 1).nullable(), entryId: entryIdSchema.nullable() })
  .refine(found => (found.index === null) === (found.entryId === null)).readonly();
export type FoundEntry = z.infer<typeof foundSchema>;
export function parseFound(value: unknown, expected: Identity): FoundEntry {
  const parsed = foundSchema.safeParse(value);
  if (!parsed.success) throw new IpcFault('protocol_error');
  if (!sameRequest(parsed.data.identity, expected)) throw new IpcFault('stale_request');
  return parsed.data;
}
const activationSchema = z.discriminatedUnion('kind', [
  // Windows has opened it, or it is on a server and still has to be opened here.
  z.strictObject({ identity: identitySchema, kind: z.literal('file'), path: z.string().max(32_768).refine(path => parseRemotePath(path) !== null).nullable() }),
  z.strictObject({ identity: identitySchema, kind: z.literal('folder'), path: z.string().min(1).max(32_768) }),
]).readonly();
export type Activation = z.infer<typeof activationSchema>;
export function parseActivation(value: unknown, expected: Identity): Activation {
  const parsed = activationSchema.safeParse(value);
  if (!parsed.success) throw new IpcFault('protocol_error');
  if (!sameRequest(parsed.data.identity, expected)) throw new IpcFault('stale_request');
  if (parsed.data.kind === 'folder') parsePath(parsed.data.path);
  return parsed.data;
}

/** How Windows is asked to open a file: its program, the "Open with" dialog, or elevated. */
export const launchVerbSchema = z.enum(['default', 'open_with', 'run_as']);
export type LaunchVerb = z.infer<typeof launchVerbSchema>;
/** What the empty-space menu opens the current folder in. */
export type FolderProgram = 'explorer' | 'powershell' | 'powershell7' | ItemProgram;
/** The programs the menu opens the selected files and folders in. */
export type ItemProgram = 'vscode' | 'visual_studio';
/** Programs and Windows take at most this many entries at once. */
export const MAX_ITEMS_AT_ONCE = 128;

/**
 * A program the right-click menu can offer: one the app knows (`vscode`), a
 * command registered in Windows (`verb:<key name>`), or every command
 * registered for one file type only (`verb-type`).
 */
const menuProgramSchema = z.strictObject({
  id: z.string().min(1).max(300),
  name: z.string().min(1).max(512),
  /** Offered for files and folders. */
  items: z.boolean(),
  /** Offered for a folder's empty space. */
  space: z.boolean(),
}).readonly();
export type MenuProgram = z.infer<typeof menuProgramSchema>;
export const MAX_MENU_PROGRAMS = 128;
export const MAX_STATIC_VERBS = 64;
/** `<file|folder|background>|<registry verb name>`; a key name has no backslash. */
const verbIdSchema = z.string().max(300).regex(/^(?:file|folder|background)\|[^\\]+$/);
/** A command Windows registers for a file type, folders or the folder background. */
const staticVerbSchema = z.strictObject({
  id: verbIdSchema,
  label: z.string().min(1).max(512),
  /** The `MenuProgram` whose setting shows or hides the command. */
  program: z.string().max(300).regex(/^(?:verb:[^\\]+|verb-type)$/),
}).readonly();
export type StaticVerb = z.infer<typeof staticVerbSchema>;
export function parseStaticVerbs(value: unknown): readonly StaticVerb[] {
  const parsed = z.array(staticVerbSchema).max(MAX_STATIC_VERBS).readonly().safeParse(value);
  if (!parsed.success || new Set(parsed.data.map(verb => verb.id)).size !== parsed.data.length) throw new IpcFault('protocol_error');
  return parsed.data;
}
const installedProgramsSchema = z.strictObject({
  programs: z.array(menuProgramSchema).max(MAX_MENU_PROGRAMS).readonly(),
  /** Registered for every file, for folders and for the empty space; those for one file type only are not here. */
  commands: z.array(staticVerbSchema).max(3 * MAX_STATIC_VERBS).readonly(),
}).readonly();
/** The programs the right-click menu can offer and the commands it can list without asking again. */
export type InstalledPrograms = z.infer<typeof installedProgramsSchema>;
export function parseInstalledPrograms(value: unknown): InstalledPrograms {
  const parsed = installedProgramsSchema.safeParse(value);
  const repeated = (items: readonly { readonly id: string }[]) => new Set(items.map(item => item.id)).size !== items.length;
  if (!parsed.success || repeated(parsed.data.programs) || repeated(parsed.data.commands)) throw new IpcFault('protocol_error');
  return parsed.data;
}
/** A command an extension of another program adds to the menu, or a submenu with `children`. */
export type ExtensionItem = {
  readonly label: string;
  /** The number to run it by; null for a submenu. */
  readonly command: number | null;
  readonly disabled: boolean;
  readonly children: readonly ExtensionItem[];
};
/** The app reads three levels of a menu, the menu itself included. */
const extensionItemSchema = (levels: number): z.ZodType<ExtensionItem> => z.strictObject({
  label: z.string().min(1).max(512),
  command: z.number().int().min(1).max(0x7fff).nullable(),
  disabled: z.boolean(),
  children: levels > 1 ? z.array(extensionItemSchema(levels - 1)).max(64).readonly() : z.array(z.never()).max(0).readonly(),
}).readonly().refine(item => (item.command === null) === item.children.length > 0);
const programItemsSchema = z.strictObject({
  /** The `MenuProgram` whose setting shows or hides the items. */
  program: z.string().max(300).regex(/^ext:[^]+$/),
  class: z.string().regex(/^\{[0-9A-F]{8}(?:-[0-9A-F]{4}){3}-[0-9A-F]{12}\}$/),
  items: z.array(extensionItemSchema(3)).min(1).max(64).readonly(),
}).readonly();
/** The items one extension of a program offers. */
export type ProgramItems = z.infer<typeof programItemsSchema>;
/** One of those items, as chosen in the menu. */
export type ChosenExtensionItem = { readonly program: string; readonly class: string; readonly command: number; readonly label: string };
export function parseProgramItems(value: unknown): readonly ProgramItems[] {
  const parsed = z.array(programItemsSchema).max(MAX_MENU_PROGRAMS).readonly().safeParse(value);
  if (!parsed.success || new Set(parsed.data.map(found => found.class)).size !== parsed.data.length) throw new IpcFault('protocol_error');
  return parsed.data;
}
export function parseVerbId(value: unknown): string {
  const parsed = verbIdSchema.safeParse(value);
  if (!parsed.success) throw new IpcFault('invalid_request');
  return parsed.data;
}

export function parseReply(value: unknown, expected: Identity): Reply {
  const parsed = replySchema.safeParse(value);
  if (!parsed.success || bytes(JSON.stringify(parsed.data)) >= MAX_FRAME) throw new IpcFault('protocol_error');
  if (!sameRequest(parsed.data.identity, expected)) throw new IpcFault('stale_request');
  return parsed.data;
}

const pathSchema = z.string().min(1).max(32_768).refine(value => !value.includes('\0') && bytes(value) <= 32_768);
export function parsePath(value: unknown): string {
  const parsed = pathSchema.safeParse(value);
  if (!parsed.success) throw new IpcFault('invalid_path');
  return parsed.data;
}
export function parseOffset(value: unknown): number | null {
  const parsed = integer(MAX_ENTRIES).nullable().safeParse(value);
  if (!parsed.success) throw new IpcFault('invalid_request');
  return parsed.data;
}

export const startupWarningSchema = z.enum(['state_unavailable', 'state_invalid', 'log_unavailable', 'window_restore_failed']);
export type StartupWarning = z.infer<typeof startupWarningSchema>;
export const startupSchema = z.strictObject({
  folders: z.array(pathSchema).max(4).readonly(),
  error: z.enum(['invalid_startup_args', 'startup_unavailable']).nullable(),
  warnings: z.array(startupWarningSchema).max(4).readonly(),
  // Which changes the service sends as events; without it every reader polls.
  push: z.strictObject({ watch: z.boolean(), operations: z.boolean(), copyJobs: z.boolean() }).readonly().optional(),
  // The language to begin in, only on a PC where the app was never used.
  firstLanguage: z.enum(['ko', 'en']).optional(),
}).refine(config => config.error === null || config.folders.length === 0).readonly();
export type StartupConfig = z.infer<typeof startupSchema>;

export interface Transport {
  /** `again`, for a folder on a server: connects even if that did not work the last time. */
  start(identity: Identity, path: string, view?: ListingView, trackChanges?: boolean, again?: boolean): Promise<Reply>;
  read(identity: Identity, offset: number | null): Promise<Reply>;
  cancel(identity: Identity): Promise<void>;
  /** Applies the changes the backend watched in the listed folder to its listing. */
  sync(identity: Identity): Promise<SyncReply>;
  setView(identity: Identity, view: ListingView): Promise<Reply>;
  locate(identity: Identity, entryId: string): Promise<LocatedEntry>;
  /** The first entry of the shown view after index `after`, wrapping around, whose name starts with `prefix`. */
  find(identity: Identity, prefix: string, after: number | null): Promise<FoundEntry>;
  activate(identity: Identity, entryId: string, verb?: LaunchVerb): Promise<Activation>;
}
