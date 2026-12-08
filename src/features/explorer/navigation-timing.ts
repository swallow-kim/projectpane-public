// Time from a navigation request to the first rows being painted, per pane.
export function createNavigationTiming(now: () => number) {
  const started = new Map<number, number>();
  const measured = new Map<number, number>();
  const listeners = new Set<() => void>();
  return {
    // `at` lets an open count from the click rather than from the reply.
    begin(pane: number, at: number = now()): void { started.set(pane, at); },
    firstRows(pane: number): void {
      const start = started.get(pane);
      if (start === undefined) return;
      started.delete(pane);
      measured.set(pane, now() - start);
      for (const listener of [...listeners]) listener();
    },
    // Drops a pending start whose navigation did not turn into a listing load.
    cancel(pane: number): void { started.delete(pane); },
    last(pane: number): number | null { return measured.get(pane) ?? null; },
    subscribe(listener: () => void): () => void { listeners.add(listener); return () => { listeners.delete(listener); }; },
  };
}

export const navigationTiming = createNavigationTiming(() => performance.now());
