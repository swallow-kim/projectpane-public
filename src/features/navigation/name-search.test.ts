import { describe, expect, it, vi } from 'vitest';
import { IpcFault } from '../../shared/fault';
import type { SearchBatch, SearchIdentity, SearchItem, SearchReply, SearchTransport } from '../../shared/search-contracts';
import { DEFAULT_SEARCH_EXCLUDES, matchRanges, NameSearch, SEARCH_DEBOUNCE_MS, searchQuery } from './name-search';

const item = (index: number): SearchItem => ({ id: `r-${index}`, name: `match-${index}.txt`, path: `src\\match-${index}.txt`, kind: 'file', modifiedAtMs: null, sizeBytes: 1 });
const batch = (offset: number, count: number, total: number, status: SearchBatch['status'] = 'running', more: Partial<SearchBatch> = {}): SearchBatch => ({
  offset, items: Array.from({ length: count }, (_, index) => item(offset + index)), total, visited: total * 2, skippedDirectories: 0, status, capReason: null, fault: null, ...more });
const flush = async () => { for (let turn = 0; turn < 8; turn++) await Promise.resolve(); };

function harness() {
  const timers: { run: () => void; ms: number; live: boolean }[] = [];
  const starts: { identity: SearchIdentity; root: string; query: string; exclude: readonly string[]; answer: (batch: SearchBatch) => void; fail: (error: unknown) => void }[] = [];
  const reads: { identity: SearchIdentity; offset: number; answer: (batch: SearchBatch) => void }[] = [];
  const cancels: SearchIdentity[] = [];
  const api: SearchTransport = {
    start: (identity, root, query, exclude) => new Promise<SearchReply>((resolve, reject) => { starts.push({ identity, root, query, exclude, answer: value => resolve({ identity, batch: value }), fail: reject }); }),
    read: (identity, offset) => new Promise<SearchReply>(resolve => { reads.push({ identity, offset, answer: value => resolve({ identity, batch: value }) }); }),
    cancel: async identity => { cancels.push(identity); },
  };
  const changed = vi.fn();
  const search = new NameSearch(api, 'C:\\Root', changed, DEFAULT_SEARCH_EXCLUDES, {
    set: (run, ms) => { const timer = { run, ms, live: true }; timers.push(timer); return timer; },
    clear: timer => { if (timer) (timer as { live: boolean }).live = false; },
  });
  // Runs the timers that are due: the debounce, or the wait between two reads.
  const elapse = async (ms: number) => { for (const timer of timers.splice(0)) { if (timer.live && timer.ms <= ms) timer.run(); else if (timer.live) timers.push(timer); } await flush(); };
  return { search, starts, reads, cancels, changed, timers, elapse };
}

describe('what is searched for', () => {
  it('needs two characters, or one with a wildcard', () => {
    expect(searchQuery('')).toBeNull();
    expect(searchQuery('  ')).toBeNull();
    expect(searchQuery('a')).toBeNull();
    expect(searchQuery('가')).toBeNull();
    expect(searchQuery(' ab ')).toBe('ab');
    expect(searchQuery('보고')).toBe('보고');
    expect(searchQuery('*')).toBe('*');
    expect(searchQuery('?')).toBe('?');
    // One character outside the basic plane is one character, not two.
    expect(searchQuery('😀')).toBeNull();
    expect(searchQuery('a'.repeat(257))).toBeNull();
  });
  it('marks the matched part of a name, ignoring case', () => {
    expect(matchRanges('Final-REPORT.txt', 'report')).toEqual([[6, 12]]);
    expect(matchRanges('보고서 초안.docx', '초안')).toEqual([[4, 6]]);
    expect(matchRanges('notes.txt', 'report')).toEqual([]);
    // A wildcard query marks its literal parts in order.
    expect(matchRanges('report-2026.pdf', 're*.PDF')).toEqual([[0, 2], [11, 15]]);
    expect(matchRanges('a.txt', '*')).toEqual([]);
    // Offsets are those of the name itself even when lower-casing changes a character's length.
    expect(matchRanges('İstanbul.txt', 'stan')).toEqual([[1, 5]]);
  });
});

