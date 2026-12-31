import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const tauri = vi.hoisted(() => ({ invoke: vi.fn(), isTauri: vi.fn(() => true) }));
vi.mock('@tauri-apps/api/core', () => tauri);

// `the_window_reads_what_it_gets` in Rust compares its own replies with the same file.
import replies from '../../../tests/fixtures/remote-replies.json';
import { resetClientLogForTest } from '../../shared/client-log';
import { IpcFault } from '../../shared/fault';
import { listServerJobs, readServerOutcomes, serverJobKinds } from './server-job-client';

beforeEach(() => { tauri.invoke.mockReset(); resetClientLogForTest(); });
afterEach(() => vi.clearAllMocks());

describe('the jobs with servers', () => {
  it('reads the list as the core writes it', async () => {
    tauri.invoke.mockResolvedValueOnce(replies.jobs);
    // What is left out while it is zero counts as zero.
    expect(await listServerJobs()).toEqual([{ ...replies.jobs[0], entriesRemoved: 0 }, replies.jobs[1]]);
    expect(tauri.invoke.mock.calls).toEqual([['list_transfers']]);
    expect(serverJobKinds).toEqual(replies.kinds);
  });

  it('reads the results in pages, all or only the problems', async () => {
    tauri.invoke.mockResolvedValue(replies.outcomes);
    expect(await readServerOutcomes('job-1', 0, 'all')).toEqual(replies.outcomes);
    await readServerOutcomes('job-1', 16, 'problems');
    expect(tauri.invoke.mock.calls).toEqual([
      ['read_transfer_outcomes', { id: 'job-1', offset: 0, limit: 16, filter: 'all' }],
      ['read_transfer_outcomes', { id: 'job-1', offset: 16, limit: 16, filter: 'problems' }],
    ]);
  });

  it('refuses what is not a job with a server', async () => {
    const [job] = replies.jobs, { server: _, ...nowhere } = job;
    for (const reply of [{ ...job, kind: 'copy' }, nowhere, { ...job, rootsCompleted: 3 }, { ...job, failure: { code: 'unheard_of' } }]) {
      tauri.invoke.mockResolvedValueOnce([reply]);
      await expect(listServerJobs()).rejects.toEqual(new IpcFault('protocol_error'));
    }
  });
});
