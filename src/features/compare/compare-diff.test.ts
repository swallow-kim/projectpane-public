import { describe, expect, it } from 'vitest';
import { compareKey, comparePair, diffFolders, SAME_TIME_MS, type CompareEntry } from './compare-diff';

const T = 1_765_000_000_000;
const file = (name: string, modifiedAtMs: number | null = T, sizeBytes: number | null = 10, id = `id:${name}`): CompareEntry => ({ id, name, kind: 'file', modifiedAtMs, sizeBytes });
const folder = (name: string, id = `id:${name}`): CompareEntry => ({ id, name, kind: 'folder', modifiedAtMs: T, sizeBytes: null });
const marks = (a: readonly CompareEntry[], b: readonly CompareEntry[]) => {
  const diff = diffFolders(a, b);
  return { a: Object.fromEntries(diff.a), b: Object.fromEntries(diff.b) };
};

describe('names are compared as Windows compares them', () => {
  it('ignores case in Latin, Korean file names with Latin parts, and mixed case', () => {
    expect(marks([file('Report.TXT'), file('보고서.TXT'), file('ReadMe.Md')], [file('report.txt'), file('보고서.txt'), file('README.MD')])).toEqual({ a: {}, b: {} });
    expect(compareKey('한글 Añb.txt')).toBe(compareKey('한글 aÑB.TXT'));
  });
  it('does not fold what Windows does not: length-changing mappings and Unicode normalization', () => {
    expect(compareKey('straße')).not.toBe(compareKey('STRASSE'));
    expect(marks([file('straße.txt')], [file('STRASSE.TXT')])).toEqual({ a: { 'id:straße.txt': 'only' }, b: { 'id:STRASSE.TXT': 'only' } });
    // A precomposed Korean syllable and its decomposed jamo are two different names on disk.
    const composed = '한.txt', decomposed = composed.normalize('NFD');
    expect(decomposed).not.toBe(composed);
    expect(marks([file(composed)], [file(decomposed, T, 10, 'id:nfd')])).toEqual({ a: { [`id:${composed}`]: 'only' }, b: { 'id:nfd': 'only' } });
  });
});

