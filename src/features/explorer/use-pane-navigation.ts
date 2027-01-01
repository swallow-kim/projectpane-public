import { useEffect, useRef, useState } from 'react';
import { resolveNavigationPath } from './navigation-path';
import { desktop } from '../../shared/ipc';
import { REMOTE_SERVERS } from '../../shared/features';
import { isRemotePath, parseRemotePath, typedRemotePath } from '../../shared/remote-path';
import { toFaultCode, type FaultCode } from '../../shared/fault';
import { addTab, childPath, closeTab, createPane, currentLocation, emptyPosition, isPlainName, isVolumeRoot, navigateTab, upTarget, rememberPosition, travelTab, travelToTab, updateTab, type ExplorerTab, type PaneState, type TabView } from './navigation';
import type { ScrollHandle } from './use-list-position';
import { useListing } from './use-listing';
import { SETTLE_WAIT_MS, type ListingSeed, type SyncResult } from './listing';
import { reopenTab, protectTab, initializePaneRoot } from './navigation';
import { navigationTiming } from './navigation-timing';
import type { Entry, LaunchVerb } from '../../shared/contracts';
import type { ListingPrefetch } from './listing-prefetch';
import { ROW_HEIGHT } from './fixed-list';
import { placeId } from '../places/places';
import { noteServers, onServerChange } from '../remote/server-changes';
import { remoteEdits } from '../remote/remote-edits';
import { readPreference } from '../../shared/preferences';

// Keep "Opening" readable even when the launch reply comes back at once.
const OPENING_MIN_MS = 1500;
/** How many folders' remembered rows a pane keeps for going back and forward. */
export const MAX_SEEDS = 32;

/** Why an action kept during a background refresh was not run. */
export type KeptDropReason = 'changed' | 'unsettled' | 'elsewhere' | 'uncopied' | 'unopened';
/** What the list knows about the entry it asks to open, and how Windows should open a file. */
export type ActivateOptions = { readonly name?: string; readonly kind?: Entry['kind']; readonly verb?: LaunchVerb;
  /** The name on the server is not `name`, which only stands for it. */
  readonly locked?: boolean };

