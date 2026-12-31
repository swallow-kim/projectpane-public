import { invoke } from '../../shared/client-log';
import { z } from 'zod';
import { getLanguage } from '../../shared/i18n';
import { identitySchema } from '../../shared/contracts';
import { entryIdSchema } from '../../shared/listing-view';
import { IpcFault } from '../../shared/fault';
import { operationCountsSchema, type OperationSelection } from '../../shared/operations';
import { normalizeAbsolutePath, normalizeRelativePath } from '../../shared/projects-path';
import { normalizeExplorerPath } from './native-drop';
import { ownChanges } from './own-changes';

const token = z.string().regex(/^[A-Za-z0-9-]{1,80}$/);
const count = z.number().int().nonnegative().max(Number.MAX_SAFE_INTEGER);
const captureSchema = z.strictObject({ id: token, count, sealed: z.boolean() });
export type CopyCapture = z.infer<typeof captureSchema>;
export const copyJobSchema = z.strictObject({ id: token, projectId: token.nullable(), status: z.enum(['running', 'cancel_requested', 'succeeded', 'failed', 'cancelled', 'interrupted_unknown']), counts: operationCountsSchema, rootsTotal: count, rootsCompleted: count, outcomeCount: count, journalSaved: z.boolean(), failure: z.strictObject({ code: z.string() }).optional(), bytesCopied: count, bytesFound: count, scanComplete: z.boolean(),
  // The service omits both for a copy job, and `entriesRemoved` while it is zero.
  kind: z.enum(['copy', 'recycle', 'delete']).default('copy'), entriesRemoved: z.number().int().nonnegative().default(0) }).refine(v => v.rootsCompleted <= v.rootsTotal);
export type CopyJob = z.infer<typeof copyJobSchema>;
// The names of the copies are there only when new names were asked for, and not for a very long list.
const startedCopySchema = copyJobSchema.safeExtend({ copyNames: z.array(z.string().min(1).max(255)).default([]) });
export type StartedCopy = z.infer<typeof startedCopySchema>;
export type DeleteMode = 'recycle' | 'permanent';
export const captureSummarySchema = z.strictObject({ count: z.number().int().positive(), folders: z.number().int().nonnegative(), files: z.number().int().nonnegative(), sample: z.array(z.string().min(1)).max(16), fixedLocal: z.boolean() });
export type CaptureSummary = z.infer<typeof captureSummarySchema>;
const outcomeSchema = z.strictObject({ source: z.string().max(32768), destination: z.string().max(32768).nullable(), status: z.enum(['changed', 'skipped', 'failed', 'unknown']), hresult: z.number().int() });
const pageSchema = z.strictObject({ items: z.array(outcomeSchema).max(128), nextOffset: count, done: z.boolean(), failure: z.strictObject({ code: z.string() }).optional() });
export type CopyOutcomePage = z.infer<typeof pageSchema>;
async function call<T>(command: string, request: unknown, schema: z.ZodType<T>): Promise<T> {
  return checked(await invoke(command, request === undefined ? {} : { request }), schema);
}
function checked<T>(value: unknown, schema: z.ZodType<T>): T {
  const result = schema.safeParse(value);
  if (!result.success || new TextEncoder().encode(JSON.stringify(value)).byteLength >= 256 * 1024) throw new IpcFault('protocol_error');
  return result.data;
}
export const discardCopyCapture = (id: string) => invoke('discard_copy_capture', { request: { id } });
// Bound each IPC packet, not the total operation. Long UNC paths may need fewer
// than 128 roots. A failed append never starts copying or retries automatically.
export function copyChunks<T>(values: readonly T[], payload: (chunk: T[]) => unknown): T[][] {
  const chunks: T[][] = [];
  const encoder = new TextEncoder();
  const append = (chunk: T[]) => {
    if (encoder.encode(JSON.stringify(payload(chunk))).byteLength < 60 * 1024) { chunks.push(chunk); return; }
    if (chunk.length <= 1) throw new IpcFault('payload_limit');
    const middle = Math.floor(chunk.length / 2);
    append(chunk.slice(0, middle)); append(chunk.slice(middle));
  };
  for (let offset = 0; offset < values.length; offset += 128) append(values.slice(offset, offset + 128));
  return chunks;
}
export async function stageCopy(source: OperationSelection | readonly string[], current: () => boolean = () => true): Promise<CopyCapture> {
  const selection = !Array.isArray(source) ? source as OperationSelection : null;
  if (selection && (!identitySchema.safeParse(selection.identity).success || !selection.entryIds.every(id => entryIdSchema.safeParse(id).success) || new Set(selection.entryIds).size !== selection.entryIds.length)) throw new IpcFault('invalid_request');
  const values = selection ? selection.entryIds : (source as readonly string[]).map(normalizeExplorerPath);
  if (!values.length) throw new IpcFault('invalid_request');
  const capture = await call('begin_copy_capture', undefined, captureSchema);
  try {
    const request = (chunk: string[]) => ({ id: capture.id, ...(selection ? { selection: { identity: selection.identity, entryIds: chunk } } : { paths: chunk }) });
    let appended = 0;
    for (const chunk of copyChunks(values, request)) {
      if (!current()) throw new IpcFault('cancelled');
      const result = await call('append_copy_capture', request(chunk), captureSchema);
      appended += chunk.length;
      if (result.id !== capture.id || result.count !== appended || result.sealed) throw new IpcFault('protocol_error');
    }
    if (!current()) throw new IpcFault('cancelled');
    const sealed = await call('seal_copy_capture', { id: capture.id }, captureSchema);
    if (!sealed.sealed || sealed.count !== values.length || sealed.id !== capture.id) throw new IpcFault('protocol_error');
    return sealed;
  } catch (error) { await discardCopyCapture(capture.id).catch(() => {}); throw error; }
}
/**
 * Captures the files on the Windows clipboard as long as it has the number `sequence`: something else there since then
 * is not what the person has seen. A cut is taken only when `acceptCut` says this app asked for it.
 */
