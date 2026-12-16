import { useCallback, useSyncExternalStore } from 'react';

/** The place a folder tree follows. */
export type TreeTarget = {
  /** The folder shown there; null when it shows none. */
  readonly path: string | null;
  /** Names the listing of `path` on screen: it changes each time the folder was read again. Null while it is being read. */
  readonly listed: string | null;
};
const NONE: TreeTarget = { path: null, listed: null };

/** What each pane shows, reported by the panes while a tree is on screen. A tree reads the one pane it follows. */
export class TreeTargets {
  private targets = new Map<number, TreeTarget>();
  private listeners = new Set<() => void>();
  report = (pane: number, target: TreeTarget) => {
    const known = this.targets.get(pane);
    if (known?.path === target.path && known.listed === target.listed) return;
    this.targets.set(pane, target);
    for (const listener of [...this.listeners]) listener();
  };
  subscribe = (listener: () => void): (() => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  of(pane: number): TreeTarget { return this.targets.get(pane) ?? NONE; }
}
export function useTreeTarget(targets: TreeTargets, pane: number): TreeTarget {
  return useSyncExternalStore(targets.subscribe, useCallback(() => targets.of(pane), [targets, pane]));
}
