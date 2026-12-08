import { describe, expect, it, vi, afterEach } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import type { OperationSelection } from '../../shared/operations';
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
afterEach(() => vi.resetAllMocks());
import { beginDeleteJob, copyChunks, copyJobSchema, describeCapture, stageCopy, readCopyOutcomes } from './copy-job-client';
import { nativeDrop } from './native-drop';
describe('bounded large copy packets', () => {
  it.each([129, 1025, 10001])('retains all %i roots without imposing an operation cap', count => {
    const values = Array.from({ length: count }, (_, i) => `entry-${i}`);
    const chunks = copyChunks(values, chunk => ({ paths: chunk }));
    expect(chunks.flat()).toEqual(values);
    expect(chunks.every(chunk => chunk.length <= 128)).toBe(true);
  });
  it('also bounds encoded bytes for long Unicode paths', () => {
    const values = Array.from({ length: 129 }, (_, i) => `\\server\\share\\${'한'.repeat(5000)}-${i}`);
    const chunks = copyChunks(values, chunk => ({ paths: chunk }));
    expect(chunks.flat()).toEqual(values);
    expect(chunks.every(chunk => new TextEncoder().encode(JSON.stringify({ paths: chunk })).length < 60 * 1024)).toBe(true);
  });
  it('accepts native drop lists above 1024 without falling back to the clipboard', () => {
    const paths = Array.from({ length: 1025 }, (_, i) => `C:\\source\\${i}`);
    expect(nativeDrop({ position: { x: 1, y: 2 }, paths }, 1, true)?.paths).toEqual(paths);
  });
});

describe('copy capture lifecycle', () => {
  const selection = (count: number) => ({ identity: { pane: 0, tabId: 'tab', requestId: 'request', generation: 1 }, entryIds: Array.from({ length: count }, (_, i) => `entry-${i}`) }) as OperationSelection;
  it('cancels between bounded appends, discards and never seals or starts', async () => {
    let current = true;
    vi.mocked(invoke).mockImplementation(async (command, args: any) => {
      if (command === 'begin_copy_capture') return { id: 'capture', count: 0, sealed: false };
      if (command === 'append_copy_capture') { current = false; return { id: 'capture', count: args.request.selection.entryIds.length, sealed: false }; }
    });
    await expect(stageCopy(selection(1025), () => current)).rejects.toMatchObject({ code: 'cancelled' });
    expect(vi.mocked(invoke).mock.calls.map(call => call[0])).toEqual(['begin_copy_capture', 'append_copy_capture', 'discard_copy_capture']);
  });
  it('rejects mismatched append acknowledgment and discards staging', async () => {
    vi.mocked(invoke).mockImplementation(async command => {
      if (command === 'begin_copy_capture') return { id: 'capture', count: 0, sealed: false };
      if (command === 'append_copy_capture') return { id: 'other', count: 128, sealed: false };
    });
    await expect(stageCopy(selection(129))).rejects.toMatchObject({ code: 'protocol_error' });
    expect(vi.mocked(invoke).mock.calls.at(-1)).toEqual(['discard_copy_capture', { request: { id: 'capture' } }]);
  });
});

describe('copy job snapshots', () => {
  const base = { id: 'job', projectId: null, status: 'running', counts: { changed: 0, skipped: 0, failed: 0, unknown: 0 }, rootsTotal: 1, rootsCompleted: 0, outcomeCount: 0, journalSaved: true };
  it('copy job schema requires byte progress fields', () => {
    expect(copyJobSchema.safeParse({ ...base, bytesCopied: 5, bytesFound: 10, scanComplete: false }).success).toBe(true);
    expect(copyJobSchema.safeParse({ ...base, bytesFound: 10, scanComplete: false }).success).toBe(false);
    expect(copyJobSchema.safeParse({ ...base, bytesCopied: -1, bytesFound: 10, scanComplete: false }).success).toBe(false);
  });
  it('a copy job without kind parses as copy', () => {
    const job = copyJobSchema.parse({ ...base, bytesCopied: 0, bytesFound: 0, scanComplete: false });
    expect(job.kind).toBe('copy');
    expect(job.entriesRemoved).toBe(0);
  });
  it('a delete job parses with its kind', () => {
    const job = copyJobSchema.parse({ ...base, bytesCopied: 0, bytesFound: 0, scanComplete: false, kind: 'delete', entriesRemoved: 7 });
    expect(job.kind).toBe('delete');
    expect(job.entriesRemoved).toBe(7);
    expect(copyJobSchema.safeParse({ ...base, bytesCopied: 0, bytesFound: 0, scanComplete: false, kind: 'move' }).success).toBe(false);
  });
});

