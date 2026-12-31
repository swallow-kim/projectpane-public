/**
 * The folders the app's own copy, delete and file operations change. A watch change in such a folder is the
 * app's own while the operation runs and for OWN_CHANGE_GRACE_MS after the app sees it finished: the pane is
 * still read as usual (so a change another program makes there at the same time is shown in the list), but it
 * shows no "변경 감지됨" notice. Changes in other folders, and changes after the grace time, are reported as before.
 */
export const OWN_CHANGE_GRACE_MS = 2000;
/** A start whose answer never came (no id to follow): its folders count as the app's own this long. */
export const OWN_CHANGE_UNCONFIRMED_MS = 10_000;
/** A followed job or operation missing from a list read this long after it started was forgotten: it ended. */
export const OWN_CHANGE_MISSING_MS = 10_000;

/** Each is read as a list of its own: the jobs of this PC, those with servers, and the operations. */
export type OwnChangeSource = 'job' | 'transfer' | 'operation';
type Mark = { readonly source: OwnChangeSource; readonly folders: ReadonlySet<string>; readonly startedAt: number; id: string | null; endedAt: number | null };

/** The same folder for any spelling Windows treats as one: case and a trailing separator do not matter. */
export function folderKey(path: string): string {
  const normalized = path.replaceAll('/', '\\').toLowerCase();
  return normalized.length > 3 && normalized.endsWith('\\') ? normalized.slice(0, -1) : normalized;
}

/** The folder that holds `path`, or null for a drive root or a bare name. */
export function parentFolder(path: string): string | null {
  const normalized = path.replaceAll('/', '\\').replace(/\\+$/, '');
  const at = normalized.lastIndexOf('\\');
  if (at < 2) return null;
  return at === 2 ? normalized.slice(0, 3) : normalized.slice(0, at);
}

export function createOwnChanges(now: () => number = () => Date.now()) {
  const marks = new Set<Mark>();
  const live = (mark: Mark, at: number) => mark.endedAt !== null ? at - mark.endedAt < OWN_CHANGE_GRACE_MS
    : mark.id !== null || at - mark.startedAt < OWN_CHANGE_UNCONFIRMED_MS;
  const prune = (at: number) => { for (const mark of marks) if (!live(mark, at)) marks.delete(mark); };
  return {
    /**
     * Runs `start` (the request that starts a job or an operation changing `folders`) with those folders marked
     * as the app's own. `id` names what the answer started, so `settle` can see it finish. A start that fails
     * ends the mark at once; its grace time still covers changes it may have made.
     */
    async run<T>(source: OwnChangeSource, folders: readonly (string | null | undefined)[], start: () => Promise<T>, id: (value: T) => string): Promise<T> {
      const keys = new Set(folders.flatMap(folder => folder ? [folderKey(folder)] : []));
      if (!keys.size) return start();
      const mark: Mark = { source, folders: keys, startedAt: now(), id: null, endedAt: null };
      marks.add(mark);
      try {
        const value = await start();
        mark.id = id(value);
        return value;
      } catch (error) {
        mark.endedAt = now();
        throw error;
      }
    },
    /** A list of `source`'s jobs or operations was read: those it shows finished, or no longer shows, have ended. */
    settle(source: OwnChangeSource, items: readonly { readonly id: string; readonly active: boolean }[]) {
      const at = now();
      const active = new Map(items.map(item => [item.id, item.active]));
      for (const mark of marks) {
        if (mark.source !== source || mark.id === null || mark.endedAt !== null) continue;
        const state = active.get(mark.id);
        if (state === false || (state === undefined && at - mark.startedAt >= OWN_CHANGE_MISSING_MS)) mark.endedAt = at;
      }
      prune(at);
    },
    /** Whether a change in `path` now is the app's own. */
    covers(path: string): boolean {
      const at = now();
      prune(at);
      const key = folderKey(path);
      for (const mark of marks) if (mark.folders.has(key)) return true;
      return false;
    },
    clear() { marks.clear(); },
  };
}

export type OwnChanges = ReturnType<typeof createOwnChanges>;
/** The app's one registry: the operation clients mark, the job and operation readers settle, the watch asks. */
export const ownChanges = createOwnChanges();