export function usePaneNavigation(pane: number, initialPath: string | undefined, visible: boolean, restored?: PaneState, projectRoot?: string, homeRoot = false) {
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
  // The shown list's scroll position not stored yet (see use-list-position).
  // Every move away from the shown position stores it first, while its update
  // still finds the tab and folder it belongs to.
  const scroll = useRef<ScrollHandle | null>(null);
  const flushScroll = () => scroll.current?.flush();
  // The rows on screen when each folder was left, per tab, path and view, so
  // going back or forward can show them while the folder is read again.
  const seeds = useRef(new Map<string, ListingSeed>());
  // The path a history move is going to; only that move uses a remembered seed.
  const seedNext = useRef<string | null>(null);
  const seedKey = (tabId: string, at: string, tabView: TabView) => JSON.stringify([tabId, at, tabView]);
  // The listing read ahead for the next project's shown tab (see `prepare`); the restore that follows takes it over.
  const prefetchNext = useRef<ListingPrefetch | null>(null);
  useEffect(() => () => prefetchNext.current?.cancel(), []);
  // Must run before the location changes: leaving stops the listing.
  const rememberRows = () => {
    if (listing.path !== path || listing.tabId !== id) return;
    const seed = listing.snapshot();
    if (!seed) return;
    const key = seedKey(id, path, view.current);
    seeds.current.delete(key);
    seeds.current.set(key, seed);
    for (const oldest of seeds.current.keys()) {
      if (seeds.current.size <= MAX_SEEDS) break;
      seeds.current.delete(oldest);
    }
  };
  // A seed of the same path taken at another scroll position (the folder is in
  // the history twice) would show the wrong rows; it is dropped.
  const takeSeed = (): ListingSeed | undefined => {
    const key = seedKey(id, path, view.current), seed = seeds.current.get(key);
    seeds.current.delete(key);
    const { scrollIndex } = currentLocation(current.current.tab).position;
    return seed && scrollIndex >= seed.first && scrollIndex <= seed.last ? seed : undefined;
  };
  useEffect(() => {
    setActionError(null);
    setLaunchError(null);
    setKeptDropped(null);
    showOpening(null);
    const seedPath = seedNext.current;
    seedNext.current = null;
    const prefetch = prefetchNext.current ?? undefined;
    prefetchNext.current = null;
    if (visible && desktop && source === 'real' && path) listing.navigate(path, id, view.current, seedPath === path ? takeSeed() : undefined, prefetch);
    else { prefetch?.cancel(); listing.stop(); }
    return () => listing.stop();
  }, [listing, visible, source, path, id, refresh]);

  // The entry of a server leads to another one: nothing that was seen or selected there is kept, and the
  // folder on the screen is read as if it had just been opened.
  useEffect(() => onServerChange(server => {
    const isThere = (at: string) => parseRemotePath(at)?.server === server;
    for (const key of seeds.current.keys()) if (isThere((JSON.parse(key) as [string, string])[1])) seeds.current.delete(key);
    flushScroll();
    setState(value => !value.tabs.some(tab => tab.history.some(({ path }) => isThere(path))) ? value : { ...value, tabs: value.tabs.map(tab => ({
      ...tab, history: tab.history.map(location => isThere(location.path) ? { ...location, position: emptyPosition() } : location) })) });
    if (!isThere(currentLocation(current.current.tab).path)) return;
    generation.current += 1; listing.stop();
    setActionError(null); setLaunchError(null); setKeptDropped(null); showOpening(null); setRefresh(value => value + 1);
  }), [listing]);

  const update = (change: (value: ExplorerTab) => ExplorerTab) => setState(value => {
    const active = value.tabs.find(item => item.id === value.activeId);
    return active ? updateTab(value, change(active)) : value;
  });
  const navigate = (nextPath: string, focusId?: string) => {
    go(nextPath, focusId, performance.now());
  };
  /** Goes where the address bar says. While nobody has edited it, that is the folder on the screen, whatever its name looks like. */
  const openAddress = (text: string) => { go(text, undefined, performance.now(), text === path ? parseRemotePath : typedRemotePath); };
  // The shared body of navigate. The clock starts (at `startedAt`, which for an
  // open is the click) only when a new location load really begins, so a no-op
  // never leaves a pending start behind.
  const go = (nextPath: string, focusId: string | undefined, startedAt: number, read = parseRemotePath): boolean => {
    if (!desktop || source !== 'real' || !nextPath) return false;
    // Every outcome replaces older launch alerts so two alerts never stack.
    setLaunchError(null);
    setKeptDropped(null);
    try { nextPath = resolveNavigationPath(nextPath, projectRoot, homeRoot, path, read); }
    catch { setActionError('invalid_path'); return false; }
    if (isRemotePath(nextPath) && !REMOTE_SERVERS) { setActionError('invalid_path'); return false; }
    setActionError(null);
    if (nextPath === path) { flushScroll(); listing.refresh(path, id, view.current, true); return false; }
    navigationTiming.begin(pane, startedAt);
    flushScroll();
    rememberRows();
    listing.stop();
    update(value => navigateTab(value, nextPath, focusId));
    return true;
  };
  // To "This PC", the location above every drive: nothing is read for it here, its list reads itself.
  const home = (focusId?: string) => {
    if (!desktop || source !== 'real' || path === '') return;
    setLaunchError(null); setKeptDropped(null); setActionError(null);
    flushScroll();
    rememberRows();
    listing.stop();
    // The place is focused, not selected: nothing at "This PC" can be selected for a file action.
    update(value => rememberPosition(navigateTab(value, ''), { ...emptyPosition(), focusedId: focusId ?? null }));
  };
  const viewRequest = useRef(0);
  const changeView = (next: TabView) => {
    const request = ++viewRequest.current;
    // A filter change resets the position; a scroll stored after it would bring back the old place.
    flushScroll();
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
  /** For an entry that is not opened at once, resolves when that has been tried; false when it failed. */
  const activate = (entryId: string, options: ActivateOptions = {}): Promise<boolean> | undefined => {
    if (!desktop || source !== 'real' || !visible) return;
    const clickedAt = performance.now();
    const request = ++activateRequest.current;
    // A listed folder whose name Windows keeps as written opens without asking
    // the app for its path. Links and other names still go through the app.
    if (options.kind === 'folder' && options.name && !options.locked && isPlainName(options.name, path) && (options.verb ?? 'default') === 'default') {
      showOpening(null);
      go(childPath(path, options.name), undefined, clickedAt);
      return;
    }
    setActionError(null);
    setLaunchError(null);
    setKeptDropped(null);
    const token = showOpening(options.name ?? null), isAnother = noteServers(path);
    const shown = () => generation.current === epoch && current.current.tab.id === id && currentLocation(current.current.tab).path === path && current.current.visible;
    return (async () => {
      if (listing.state.refreshing || listing.state.viewPending) {
        // Keep the request while the retained rows are swapped for fresh ones.
        const ready = await listing.settled(SETTLE_WAIT_MS);
        if (!ready || request !== activateRequest.current) {
          if (!ready && request === activateRequest.current && shown() && listing.state.status !== 'error') setKeptDropped('unsettled');
          finishOpening(token, true);
          return ready;
        }
      }
      try {
        const result = await listing.activate(entryId, options.verb);
        // A file on a server is edited here. It is on its way until the editor has it.
        if (result.kind === 'file' && result.path !== null) await remoteEdits.begin(result.path, options.verb === 'open_with' ? 'open_with' : readPreference('remoteEditor'), isAnother);
        finishOpening(token, result.kind === 'folder');
        if (shown() && result.kind === 'folder' && result.path !== null) go(result.path, undefined, clickedAt);
        return true;
      } catch (error: unknown) {
        finishOpening(token, false);
        const code = toFaultCode(error);
        if (code !== 'cancelled' && code !== 'stale_request' && shown()) setLaunchError(code);
        return false;
      }
    })();
  };
  // Prepares a move to history entry `cursor`. Only a move to another path loads
  // a listing, so only that one is timed and may show the target's remembered rows.
  const leaveFor = (cursor: number): boolean => {
    const target = tab.history[cursor];
    if (!target || cursor === tab.cursor) return false;
    flushScroll();
    rememberRows();
    if (target.path !== path) {
      navigationTiming.begin(pane, performance.now());
      seedNext.current = target.path;
    }
    return true;
  };
  return {
    state, setState, tab, location, listing, actionError, launchError, keptDropped, opening, update, navigate, openAddress, changeView, activate,
    dropKept: setKeptDropped,
    dismissActionError: () => setActionError(null),
    dismissLaunchError: () => setLaunchError(null),
    generation: epoch, scroll,
    // The pane state including a scroll still waiting: the update flushed here
    // reaches `state` only at the next render.
    snapshot: (): PaneState => {
      const update = flushScroll(), previous = location.position, next = update?.(previous);
      return !next || next === previous || state.activeId !== tab.id ? state : updateTab(state, rememberPosition(tab, next));
    },
    // A project switch. The rows on screen are remembered like a history move's,
    // so coming back to this project shows them at once while the folder is read
    // again; the incoming project's shown tab uses its own remembered rows.
    restore: (next: PaneState) => {
      flushScroll(); rememberRows(); generation.current += 1; listing.stop();
      const shown = next.tabs.find(item => item.id === next.activeId) ?? next.tabs[0];
      seedNext.current = shown ? currentLocation(shown).path : null;
      setActionError(null); setLaunchError(null); setKeptDropped(null); showOpening(null); setState(next); setRefresh(value => value + 1);
    },
    /**
     * Before a project switch: reads ahead the folder `next` shows, while this
     * pane keeps showing what it shows now. Settles once the rows at its saved
     * scroll position are ready to be drawn: at once when they are remembered
     * from an earlier visit, otherwise when the prefetch has read them (or failed).
     */
    prepare: (next: PaneState): Promise<void> => {
      prefetchNext.current?.cancel();
      prefetchNext.current = null;
      const shown = next.tabs.find(item => item.id === next.activeId) ?? next.tabs[0];
      if (!desktop || !shown || shown.source !== 'real') return Promise.resolve();
      const { path: at, position } = currentLocation(shown);
      if (!at) return Promise.resolve();
      const seed = seeds.current.get(seedKey(shown.id, at, shown.view));
      if (seed && position.scrollIndex >= seed.first && position.scrollIndex <= seed.last) return Promise.resolve();
      // Enough rows to fill the tallest list the window can hold, below the saved top row.
      const rows = Math.ceil(window.innerHeight / ROW_HEIGHT) + 1;
      const prefetch = listing.prefetch(at, shown.id, shown.view, { first: position.scrollIndex, last: position.scrollIndex + rows });
      prefetchNext.current = prefetch;
      return prefetch?.ready ?? Promise.resolve();
    },
    /** A prepared project switch that will not happen: show this pane's own folder again, from the rows on screen. */
    abandon: () => {
      const prefetch = prefetchNext.current;
      prefetchNext.current = null;
      prefetch?.cancel();
      if (!listing.held) return;
      flushScroll(); rememberRows();
      seedNext.current = path;
      setRefresh(value => value + 1);
    },
    select: (tabId: string) => { flushScroll(); setState(value => value.tabs.some(item => item.id === tabId) ? { ...value, activeId: tabId } : value); },
    add: (path?: string) => { flushScroll(); setState(value => addTab(value, path ?? projectRoot)); },
    initializeRoot: (root: string) => setState(value => initializePaneRoot(value, root)),
    close: (tabId: string) => { flushScroll(); setState(value => closeTab(value, tabId, projectRoot)); },
    reopen: () => { flushScroll(); setState(reopenTab); },
    protect: () => setState(value => protectTab(value, value.activeId)),
    travel: (delta: -1 | 1) => {
      if (leaveFor(tab.cursor + delta)) update(value => travelTab(value, delta));
    },
    // A jump to any entry of the tab's history (the back and forward menus).
    travelTo: (cursor: number) => {
      if (leaveFor(cursor)) update(value => travelToTab(value, cursor));
    },
    up: () => {
      const target = upTarget(path);
      if (target) navigate(target.path, target.focusId);
      else if (isVolumeRoot(path)) home(placeId(path));
    },
    home,
    // A reload retains the shown rows, so no first-rows paint marks its end; it is not timed.
    // Returns whether a new read started. `again` is for what the person does (see `ListingController.refresh`).
    reload: (again = false) => {
      if (!desktop || source !== 'real' || !path || !visible) return false;
      // Stored while the rows it was read from are still the current ones.
      flushScroll();
      return listing.refresh(path, id, view.current, again);
    },
    // Applies the folder's changes item by item. Starts under the same conditions as `reload`.
    sync: (): Promise<SyncResult> | false => {
      if (!desktop || source !== 'real' || !path || !visible) return false;
      flushScroll();
      return listing.sync(path, id, view.current);
    },
  };
}