export async function captureCopyClipboard(sequence: number, acceptCut = false) {
  const capture = checked(await invoke('capture_copy_clipboard', { acceptCut, sequence }), captureSchema);
  if (!capture.sealed || !capture.count) throw new IpcFault('protocol_error');
  return capture;
}
/** What a sealed capture holds, read from its list; the service opens no item. */
export async function describeCapture(captureId: string): Promise<CaptureSummary> {
  const summary = await call('describe_copy_capture', { id: captureId }, captureSummarySchema);
  if (summary.folders + summary.files !== summary.count || summary.sample.length > summary.count) throw new IpcFault('protocol_error');
  return summary;
}
export const exportCopyCapture = (id: string, action: 'drag') => call('export_copy_capture', { id, action }, z.boolean());
/**
 * What happens to an item whose name is taken in the destination; without any of these the copy does not start.
 * `name` names the one item; `skipExisting` leaves such items out; `newNames` gives their copies a new name:
 * only items copied into the folder they are in, or all.
 */
export type CopyOptions = { readonly name?: string; readonly skipExisting?: boolean; readonly newNames?: 'own_folder' | 'all' };
export async function beginCopyJob(captureId: string, destination: string, projectId: string | null, { name, skipExisting = false, newNames }: CopyOptions = {}): Promise<StartedCopy> {
  try {
    normalizeAbsolutePath(destination);
    if ([name !== undefined, skipExisting, newNames !== undefined].filter(Boolean).length > 1) throw new Error();
    if (name !== undefined) {
      if (!name || name.length > 255 || /[/\\]/.test(name) || normalizeRelativePath(name) !== name) throw new Error();
      normalizeRelativePath(name.split('.')[0]?.replace(/ +$/, '') ?? '');
      normalizeAbsolutePath(`${destination}\\${name}`);
    }
  } catch { throw new IpcFault('invalid_path'); }
  // The destination is the folder this job changes: its watch changes are the app's own.
  const request = { captureId, destination, projectId, conflictPolicy: skipExisting ? 'skip' : 'fail', ...(name !== undefined ? { name } : {}) };
  return ownChanges.run('job', [destination], async () => checked(await invoke('begin_copy_job', {
    request, ...(newNames ? { newNames: { scope: newNames, language: getLanguage() } } : {}) }), startedCopySchema), job => job.id);
}
/** Starts a recycle or permanent delete of a sealed capture's items; `folders` are the folders that hold them. */
export async function beginDeleteJob(captureId: string, mode: DeleteMode, projectId: string | null, folders: readonly string[] = []): Promise<CopyJob> {
  const job = await ownChanges.run('job', folders, () => call('begin_delete_job', { captureId, mode, projectId }, copyJobSchema), started => started.id);
  if (job.kind !== (mode === 'recycle' ? 'recycle' : 'delete') || job.projectId !== projectId) throw new IpcFault('protocol_error');
  return job;
}
export const listCopyJobs = () => call('list_copy_jobs', undefined, z.array(copyJobSchema).max(256));
export const cancelCopyJob = (id: string) => call('cancel_copy_job', { id }, copyJobSchema);
export type CopyOutcomeFilter = 'all' | 'problems';
/** The most empty filtered pages skipped in one read; each spent its scan budget. */
export const MAX_FILTER_HOPS = 32;
export async function readCopyOutcomes(id: string, offset: number, filter: CopyOutcomeFilter = 'all'): Promise<CopyOutcomePage> {
  let hops = 0;
  for (;;) {
    const page = await call('read_copy_job_outcomes', { id, offset, limit: 16, filter }, pageSchema);
    if (page.nextOffset < offset || (page.items.length > 0 && page.nextOffset === offset)) throw new IpcFault('protocol_error');
    if (filter === 'problems' && page.items.length === 0 && !page.done && page.nextOffset > offset && hops < MAX_FILTER_HOPS) { hops++; offset = page.nextOffset; continue; }
    return page;
  }
}
export const copyJobActive = (job: Pick<CopyJob, 'status'>) => job.status === 'running' || job.status === 'cancel_requested';
/**
 * Follows the job lists as they are read and calls `finished` once, with those jobs, for a read in
 * which a copy, recycle or delete job reached a finished state. The first read is
 * the baseline: jobs already finished then, such as before the window loaded, are not reported.
 */
export function jobFinishes<Job extends Pick<CopyJob, 'id' | 'status'> = CopyJob>(finished: (jobs: readonly Job[]) => void): (jobs: readonly Job[]) => void {
  let previous: ReadonlyMap<string, CopyJob['status']> | null = null;
  return jobs => {
    const last = previous;
    previous = new Map(jobs.map(job => [job.id, job.status]));
    const ended = last ? jobs.filter(job => !copyJobActive(job) && last.get(job.id) !== job.status) : [];
    if (ended.length) finished(ended);
  };
}
