import { useEffect, useRef, useState } from 'react';
import { resolveNavigationPath } from './navigation-path';
import { desktop } from '../../shared/ipc';
import { toFaultCode, type FaultCode } from '../../shared/fault';
import { addTab, closeTab, createPane, currentLocation, emptyPosition, navigateTab, upTarget, rememberPosition, travelTab, updateTab, type ExplorerTab, type PaneState, type TabView } from './navigation';
import { useListing } from './use-listing';
import { SETTLE_WAIT_MS } from './listing';
import { reopenTab, protectTab, initializePaneRoot } from './navigation';
import { navigationTiming } from './navigation-timing';

// Keep "Opening" readable even when the launch reply comes back at once.
const OPENING_MIN_MS = 1500;

/** Why an action kept during a background refresh was not run. */
export type KeptDropReason = 'changed' | 'unsettled';

export function usePaneNavigation(pane: number, initialPath: string | undefined, visible: boolean, restored?: PaneState, projectRoot?: string) {
  const [state, setState] = useState(() => restored ?? createPane(initialPath));
  const [refresh, setRefresh] = useState(0);
  const generation = useRef(0);
  const epoch = generation.current;
  const [actionError, setActionError] = useState<FaultCode | null>(null);
  const [launchError, setLaunchError] = useState<FaultCode | null>(null);
  // An open or menu item kept during a refresh that was not run, and why.
  const [keptDropped, setKeptDropped] = useState<KeptDropReason | null>(null);
  const listing = useListing(pane);
  const tab = state.tabs.find(value => value.id === state.activeId) ?? state.tabs[0];
  if (!tab) throw new Error('Pane must contain a tab');
  const location = currentLocation(tab);
  const current = useRef({ tab, visible });
  current.current = { tab, visible };
  const view = useRef(tab.view);
  view.current = tab.view;
  const path = location.path;
  const id = tab.id;
  const source = tab.source;
  const activateRequest = useRef(0);
  const [opening, setOpening] = useState<string | null>(null);
  const openingRun = useRef<{ token: number; since: number; timer?: ReturnType<typeof setTimeout> }>({ token: 0, since: 0 });
  // Every new open, navigation or restore takes over the footer notice; an
  // older open's timer must never clear a newer one.
  const showOpening = (name: string | null) => {
    clearTimeout(openingRun.current.timer);
    openingRun.current = { token: openingRun.current.token + 1, since: performance.now() };
    setOpening(name);
    return openingRun.current.token;
  };
  const finishOpening = (token: number, immediate: boolean) => {
    if (openingRun.current.token !== token) return;
    clearTimeout(openingRun.current.timer);
    const remaining = immediate ? 0 : Math.max(0, OPENING_MIN_MS - (performance.now() - openingRun.current.since));
    if (!remaining) { setOpening(null); return; }
    openingRun.current.timer = setTimeout(() => { if (openingRun.current.token === token) setOpening(null); }, remaining);
  };
  useEffect(() => () => clearTimeout(openingRun.current.timer), []);
  useEffect(() => {
    setActionError(null);
    setLaunchError(null);
    setKeptDropped(null);
    showOpening(null);
    if (visible && desktop && source === 'real' && path) listing.navigate(path, id, view.current);
    else listing.stop();
    return () => listing.stop();
  }, [listing, visible, source, path, id, refresh]);

  const update = (change: (value: ExplorerTab) => ExplorerTab) => setState(value => {
    const active = value.tabs.find(item => item.id === value.activeId);
    return active ? updateTab(value, change(active)) : value;
  });
  const navigate = (nextPath: string, focusId?: string) => {
    go(nextPath, focusId, performance.now());
  };
  // The shared body of navigate. The clock starts (at `startedAt`, which for an
  // open is the click) only when a new location load really begins, so a no-op
  // never leaves a pending start behind.
  const go = (nextPath: string, focusId: string | undefined, startedAt: number): boolean => {
    if (!desktop || source !== 'real' || !nextPath) return false;
    // Every outcome replaces older launch alerts so two alerts never stack.
    setLaunchError(null);
    setKeptDropped(null);
    try { nextPath = resolveNavigationPath(nextPath, projectRoot); }
    catch { setActionError('invalid_path'); return false; }
    setActionError(null);
    if (nextPath === path) { listing.refresh(path, id, view.current); return false; }
    navigationTiming.begin(pane, startedAt);
    listing.stop();
    update(value => navigateTab(value, nextPath, focusId));
    return true;
  };
  const viewRequest = useRef(0);
  const changeView = (next: TabView) => {
    const request = ++viewRequest.current;
    update(value => ({ ...(value.view.filter !== next.filter ? rememberPosition(value, emptyPosition()) : value), view: next }));
    if (!desktop || source !== 'real' || !visible || !path) return;
    setActionError(null);
    const shown = () => request === viewRequest.current && generation.current === epoch && current.current.tab.id === id && currentLocation(current.current.tab).path === path && current.current.visible;
    // A background refresh keeps the old rows until it swaps in; apply only the
    // latest view change once it has.
    const applied = listing.state.refreshing
      ? listing.settled(SETTLE_WAIT_MS).then(ready => {
        if (ready && request === viewRequest.current) return listing.setView(next);
        if (!ready && shown() && listing.state.status !== 'error') setActionError('busy');
      })
      : listing.setView(next);
    void applied.catch((error: unknown) => {
      const code = toFaultCode(error);
      if (code !== 'cancelled' && code !== 'stale_request' && shown()) setActionError(code);
    });
  };
  const activate = (entryId: string, name?: string) => {
    if (!desktop || source !== 'real' || !visible) return;
    const clickedAt = performance.now();
    const request = ++activateRequest.current;
    setActionError(null);
    setLaunchError(null);
    setKeptDropped(null);
    const token = showOpening(name ?? null);
    const shown = () => generation.current === epoch && current.current.tab.id === id && currentLocation(current.current.tab).path === path && current.current.visible;
    void (async () => {
      if (listing.state.refreshing || listing.state.viewPending) {
        // Keep the request while the retained rows are swapped for fresh ones.
        const ready = await listing.settled(SETTLE_WAIT_MS);
        if (!ready || request !== activateRequest.current) {
          if (!ready && request === activateRequest.current && shown() && listing.state.status !== 'error') setKeptDropped('unsettled');
          finishOpening(token, true);
          return;
        }
      }
      try {
        const result = await listing.activate(entryId);
        finishOpening(token, result.kind === 'folder');
        if (shown() && result.kind === 'folder' && result.path !== null) go(result.path, undefined, clickedAt);
      } catch (error: unknown) {
        finishOpening(token, false);
        const code = toFaultCode(error);
        if (code !== 'cancelled' && code !== 'stale_request' && shown()) setLaunchError(code);
      }
    })();
  };
  return {
    state, setState, tab, location, listing, actionError, launchError, keptDropped, opening, update, navigate, changeView, activate,
    dropKept: setKeptDropped,
    generation: epoch,
    restore: (next: PaneState) => { generation.current += 1; listing.stop(); setActionError(null); setLaunchError(null); setKeptDropped(null); showOpening(null); setState(next); setRefresh(value => value + 1); },
    add: (path?: string) => setState(value => addTab(value, path ?? projectRoot)),
    initializeRoot: (root: string) => setState(value => initializePaneRoot(value, root)),
    close: (tabId: string) => setState(value => closeTab(value, tabId)),
    reopen: () => setState(reopenTab),
    protect: () => setState(value => protectTab(value, value.activeId)),
    travel: (delta: -1 | 1) => {
      // Only a jump to a different path loads a listing; anything else is not timed.
      const target = tab.history[tab.cursor + delta];
      if (target && target.path !== path) navigationTiming.begin(pane, performance.now());
      update(value => travelTab(value, delta));
    },
    up: () => { const target = upTarget(path); if (target) navigate(target.path, target.focusId); },
    // A reload retains the shown rows, so no first-rows paint marks its end; it is not timed.
    reload: () => { if (desktop && source === 'real' && path && visible) listing.refresh(path, id, view.current); },
  };
}
