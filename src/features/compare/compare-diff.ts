import type { Entry } from '../../shared/contracts';

/**
 * How an entry differs from the other folder: its name is missing there (`only`),
 * it is the later-modified of two files (`newer`), the two files have the same
 * time and different sizes (`size`), or the same name is a folder on one side
 * and a file on the other (`kind`).
 */
export type DiffKind = 'only' | 'newer' | 'size' | 'kind';
export type CompareEntry = Pick<Entry, 'id' | 'name' | 'kind' | 'modifiedAtMs' | 'sizeBytes'>;
export type FolderDiff = Readonly<{ a: ReadonlyMap<string, DiffKind>; b: ReadonlyMap<string, DiffKind> }>;

/** A folder with more entries than this, on either side, is not compared. */
export const MAX_COMPARE_ENTRIES = 20_000;
/** Modified times this close count as the same: FAT and archive tools keep times to 2 seconds. */
export const SAME_TIME_MS = 2_000;

/**
 * The name as Windows compares it: upper case one UTF-16 unit at a time, never
 * by locale and never changing its length ("ß" is not "SS"), and without
 * Unicode normalization.
 */
export function compareKey(name: string): string {
  let key = '';
  for (let index = 0; index < name.length; index++) {
    const unit = name[index]!, upper = unit.toUpperCase();
    key += upper.length === 1 ? upper : unit;
  }
  return key;
}

function pairKind(a: CompareEntry, b: CompareEntry): readonly [DiffKind | null, DiffKind | null] {
  if (a.kind !== b.kind) return ['kind', 'kind'];
  if (a.kind === 'folder') return [null, null];
  if (a.modifiedAtMs !== null && b.modifiedAtMs !== null && Math.abs(a.modifiedAtMs - b.modifiedAtMs) > SAME_TIME_MS) {
    return a.modifiedAtMs > b.modifiedAtMs ? ['newer', null] : [null, 'newer'];
  }
  return a.sizeBytes !== null && b.sizeBytes !== null && a.sizeBytes !== b.sizeBytes ? ['size', 'size'] : [null, null];
}

/**
 * Compares the entries of two folders by name, ignoring case. For two folders on
 * servers `exact` goes by id: that is made of the bytes of the name, and a name
 * that is not text is shown with escapes, as another one may really be spelled.
 * Entries are marked by id; an entry with no mark is the same on both sides.
 *
 * A folder that is case-sensitive can hold names that differ only by case. Such
 * names first pair with the same spelling on the other side, then in listed
 * order with what is left; an entry left without a partner is `only`.
 */
export function diffFolders(a: readonly CompareEntry[], b: readonly CompareEntry[], { exact = false }: { readonly exact?: boolean } = {}): FolderDiff {
  const marksA = new Map<string, DiffKind>(), marksB = new Map<string, DiffKind>();
  const keyOf = (entry: CompareEntry) => exact ? entry.id : compareKey(entry.name);
  const others = new Map<string, CompareEntry[]>();
  for (const entry of b) {
    const key = keyOf(entry), group = others.get(key);
    if (group) group.push(entry); else others.set(key, [entry]);
  }
  const pair = (left: CompareEntry, right: CompareEntry) => {
    const [first, second] = pairKind(left, right);
    if (first) marksA.set(left.id, first);
    if (second) marksB.set(right.id, second);
  };
  // Entries of `a` that found no same-spelling partner, by key, in listed order.
  const waiting = new Map<string, CompareEntry[]>();
  for (const entry of a) {
    const key = keyOf(entry), group = others.get(key);
    if (!group?.length) { marksA.set(entry.id, 'only'); continue; }
    const same = group.findIndex(other => other.name === entry.name);
    if (same >= 0) { pair(entry, group.splice(same, 1)[0]!); continue; }
    const held = waiting.get(key);
    if (held) held.push(entry); else waiting.set(key, [entry]);
  }
  for (const [key, entries] of waiting) {
    const group = others.get(key) ?? [];
    for (const entry of entries) {
      const other = group.shift();
      if (other) pair(entry, other); else marksA.set(entry.id, 'only');
    }
  }
  for (const group of others.values()) for (const entry of group) marksB.set(entry.id, 'only');
  return { a: marksA, b: marksB };
}

/**
 * The two panes a comparison is between, the active one first: with two visible
 * panes, those two; with more, the active pane and the one that was active
 * before it, or the next visible pane when that one is unknown or hidden.
 * Null with fewer than two visible panes.
 */
export function comparePair(active: number, previous: number | null, visible: number): readonly [number, number] | null {
  if (visible < 2) return null;
  const first = active >= 0 && active < visible ? active : 0;
  const other = previous !== null && previous >= 0 && previous < visible && previous !== first ? previous : (first + 1) % visible;
  return [first, other];
}
