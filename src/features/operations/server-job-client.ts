import { z } from 'zod';
import { nativeFaultCodes } from '../../shared/fault';
import { call } from '../../shared/remote-ipc';
import { copyJobActive, copyJobSchema, type CopyOutcomeFilter } from './copy-job-client';

// Jobs with servers over SSH: those that were started with the commands in
// shared/remote-files-ipc.ts. They are listed beside the jobs of this PC, but
// the core keeps them only until the app ends.

const { kind: _, failure: __, ...shape } = copyJobSchema.shape;
export const serverJobKinds = ['upload', 'download', 'server_copy', 'server_move', 'server_delete', 'server_mode'] as const;
const faultCode = z.enum(nativeFaultCodes);
const serverJobSchema = z.strictObject({ ...shape, kind: z.enum(serverJobKinds), failure: z.strictObject({ code: faultCode }).optional(), server: z.string() })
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

/** The first problems of a job from `offset` on with a file on a server that is not whole, or something that nobody knows about. */
async function unclearFrom(id: string, offset: number, limit: number): Promise<{ readonly offset: number; readonly value: ServerOutcomePage } | null> {
  for (;;) {
    const value = await readServerOutcomes(id, offset, 'problems', limit);
    if (value.items.some(({ status, reason }) => status === 'unknown' || reason === 'partly_written' || reason === 'part_left')) return { offset, value };
    if (value.done) return null;
    offset = value.nextOffset;
  }
}
/** The page of results that tells of such an item, of the last job that has one. */
export async function findUnclear(): Promise<{ readonly job: ServerJob; readonly offset: number; readonly value: ServerOutcomePage } | null> {
  for (const job of (await listServerJobs()).reverse()) {
    if (copyJobActive(job) || job.counts.failed + job.counts.unknown === 0) continue;
    const near = await unclearFrom(job.id, 0, MOST), page = near && await unclearFrom(job.id, near.offset, PAGE);
    if (page) return { job, ...page };
  }
  return null;
}
