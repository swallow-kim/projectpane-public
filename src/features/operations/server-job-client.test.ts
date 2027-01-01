import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const tauri = vi.hoisted(() => ({ invoke: vi.fn(), isTauri: vi.fn(() => true) }));
vi.mock('@tauri-apps/api/core', () => tauri);

// `the_window_reads_what_it_gets` in Rust compares its own replies with the same file.
import replies from '../../../tests/fixtures/remote-replies.json';
import { resetClientLogForTest } from '../../shared/client-log';
import { IpcFault } from '../../shared/fault';
import { findUnclear, isUnclear, listServerJobs, readServerOutcomes, serverJobKinds, tellShown, type ServerOutcomePage } from './server-job-client';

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

  it('tells that a page is on the screen only when it is asked to', async () => {
    tauri.invoke.mockResolvedValue(replies.outcomes);
    await tellShown('job-1', 32, 'problems');
    // It is the page that is shown, so its results are the same.
    expect(tauri.invoke.mock.calls).toEqual([['read_transfer_outcomes', { id: 'job-1', offset: 32, limit: 16, filter: 'problems', shown: true }]]);
  });

  describe('that have left something behind which is not whole, or which nobody knows about', () => {
    type Item = ServerOutcomePage['items'][number];
    const item = (source: string, reason: Item['reason'], status: Item['status'] = 'failed'): Item => ({ source, destination: null, status, reason });
    const denied = (count: number) => Array.from({ length: count }, (_, index) => item(`${index}`, 'access_denied'));
    /** Answers as the core does. Nobody has seen the results yet unless it says so. */
    const core = (jobs: Readonly<Record<string, { readonly status?: string; readonly seen?: boolean; readonly items: readonly Item[] }>>) => tauri.invoke.mockImplementation(async (command: string, args?: { id: string; offset: number; limit: number }) => {
      if (command === 'list_transfers' || !args) return Object.entries(jobs).map(([id, { status = 'cancelled', seen = false, items }]) => ({ ...replies.jobs[1], id, status, unseen: status !== 'running' && !seen && items.some(isUnclear), counts: { changed: 0, skipped: 0, failed: items.length, unknown: 0 }, outcomeCount: items.length }));
      const { id, offset, limit } = args, { items } = jobs[id]!, nextOffset = Math.min(offset + limit, items.length);
      return { items: items.slice(offset, nextOffset), nextOffset, done: nextOffset === items.length };
    });

    it.each<[string, Item]>([
      ['a file that was written into', item('half', 'partly_written')], ['a temporary file', item('part', 'part_left')], ['one whose last answer never came', item('?', 'remote_disconnected', 'unknown')],
    ])('are found by %s', async (_, left) => {
      core({ before: { items: denied(1) }, it: { items: [...denied(2), left] }, after: { items: denied(3) }, whole: { items: [] } });
      expect(await findUnclear()).toMatchObject({ job: { id: 'it' }, offset: 0, value: { items: [...denied(2), left], done: true } });
      const read = tauri.invoke.mock.calls.flatMap(([, args]) => args === undefined ? [] : [args as { id: string }]);
      expect(new Set(read.map(({ id }) => id))).toEqual(new Set(['it']));
      // To look for them is not to show them.
      for (const args of read) expect(args).not.toHaveProperty('shown');
    });

    it('are passed over once somebody has seen them', async () => {
      const left = item('part', 'part_left');
      core({ first: { items: [left] }, last: { items: [left], seen: true } });
      expect(await findUnclear()).toMatchObject({ job: { id: 'first' } });
      core({ first: { items: [left], seen: true }, last: { items: [left], seen: true } });
      expect(await findUnclear()).toBeNull();
    });

    it('are shown from the page on that tells of it, the last job first', async () => {
      const left = item('part', 'part_left');
      core({ first: { items: [left] }, last: { items: [...denied(1000), left] }, running: { status: 'running', items: [left] } });
      expect(await findUnclear()).toMatchObject({ job: { id: 'last' }, offset: 992, value: { items: [...denied(1000).slice(992), left], done: true } });
      // Not as many times as there are pages.
      expect(tauri.invoke.mock.calls.length).toBeLessThan(20);
    });

    it('are none when every problem is clear', async () => {
      core({ one: { items: denied(200) } });
      expect(await findUnclear()).toBeNull();
    });
  });

  it('refuses what is not a job with a server', async () => {
    const [job] = replies.jobs, { server: _, ...nowhere } = job;
    for (const reply of [{ ...job, kind: 'copy' }, nowhere, { ...job, rootsCompleted: 3 }, { ...job, failure: { code: 'unheard_of' } }]) {
      tauri.invoke.mockResolvedValueOnce([reply]);
      await expect(listServerJobs()).rejects.toEqual(new IpcFault('protocol_error'));
    }
  });
});