describe('a search field', () => {
  it('waits 250 ms after typing, starts one search with the default excluded folders, and reads until it ends', async () => {
    const { search, starts, reads, elapse } = harness();
    search.setQuery('ma'); search.setQuery('mat'); search.setQuery('match');
    expect(search.state).toMatchObject({ phase: 'pending', query: 'match', items: [] });
    await elapse(SEARCH_DEBOUNCE_MS - 1);
    expect(starts).toHaveLength(0);
    await elapse(SEARCH_DEBOUNCE_MS);
    expect(starts).toHaveLength(1);
    expect(starts[0]).toMatchObject({ root: 'C:\\Root', query: 'match', exclude: ['.git', 'node_modules', 'target', 'dist', '.venv', '__pycache__'] });
    starts[0]!.answer(batch(0, 0, 0)); await flush();
    expect(search.state).toMatchObject({ phase: 'running', items: [] });
    // Nothing new yet: the next read waits a moment instead of spinning.
    expect(reads).toHaveLength(0);
    await elapse(1_000);
    expect(reads.at(-1)).toMatchObject({ offset: 0 });
    reads.at(-1)!.answer(batch(0, 2, 3)); await flush();
    expect(search.state.items.map(found => found.id)).toEqual(['r-0', 'r-1']);
    // One match is still unread: it is read before the state says "complete".
    await elapse(1_000);
    expect(reads.at(-1)).toMatchObject({ offset: 2 });
    reads.at(-1)!.answer(batch(2, 1, 3, 'complete')); await flush();
    expect(search.state).toMatchObject({ phase: 'complete', visited: 6 });
    expect(search.state.items.map(found => found.id)).toEqual(['r-0', 'r-1', 'r-2']);
  });
  it('gives each search a higher generation and drops the replies of the search before it', async () => {
    const { search, starts, reads, elapse } = harness();
    search.setQuery('first'); await elapse(SEARCH_DEBOUNCE_MS);
    search.setQuery('second'); await elapse(SEARCH_DEBOUNCE_MS);
    expect(starts).toHaveLength(2);
    expect(starts[1]!.identity.generation).toBeGreaterThan(starts[0]!.identity.generation);
    starts[1]!.answer(batch(0, 1, 1, 'complete')); await flush();
    expect(search.state).toMatchObject({ phase: 'complete', query: 'second' });
    // The first search answers late.
    starts[0]!.answer(batch(0, 2, 2, 'complete')); await flush();
    expect(search.state).toMatchObject({ phase: 'complete', query: 'second' });
    expect(search.state.items).toHaveLength(1);
    expect(reads).toHaveLength(0);
  });
  it('says which limit stopped a search early, and how many folders could not be read', async () => {
    const { search, starts, elapse } = harness();
    search.setQuery('many'); await elapse(SEARCH_DEBOUNCE_MS);
    starts[0]!.answer(batch(0, 2, 2, 'capped', { capReason: 'result_limit', skippedDirectories: 3 })); await flush();
    expect(search.state).toMatchObject({ phase: 'capped', capReason: 'result_limit', skippedDirectories: 3 });
  });
  it('shows a failed start and a search that ended with a fault as errors', async () => {
    const { search, starts, elapse } = harness();
    search.setQuery('boom'); await elapse(SEARCH_DEBOUNCE_MS);
    starts[0]!.fail(new IpcFault('worker_unavailable')); await flush();
    expect(search.state).toMatchObject({ phase: 'error', fault: 'worker_unavailable' });
    search.setQuery('denied'); await elapse(SEARCH_DEBOUNCE_MS);
    starts[1]!.answer(batch(0, 0, 0, 'error', { fault: 'access_denied' })); await flush();
    expect(search.state).toMatchObject({ phase: 'error', fault: 'access_denied' });
  });
  it('cancels the held search when the text becomes too short and when the field closes', async () => {
    const first = harness();
    first.search.setQuery('ab');
    first.search.dispose();
    await first.elapse(SEARCH_DEBOUNCE_MS);
    // Closed before the search started: nothing to start, nothing to cancel.
    expect(first.starts).toHaveLength(0);
    expect(first.cancels).toHaveLength(0);
    const second = harness();
    second.search.setQuery('abc'); await second.elapse(SEARCH_DEBOUNCE_MS);
    second.starts[0]!.answer(batch(0, 1, 1, 'complete')); await flush();
    second.search.setQuery('a');
    expect(second.search.state).toMatchObject({ phase: 'short', items: [] });
    expect(second.cancels).toEqual([second.starts[0]!.identity]);
    second.search.setQuery('');
    expect(second.search.state.phase).toBe('idle');
    second.search.setQuery('abcd'); await second.elapse(SEARCH_DEBOUNCE_MS);
    second.search.dispose();
    expect(second.cancels).toEqual([second.starts[0]!.identity, second.starts[1]!.identity]);
    // A reply after closing changes nothing.
    const calls = second.changed.mock.calls.length;
    second.starts[1]!.answer(batch(0, 1, 1, 'complete')); await flush();
    expect(second.changed.mock.calls.length).toBe(calls);
  });
  it('ends a search as soon as its text changes, and not only when the next one begins', async () => {
    const { search, starts, cancels, elapse } = harness();
    search.setQuery('reports'); await elapse(SEARCH_DEBOUNCE_MS);
    starts[0]!.answer(batch(0, 1, 1)); await flush();
    search.setQuery('report');
    expect(cancels).toEqual([starts[0]!.identity]);
    search.setQuery('repo'); await elapse(SEARCH_DEBOUNCE_MS);
    expect(starts).toHaveLength(2);
    expect(cancels).toHaveLength(1);
  });
  it('tries again at once what has failed, and nothing else', async () => {
    const { search, starts, elapse } = harness();
    search.retry(true);
    search.setQuery('same');
    // It is about to begin anyway.
    search.retry(true); await flush();
    expect(starts).toHaveLength(0);
    await elapse(SEARCH_DEBOUNCE_MS);
    starts[0]!.fail(new IpcFault('login_needed')); await flush();
    expect(search.state).toMatchObject({ phase: 'error', fault: 'login_needed' });
    search.retry(true);
    expect(search.state).toMatchObject({ phase: 'pending', query: 'same', fault: null });
    search.retry(true);
    expect(starts).toHaveLength(2);
    expect(starts[1]!.query).toBe('same');
    expect(starts[1]!.identity.generation).toBeGreaterThan(starts[0]!.identity.generation);
    starts[1]!.answer(batch(0, 1, 1, 'complete')); await flush();
    expect(search.state).toMatchObject({ phase: 'complete', query: 'same' });
    search.retry(true);
    expect(starts).toHaveLength(2);
    // Typing goes on from what has failed as ever.
    search.setQuery('other'); await elapse(SEARCH_DEBOUNCE_MS);
    starts[2]!.fail(new IpcFault('login_needed')); await flush();
    search.setQuery('others'); search.retry(true); await flush();
    expect(starts).toHaveLength(3);
    await elapse(SEARCH_DEBOUNCE_MS);
    expect(starts[3]!.query).toBe('others');
    starts[3]!.fail(new IpcFault('login_needed')); await flush();
    // Nobody reads it any more.
    search.dispose(); search.retry(true); await elapse(SEARCH_DEBOUNCE_MS);
    expect(starts).toHaveLength(4);
  });
  it('does not try again by itself where the server was stuck', async () => {
    const { search, starts, elapse } = harness();
    search.setQuery('same'); await elapse(SEARCH_DEBOUNCE_MS);
    starts[0]!.answer(batch(0, 1, 1, 'error', { fault: 'timeout' })); await flush();
    expect(search.state).toMatchObject({ phase: 'error', fault: 'timeout' });
    // The connection is made once more then, and is there again.
    search.retry(false);
    expect(search.state.phase).toBe('error');
    search.retry(true);
    expect(starts).toHaveLength(2);
    starts[1]!.fail(new IpcFault('remote_disconnected')); await flush();
    search.retry(false);
    expect(starts).toHaveLength(3);
  });
  it('does not search again for the same text', async () => {
    const { search, starts, elapse } = harness();
    search.setQuery('same'); await elapse(SEARCH_DEBOUNCE_MS);
    search.setQuery('same '); search.setQuery(' same');
    await elapse(SEARCH_DEBOUNCE_MS);
    expect(starts).toHaveLength(1);
  });
});