describe('delete jobs', () => {
  const job = { id: 'job', projectId: null, status: 'running', counts: { changed: 0, skipped: 0, failed: 0, unknown: 0 }, rootsTotal: 1, rootsCompleted: 0, outcomeCount: 0, journalSaved: true, bytesCopied: 0, bytesFound: 0, scanComplete: false, kind: 'delete' };
  it('beginDeleteJob sends the capture, mode and project', async () => {
    vi.mocked(invoke).mockResolvedValue(job);
    await expect(beginDeleteJob('capture', 'permanent', null)).resolves.toMatchObject({ id: 'job', kind: 'delete' });
    expect(vi.mocked(invoke)).toHaveBeenCalledWith('begin_delete_job', { request: { captureId: 'capture', mode: 'permanent', projectId: null } });
  });
  it('beginDeleteJob refuses a job of another kind or project', async () => {
    vi.mocked(invoke).mockResolvedValue(job);
    await expect(beginDeleteJob('capture', 'recycle', null)).rejects.toMatchObject({ code: 'protocol_error' });
    vi.mocked(invoke).mockResolvedValue({ ...job, kind: 'recycle', projectId: 'project-a' });
    await expect(beginDeleteJob('capture', 'recycle', null)).rejects.toMatchObject({ code: 'protocol_error' });
    vi.mocked(invoke).mockResolvedValue({ ...job, kind: undefined });
    await expect(beginDeleteJob('capture', 'permanent', null)).rejects.toMatchObject({ code: 'protocol_error' });
  });
  it('describeCapture reads the sealed capture summary', async () => {
    const summary = { count: 3, folders: 1, files: 2, sample: ['C:\\a', 'C:\\b', 'C:\\c'], fixedLocal: true };
    vi.mocked(invoke).mockResolvedValue(summary);
    await expect(describeCapture('capture')).resolves.toEqual(summary);
    expect(vi.mocked(invoke)).toHaveBeenCalledWith('describe_copy_capture', { request: { id: 'capture' } });
  });
  it('describeCapture refuses a summary whose parts do not add up', async () => {
    vi.mocked(invoke).mockResolvedValue({ count: 3, folders: 1, files: 1, sample: ['C:\\a'], fixedLocal: true });
    await expect(describeCapture('capture')).rejects.toMatchObject({ code: 'protocol_error' });
    vi.mocked(invoke).mockResolvedValue({ count: 1, folders: 0, files: 1, sample: ['C:\\a', 'C:\\b'], fixedLocal: true });
    await expect(describeCapture('capture')).rejects.toMatchObject({ code: 'protocol_error' });
  });
});

describe('copy outcome paging', () => {
  it('accepts a running empty page at the unchanged cursor', async () => {
    vi.mocked(invoke).mockResolvedValue({ items: [], nextOffset: 0, done: false });
    await expect(readCopyOutcomes('job', 0)).resolves.toEqual({ items: [], nextOffset: 0, done: false });
  });
  it('preserves available outcomes with a terminal corruption warning', async () => {
    const value = { items: [{ source: 'C:\\source', destination: 'D:\\target', status: 'unknown', hresult: -1 }], nextOffset: 100, done: true, failure: { code: 'invalid_state' } };
    vi.mocked(invoke).mockResolvedValue(value);
    await expect(readCopyOutcomes('job', 0)).resolves.toEqual(value);
  });
  it('hops over empty filtered pages', async () => {
    const failed = { source: 'C:\\source', destination: 'D:\\target', status: 'failed', hresult: -2147467259 };
    vi.mocked(invoke).mockResolvedValueOnce({ items: [], nextOffset: 100, done: false }).mockResolvedValueOnce({ items: [failed], nextOffset: 200, done: true });
    const page = await readCopyOutcomes('job', 0, 'problems');
    expect(page.items).toEqual([failed]);
    const requests = vi.mocked(invoke).mock.calls.map(call => (call[1] as { request: { offset: number; filter: string } }).request);
    expect(requests.map(request => request.offset)).toEqual([0, 100]);
    expect(requests.every(request => request.filter === 'problems')).toBe(true);
  });
  it('stops after 32 empty filtered hops', async () => {
    let nextOffset = 0;
    vi.mocked(invoke).mockImplementation(async () => ({ items: [], nextOffset: nextOffset += 100, done: false }));
    const page = await readCopyOutcomes('job', 0, 'problems');
    expect(vi.mocked(invoke)).toHaveBeenCalledTimes(33);
    expect(page.items).toEqual([]);
  });
});
