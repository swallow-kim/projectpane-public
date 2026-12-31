import { describe, expect, it } from 'vitest';
import { IpcFault } from '../../shared/fault';
import { MAX_COMPARE_ENTRIES, type CompareEntry } from './compare-diff';
import { CompareRunner, type CompareResult, type CompareSource } from './compare-runner';

const entry = (name: string, sizeBytes = 1): CompareEntry => ({ id: name, name, kind: 'file', modifiedAtMs: 0, sizeBytes });
const settle = () => new Promise(resolve => setTimeout(resolve, 0));
type Side = { source: CompareSource | null; reads: number; signals: AbortSignal[] };
function side(names: readonly string[], key = 'k1', folder = 'f'): Side {
  const state: Side = { source: null, reads: 0, signals: [] };
  state.source = { folder, key, total: names.length, ready: true, readAll: async signal => { state.reads++; state.signals.push(signal); return names.map(name => entry(name)); } };
  return state;
}
function runner(a: Side, b: Side) {
  const results: CompareResult[] = [];
  const timers: (() => void)[] = [];
  const compare = new CompareRunner(() => [a.source, b.source], result => results.push(result), { set: run => timers.push(run), clear: () => {} });
  return { compare, results, timers };
}

describe('the comparison of two panes', () => {
  it('reads both folders once and reports what differs on each side', async () => {
    const a = side(['same', 'left']), b = side(['same', 'right']);
    const { compare, results } = runner(a, b);
    compare.check(); await settle();
    expect(results.at(-1)?.status).toBe('ready');
    expect([...results.at(-1)!.marks[0]]).toEqual([['left', 'only']]);
    expect([...results.at(-1)!.marks[1]]).toEqual([['right', 'only']]);
    // A report that changes nothing reads nothing.
    compare.check(); compare.check(); await settle();
    expect([a.reads, b.reads]).toEqual([1, 1]);
  });
  it('reads again when a listing changes and keeps the old marks of the same folders meanwhile', async () => {
    const a = side(['x', 'left']), b = side(['x']);
    const { compare, results } = runner(a, b);
    compare.check(); await settle();
    const first = results.at(-1)!;
    a.source = { ...side(['x'], 'k2').source!, ready: false };
    compare.check();
    expect(results.at(-1)).toMatchObject({ status: 'loading' });
    expect(results.at(-1)!.marks).toBe(first.marks);
    a.source = side(['x'], 'k2').source;
    compare.check(); await settle();
    expect(results.at(-1)?.status).toBe('ready');
    expect(results.at(-1)!.marks[0].size).toBe(0);
    // Another folder: the old marks must not be drawn on it.
    a.source = { ...side(['y'], 'k3', 'other').source!, ready: false };
    compare.check();
    expect(results.at(-1)!.marks[0].size + results.at(-1)!.marks[1].size).toBe(0);
  });
  it('tells names apart by case only between two servers', async () => {
    const compared = async (first: boolean, second: boolean) => {
      const a = side(['README']), b = side(['readme']);
      a.source = { ...a.source!, server: first }; b.source = { ...b.source!, server: second };
      const { compare, results } = runner(a, b);
      compare.check(); await settle();
      expect(results.at(-1)?.status).toBe('ready');
      return results.at(-1)!.marks.map(marks => marks.size);
    };
    expect(await compared(true, true)).toEqual([1, 1]);
    expect(await compared(true, false)).toEqual([0, 0]);
    expect(await compared(false, false)).toEqual([0, 0]);
  });
  it('does not compare a list that was cut short, however few of it a filter leaves', async () => {
    const a = side(['x']), b = side(['x']);
    b.source = { ...b.source!, cut: true };
    const { compare, results } = runner(a, b);
    compare.check(); await settle();
    expect(results.at(-1)).toMatchObject({ status: 'too_many' });
    expect([a.reads, b.reads]).toEqual([0, 0]);
  });
  it('does not read a folder with more than 20,000 entries, and says so', async () => {
    const a = side(['x']), b = side(['x']);
    b.source = { ...b.source!, total: MAX_COMPARE_ENTRIES + 1 };
    const { compare, results } = runner(a, b);
    compare.check(); await settle();
    expect(results.at(-1)).toMatchObject({ status: 'too_many' });
    expect([a.reads, b.reads]).toEqual([0, 0]);
    b.source = { ...side(['x']).source!, total: MAX_COMPARE_ENTRIES };
    compare.check(); await settle();
    expect(results.at(-1)?.status).toBe('ready');
  });
  it('is unavailable while a pane shows no folder listing', async () => {
    const a = side(['x']), b = side(['x']);
    b.source = null;
    const { compare, results } = runner(a, b);
    compare.check(); await settle();
    expect(results.at(-1)).toMatchObject({ status: 'unavailable' });
    expect(a.reads).toBe(0);
  });
  it('abandons a read when a listing changes under it and drops its late answer', async () => {
    const a = side(['x']), b = side(['x']);
    let finish: ((entries: CompareEntry[]) => void) | undefined;
    a.source = { ...a.source!, readAll: signal => { a.signals.push(signal); return new Promise(resolve => { finish = resolve; }); } };
    const { compare, results } = runner(a, b);
    compare.check();
    const late = finish!;
    a.source = side(['x', 'new'], 'k2').source;
    compare.check();
    expect(a.signals[0]?.aborted).toBe(true);
    late([entry('stale-only')]);
    await settle();
    expect(results.at(-1)?.status).toBe('ready');
    expect([...results.at(-1)!.marks[0].keys()]).toEqual(['new']);
  });
  it('tries again when a read ends because the listing moved on, and stops after dispose', async () => {
    const a = side(['x']), b = side(['x']);
    let fail = true;
    a.source = { ...a.source!, readAll: async () => { if (fail) throw new IpcFault('stale_request'); return [entry('x')]; } };
    const { compare, results, timers } = runner(a, b);
    compare.check(); await settle();
    expect(compare.result.status).toBe('loading');
    expect(timers).toHaveLength(1);
    fail = false;
    timers[0]!(); await settle();
    expect(results.at(-1)?.status).toBe('ready');
    const count = results.length;
    compare.dispose();
    a.source = side(['changed'], 'k9').source;
    compare.check(); await settle();
    expect(results).toHaveLength(count);
  });
  it('gives up as unavailable when a folder cannot be read', async () => {
    const a = side(['x']), b = side(['x']);
    a.source = { ...a.source!, readAll: async () => { throw new IpcFault('io_error'); } };
    const { compare, results } = runner(a, b);
    compare.check(); await settle();
    expect(results.at(-1)).toMatchObject({ status: 'unavailable' });
  });
});
