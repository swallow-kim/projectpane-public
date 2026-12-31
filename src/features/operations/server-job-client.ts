import { z } from 'zod';
import { nativeFaultCodes } from '../../shared/fault';
import { call } from '../../shared/remote-ipc';
import { copyJobSchema, type CopyOutcomeFilter } from './copy-job-client';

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
export const readServerOutcomes = (id: string, offset: number, filter: CopyOutcomeFilter) => call(outcomesSchema, 'read_transfer_outcomes', { id, offset, limit: 16, filter });
