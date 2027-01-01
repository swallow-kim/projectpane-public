import { z } from 'zod';
import { nativeFaultCodes } from '../../shared/fault';
import { call } from '../../shared/remote-ipc';
import { copyJobSchema, type CopyOutcomeFilter } from './copy-job-client';
import type { JobOutcome } from './job-text';

// Jobs with servers over SSH: those that were started with the commands in
// shared/remote-files-ipc.ts. They are listed beside the jobs of this PC, but
// the core keeps them only until the app ends.

const { kind: _, failure: __, ...shape } = copyJobSchema.shape;
export const serverJobKinds = ['upload', 'download', 'server_copy', 'server_move', 'server_delete', 'server_mode'] as const;
const faultCode = z.enum(nativeFaultCodes);
const serverJobSchema = z.strictObject({ ...shape, kind: z.enum(serverJobKinds), failure: z.strictObject({ code: faultCode }).optional(), server: z.string(),
  // It has ended with results that `isUnclear` is true for, and none of them has been shown yet.
  unseen: z.boolean(),
  // It goes on, but another job that writes into files of the same machine comes first.
  waits: z.boolean() })
  .refine(job => job.rootsCompleted <= job.rootsTotal);
export type ServerJob = z.infer<typeof serverJobSchema>;

const outcomesSchema = z.strictObject({
  items: z.array(z.strictObject({ source: z.string(), destination: z.string().nullable(), status: z.enum(['changed', 'skipped', 'failed', 'unknown']), reason: faultCode.nullable() })),
  nextOffset: z.number().int().nonnegative(), done: z.boolean(),
});
export type ServerOutcomePage = z.infer<typeof outcomesSchema>;

export const listServerJobs = () => call(z.array(serverJobSchema), 'list_transfers');
/** How many results are shown at once, and how many the core gives at most. */
const PAGE = 16, MOST = 128;
export const readServerOutcomes = (id: string, offset: number, filter: CopyOutcomeFilter, limit = PAGE) => call(outcomesSchema, 'read_transfer_outcomes', { id, offset, limit, filter });
/** Tells the core that the page which was read with these is on the screen now. With an unclear result on it the job is not `unseen` any more. */
export const tellShown = (id: string, offset: number, filter: CopyOutcomeFilter) => call(outcomesSchema, 'read_transfer_outcomes', { id, offset, limit: PAGE, filter, shown: true });

/** A file that is not whole or was left over, or something that nobody knows about. Only jobs with servers give such results. */
export const isUnclear = (item: JobOutcome) => 'reason' in item && (item.status === 'unknown' || item.reason === 'partly_written' || item.reason === 'part_left');

/** The first problems of a job from `offset` on with an unclear one among them. */
async function unclearFrom(id: string, offset: number, limit: number): Promise<{ readonly offset: number; readonly value: ServerOutcomePage } | null> {
  for (;;) {
    const value = await readServerOutcomes(id, offset, 'problems', limit);
    if (value.items.some(isUnclear)) return { offset, value };
    if (value.done) return null;
    offset = value.nextOffset;
  }
}
/** The first page of a job with an unclear result. */
export async function unclearOf(job: ServerJob): Promise<{ readonly job: ServerJob; readonly offset: number; readonly value: ServerOutcomePage } | null> {
  const near = await unclearFrom(job.id, 0, MOST), page = near && await unclearFrom(job.id, near.offset, PAGE);
  return page && { job, ...page };
}
/** The same of the last job that has such results which nobody has seen. */
export async function findUnclear() {
  for (const job of (await listServerJobs()).reverse()) {
    const page = job.unseen ? await unclearOf(job) : null;
    if (page) return page;
  }
  return null;
}
