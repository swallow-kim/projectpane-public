import { z } from 'zod';
import { IpcFault, nativeFaultCodes } from './fault';
import { parsePath } from './contracts';
import { entryIdSchema } from './listing-view';

// File name search under one folder. Mirrors src-tauri/src/domain/search.rs.
export const MAX_SEARCH_VISITED = 50_000;
export const MAX_SEARCH_RESULTS = 2_000;
export const SEARCH_PAGE_SIZE = 256;
export const MAX_SEARCH_QUERY_UNITS = 256;
export const MAX_SEARCH_EXCLUDES = 64;
const MAX_SEARCH_EXCLUDE_UNITS = 255;
const integer = (max: number, min = 0) => z.number().int().min(min).max(max);

/** Names one search. A later search carries a higher `generation`. */
export const searchIdentitySchema = z.strictObject({
  searchId: z.string().regex(/^[A-Za-z0-9-]{1,80}$/), generation: integer(Number.MAX_SAFE_INTEGER, 1),
}).readonly();
export type SearchIdentity = z.infer<typeof searchIdentitySchema>;
export function parseSearchIdentity(value: unknown): SearchIdentity {
  const parsed = searchIdentitySchema.safeParse(value);
  if (!parsed.success) throw new IpcFault('invalid_request');
  return parsed.data;
}
export function sameSearch(a: SearchIdentity, b: SearchIdentity): boolean {
  return a.searchId === b.searchId && a.generation === b.generation;
}

const querySchema = z.string().min(1).max(MAX_SEARCH_QUERY_UNITS).refine(value => !value.includes('\0'));
const excludeSchema = z.array(z.string().min(1).max(MAX_SEARCH_EXCLUDE_UNITS).refine(name => name !== '.' && name !== '..' && !/[\\/\0]/.test(name)))
  .max(MAX_SEARCH_EXCLUDES).readonly();
export type NameSearchRequest = Readonly<{ identity: SearchIdentity; root: string; query: string; exclude: readonly string[] }>;
/** Checks a search before it is sent; the backend refuses the same things. */
export function parseNameSearchRequest(identity: SearchIdentity, root: string, query: string, exclude: readonly string[]): NameSearchRequest {
  const terms = z.strictObject({ query: querySchema, exclude: excludeSchema }).safeParse({ query, exclude });
  if (!terms.success) throw new IpcFault('invalid_request');
  return { identity: parseSearchIdentity(identity), root: parsePath(root), query: terms.data.query, exclude: terms.data.exclude };
}
export function parseSearchOffset(value: unknown): number {
  const parsed = integer(MAX_SEARCH_RESULTS).safeParse(value);
  if (!parsed.success) throw new IpcFault('invalid_request');
  return parsed.data;
}

export const searchItemSchema = z.strictObject({
  /** Stays the same for this match for the life of its search. */
  id: z.string().min(1).max(32),
  name: z.string().min(1).max(32_768),
  /** Relative to the search root, separated by `\`, or by `/` on a server; it ends with `name`. */
  path: z.string().min(1).max(32_768),
  kind: z.enum(['file', 'folder', 'link', 'unknown']),
  modifiedAtMs: integer(8_640_000_000_000_000, -8_640_000_000_000_000).nullable(),
  sizeBytes: integer(Number.MAX_SAFE_INTEGER).nullable(),
  /** On a server: its id in a listing of its folder. Several can look the same there, so nobody takes one for another by its name. */
  entryId: entryIdSchema.optional(),
}).refine(item => item.path.endsWith(item.name)).readonly();
export type SearchItem = z.infer<typeof searchItemSchema>;

export const searchStatusSchema = z.enum(['running', 'complete', 'capped', 'cancelled', 'error']);
export type SearchStatus = z.infer<typeof searchStatusSchema>;
export const searchCapReasonSchema = z.enum(['visited_limit', 'result_limit']);
export type SearchCapReason = z.infer<typeof searchCapReasonSchema>;

export const searchBatchSchema = z.strictObject({
  offset: integer(MAX_SEARCH_RESULTS), items: z.array(searchItemSchema).max(SEARCH_PAGE_SIZE).readonly(),
  total: integer(MAX_SEARCH_RESULTS), visited: integer(MAX_SEARCH_VISITED), skippedDirectories: integer(MAX_SEARCH_VISITED + 1),
  status: searchStatusSchema, capReason: searchCapReasonSchema.nullable(), fault: z.enum(nativeFaultCodes).nullable(),
}).superRefine((batch, context) => {
  const statusOk = batch.status === 'capped' ? batch.capReason !== null && batch.fault === null
    : batch.status === 'error' ? batch.capReason === null && batch.fault !== null
    : batch.capReason === null && batch.fault === null;
  if (!statusOk || batch.offset + batch.items.length > batch.total) context.addIssue({ code: 'custom', message: 'Inconsistent search batch' });
}).readonly();
export type SearchBatch = z.infer<typeof searchBatchSchema>;
const searchReplySchema = z.strictObject({ identity: searchIdentitySchema, batch: searchBatchSchema }).readonly();
export type SearchReply = z.infer<typeof searchReplySchema>;

/** A reply to a start or a read of `expected`, answering `offset`. A reply of another search is stale. */
export function parseSearchReply(value: unknown, expected: SearchIdentity, offset: number): SearchReply {
  const parsed = searchReplySchema.safeParse(value);
  if (!parsed.success) throw new IpcFault('protocol_error');
  if (!sameSearch(parsed.data.identity, expected)) throw new IpcFault('stale_request');
  if (parsed.data.batch.offset !== offset) throw new IpcFault('protocol_error');
  return parsed.data;
}

export interface SearchTransport {
  /** Starts a search, ending the one before it. Every start spawns a worker process. */
  start(identity: SearchIdentity, root: string, query: string, exclude: readonly string[]): Promise<SearchReply>;
  /** The matches from `offset` on and how far the walk has come. */
  read(identity: SearchIdentity, offset: number): Promise<SearchReply>;
  cancel(identity: SearchIdentity): Promise<void>;
}