describe('what differs', () => {
  it('marks a name missing from the other folder on the side that has it', () => {
    expect(marks([file('a.txt'), file('only-a.txt'), folder('only-folder')], [file('a.txt'), file('only-b.txt')]))
      .toEqual({ a: { 'id:only-a.txt': 'only', 'id:only-folder': 'only' }, b: { 'id:only-b.txt': 'only' } });
  });
  it('marks the later file only when the times differ by more than two seconds', () => {
    expect(marks([file('a', T + SAME_TIME_MS + 1)], [file('a', T)])).toEqual({ a: { 'id:a': 'newer' }, b: {} });
    expect(marks([file('a', T)], [file('a', T + 60_000)])).toEqual({ a: {}, b: { 'id:a': 'newer' } });
    // Exactly two seconds apart is the same time.
    expect(marks([file('a', T + SAME_TIME_MS)], [file('a', T)])).toEqual({ a: {}, b: {} });
    expect(marks([file('a', T - SAME_TIME_MS)], [file('a', T)])).toEqual({ a: {}, b: {} });
  });
  it('marks both files when the times agree and the sizes differ, and a newer file as newer whatever its size', () => {
    expect(marks([file('a', T, 10)], [file('a', T + 1_500, 11)])).toEqual({ a: { 'id:a': 'size' }, b: { 'id:a': 'size' } });
    expect(marks([file('a', T + 5_000, 10)], [file('a', T, 11)])).toEqual({ a: { 'id:a': 'newer' }, b: {} });
    expect(marks([file('a', T, 10)], [file('a', T, 10)])).toEqual({ a: {}, b: {} });
  });
  it('falls back to the sizes when a time is unknown, and marks nothing when a size is unknown too', () => {
    expect(marks([file('a', null, 10)], [file('a', T, 11)])).toEqual({ a: { 'id:a': 'size' }, b: { 'id:a': 'size' } });
    expect(marks([file('a', null, null)], [file('a', T, 11)])).toEqual({ a: {}, b: {} });
  });
  it('marks both when the same name is a folder on one side and a file on the other', () => {
    expect(marks([folder('build')], [file('BUILD', T + 60_000, 99)])).toEqual({ a: { 'id:build': 'kind' }, b: { 'id:BUILD': 'kind' } });
  });
  it('gives folders present in both no mark, whatever their times', () => {
    const later: CompareEntry = { ...folder('src', 'later'), modifiedAtMs: T + 60_000 };
    expect(marks([folder('src')], [later])).toEqual({ a: {}, b: {} });
  });
  it('takes names that differ by case for different ones when asked to, as servers do', () => {
    const a = [file('README'), file('Makefile')], b = [file('readme'), file('Makefile', T, 11)];
    expect(marks(a, b)).toEqual({ a: { 'id:Makefile': 'size' }, b: { 'id:Makefile': 'size' } });
    const exact = diffFolders(a, b, { exact: true });
    expect([Object.fromEntries(exact.a), Object.fromEntries(exact.b)]).toEqual([{ 'id:README': 'only', 'id:Makefile': 'size' }, { 'id:readme': 'only', 'id:Makefile': 'size' }]);
  });
  it('takes names that only look the same for different ones, as their bytes differ', () => {
    // The first name is not UTF-8 and is shown with an escape. The second has just those letters.
    const bytes = file(String.raw`a\xFFb`, T, 10, 'r-61ff62'), letters = file(String.raw`a\xFFb`, T, 10, 'r-615c78464662');
    const both = diffFolders([bytes], [letters], { exact: true });
    expect([Object.fromEntries(both.a), Object.fromEntries(both.b)]).toEqual([{ 'r-61ff62': 'only' }, { 'r-615c78464662': 'only' }]);
  });
  it('handles empty folders', () => {
    expect(marks([], [])).toEqual({ a: {}, b: {} });
    expect(marks([file('a')], [])).toEqual({ a: { 'id:a': 'only' }, b: {} });
    expect(marks([], [file('a'), folder('b')])).toEqual({ a: {}, b: { 'id:a': 'only', 'id:b': 'only' } });
  });
  it('pairs names that differ only by case on one side with the same spelling first', () => {
    // A case-sensitive folder holds both spellings; the other folder has one of them.
    expect(marks([file('readme.md', T + 60_000), file('README.md', T)], [file('README.md', T)]))
      .toEqual({ a: { 'id:readme.md': 'only' }, b: {} });
    // No same spelling: the first listed pairs, the rest have no partner.
    expect(marks([file('Notes.txt', T, 10), file('NOTES.txt', T, 10)], [file('notes.txt', T, 12)]))
      .toEqual({ a: { 'id:Notes.txt': 'size', 'id:NOTES.txt': 'only' }, b: { 'id:notes.txt': 'size' } });
    expect(marks([file('a.txt')], [file('A.txt'), file('a.TXT')])).toEqual({ a: {}, b: { 'id:a.TXT': 'only' } });
  });
  it('compares 20,000 entries a side quickly', () => {
    const side = (shift: number) => Array.from({ length: 20_000 }, (_, index) => file(`file-${index + shift}.txt`));
    const started = performance.now();
    const diff = diffFolders(side(0), side(100));
    expect(diff.a.size).toBe(100);
    expect(diff.b.size).toBe(100);
    expect(performance.now() - started).toBeLessThan(1_000);
  });
});

describe('which two panes are compared', () => {
  it('needs two visible panes', () => {
    expect(comparePair(0, null, 1)).toBeNull();
    expect(comparePair(0, 1, 1)).toBeNull();
  });
  it('compares the two panes of a two-pane layout, the active one first', () => {
    expect(comparePair(0, null, 2)).toEqual([0, 1]);
    expect(comparePair(1, null, 2)).toEqual([1, 0]);
    expect(comparePair(1, 3, 2)).toEqual([1, 0]);
  });
  it('with three or four panes compares the active pane with the one active before it', () => {
    expect(comparePair(2, 0, 3)).toEqual([2, 0]);
    expect(comparePair(3, 1, 4)).toEqual([3, 1]);
  });
  it('takes the next visible pane when the earlier one is unknown, hidden or the active one itself', () => {
    expect(comparePair(1, null, 4)).toEqual([1, 2]);
    expect(comparePair(2, null, 3)).toEqual([2, 0]);
    expect(comparePair(1, 3, 3)).toEqual([1, 2]);
    expect(comparePair(1, 1, 3)).toEqual([1, 2]);
    // An active pane the layout hides counts as the first pane.
    expect(comparePair(3, null, 3)).toEqual([0, 1]);
  });
});
