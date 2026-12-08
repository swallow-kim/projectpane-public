// Time from a navigation request to the first rows being painted, per pane.
export function createNavigationTiming(now: () => number) {
  const started = new Map<number, number>();
  const measured = new Map<number, number>();
  const listeners = new Set<() => void>();
  return {
    begin(pane: number): void { started.set(pane, now()); },
    firstRows(pane: number): void {
      const start = started.get(pane);
      if (start === undefined) return;
      started.delete(pane);
      measured.set(pane, now() - start);
      for (const listener of [...listeners]) listener();
    },
    last(pane: number): number | null { return measured.get(pane) ?? null; },
    subscribe(listener: () => void): () => void { listeners.add(listener); return () => { listeners.delete(listener); }; },
  };
}

export const navigationTiming = createNavigationTiming(() => performance.now());
