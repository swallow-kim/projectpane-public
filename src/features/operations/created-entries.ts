/** Ended operations remembered for a start that is answered after them. */
const REMEMBERED = 64;

/**
 * Follows the latest operation whose new entries are to be selected and calls `made` once when it
 * succeeded. A quick operation can be seen as ended before the answer to its start arrives.
 * While `held` answers true the entries are kept, until `release`.
 */
export function followCreatedEntries<T>(made: (entries: T) => void, held: () => boolean = () => false) {
  const done = new Map<string, boolean>();
  let waiting: { readonly id: string; readonly entries: T } | null = null;
  let kept: { readonly entries: T } | null = null;
  const finish = (entries: T) => { if (held()) kept = { entries }; else made(entries); };
  return {
    expect(id: string, entries: T) {
      waiting = null; kept = null;
      const succeeded = done.get(id);
      if (succeeded === undefined) waiting = { id, entries };
      else if (succeeded) finish(entries);
    },
    /** Another operation was started that names nothing to select. */
    forget() { waiting = null; kept = null; },
    release() {
      if (!kept || held()) return;
      const { entries } = kept;
      kept = null;
      made(entries);
    },
    ended(operations: readonly { readonly id: string; readonly succeeded: boolean }[]) {
      for (const { id, succeeded } of operations) {
        done.set(id, succeeded);
        if (done.size > REMEMBERED) done.delete(done.keys().next().value!);
        if (waiting?.id !== id) continue;
        const { entries } = waiting;
        waiting = null;
        if (succeeded) finish(entries);
      }
    },
  };
}
