import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react';
import { toFaultCode } from '../../shared/fault';
import { revealRow, ROW_HEIGHT } from './fixed-list';
import type { ListingController } from './listing';
import type { ListPosition, PositionUpdate } from './navigation';
import { syntheticRow } from './synthetic';
import { createScrollCommit } from './scroll-commit';

/** A list's scroll position that is not stored yet. `flush` stores it now and returns its change, for a caller that reads the pane state before the next render. */
export type ScrollHandle = { readonly flush: () => PositionUpdate | undefined };

type PositionOptions = {
  readonly visible: boolean;
  readonly listing: ListingController;
  readonly synthetic: boolean;
  readonly position: ListPosition;
  readonly onPosition: (update: PositionUpdate) => void;
  readonly scroller: RefObject<HTMLDivElement | null>;
  // The folder and tab this list shows; the pane's listing may still be the one being left.
  readonly path: string;
  readonly tabId: string;
  /** How many rows the list is drawn with. */
  readonly count?: number;
  readonly sync?: () => void;
  // Holds this list's scroll handle while it is mounted, so the pane can store a waiting scroll before it leaves.
  readonly handle?: RefObject<ScrollHandle | null>;
  // An entry to scroll into view once, when the next listing finds it as the focused one.
  readonly reveal?: RefObject<string | null>;
};
// A scroll offset, the entry at its top row, and the pane's position callback
// and listing snapshot (request and revision) when it was read.
type ScrollMark = { readonly top: number; readonly index: number; readonly scrollId: string | null; readonly onPosition: (update: PositionUpdate) => void;
  readonly requestId: string | undefined; readonly revision: number };
const scrollUpdate = ({ top, index, scrollId }: ScrollMark): PositionUpdate => current =>
  top === current.scrollTop && scrollId === current.scrollId ? current : { ...current, scrollTop: top, scrollIndex: index, scrollId };
export function useListPosition(options: PositionOptions) {
  const latest = useRef(options);
  latest.current = options;
  const restoring = useRef(true);
  // The request whose remembered rows the user scrolled; its completion keeps that place.
  const scrolledSeed = useRef<string | undefined>(undefined);
  // Scrolling stores its position once, after it stops. A mark keeps the pane
  // callback of its own render, so a pane hidden meanwhile still takes it.
  const [pendingScroll] = useState(() => {
    // A top row whose page had not arrived when it was scrolled to is read
    // again, while the list still shows the same snapshot.
    const settle = (mark: ScrollMark): ScrollMark => {
      const { listing, synthetic } = latest.current;
      if (mark.scrollId !== null || synthetic || listing.requestId !== mark.requestId || listing.state.revision !== mark.revision) return mark;
      const scrollId = listing.cache.row(mark.index)?.id ?? null;
      return scrollId === null ? mark : { ...mark, scrollId };
    };
    // The mark the last commit stored, for `flush` to return.
    let stored: ScrollMark | null = null;
    const take = () => { const mark = stored; stored = null; return mark; };
    const delayed = createScrollCommit<ScrollMark>(mark => {
      const settled = settle(mark);
      stored = settled;
      settled.onPosition(scrollUpdate(settled));
    });
    return {
      push: (mark: ScrollMark) => delayed.push(mark),
      flush(): PositionUpdate | undefined { take(); delayed.flush(); const mark = take(); return mark ? scrollUpdate(mark) : undefined; },
      cancel: () => delayed.cancel(),
    };
  });
  const { handle } = options;
  useLayoutEffect(() => {
    if (!handle) return;
    handle.current = pendingScroll;
    return () => { if (handle.current === pendingScroll) handle.current = null; };
  }, [handle, pendingScroll]);
  // Leaving the folder, tab or project stores a scroll still waiting.
  useEffect(() => () => { pendingScroll.flush(); }, [pendingScroll]);
  const isCurrent = ({ synthetic, listing, path, tabId }: PositionOptions) => synthetic || (listing.path === path && listing.tabId === tabId);
  const current = isCurrent(options);
  const revision = options.synthetic ? 0 : options.listing.state.revision;
  const requestId = options.synthetic ? undefined : options.listing.requestId;
  const seeded = !options.synthetic && current && options.listing.state.seeded === true;
  const ready = options.visible && current && (options.synthetic || options.listing.state.status === 'complete' || options.listing.state.status === 'capped');
  // The list goes to its saved scroll position as soon as it is long enough,
  // before its rows are first painted, and only once: the anchor lookup below
  // still corrects it when the listing is complete.
  const placed = useRef(false);
  const reachable = options.visible && current && !options.synthetic && (options.count ?? 0) > options.position.scrollIndex;
  useLayoutEffect(() => {
    if (placed.current || !reachable) return;
    placed.current = true;
    if (seeded) return;
    const { position, scroller, sync } = latest.current;
    const element = scroller.current;
    if (!element) return;
    element.scrollTop = position.scrollIndex * ROW_HEIGHT + position.scrollTop % ROW_HEIGHT;
    sync?.();
  }, [reachable, seeded]);
  // Remembered rows are the ones that were on screen: show them at that scroll position at once.
  useLayoutEffect(() => {
    if (!seeded || !latest.current.visible) return;
    placed.current = true;
    const { position, scroller, sync } = latest.current;
    const element = scroller.current;
    if (!element) return;
    element.scrollTop = position.scrollIndex * ROW_HEIGHT + position.scrollTop % ROW_HEIGHT;
    sync?.();
  }, [seeded, requestId]);
  useLayoutEffect(() => {
    // A scroll still waiting is where the list is now: store it, and restore
    // from it below instead of from the older place in the props.
    const waiting = pendingScroll.flush();
    restoring.current = true;
    if (!ready) return;
    if (scrolledSeed.current !== undefined) {
      const kept = scrolledSeed.current === requestId;
      scrolledSeed.current = undefined;
      if (kept) { restoring.current = false; record(); return; }
    }
    let active = true;
    const { listing, synthetic, scroller } = latest.current;
    const position = waiting ? waiting(latest.current.position) : latest.current.position;
    void (async () => {
      try {
        const focus = !synthetic && position.focusedId ? await listing.locate(position.focusedId) : position.focusedIndex;
        const scroll = !synthetic && position.scrollId ? await listing.locate(position.scrollId) : position.scrollIndex;
        if (!active || !restoring.current) return;
        const element = scroller.current;
        // A refresh can remove the anchor. Keep its prior offset and let the
        // browser clamp to the shorter list instead of jumping back to row zero.
        if (element) element.scrollTop = Math.max(0, scroll ?? position.scrollIndex) * ROW_HEIGHT + position.scrollTop % ROW_HEIGHT;
        const { reveal } = latest.current;
        const shown = reveal?.current != null && reveal.current === position.focusedId;
        if (reveal && shown) {
          reveal.current = null;
          if (element && focus !== null) element.scrollTop = revealRow(focus, element.scrollTop, element.clientHeight);
        }
        const top = element?.scrollTop ?? 0;
        const scrollIndex = Math.floor(top / ROW_HEIGHT);
        const gone = focus === null ? position.focusedId : null;
        // What was selected while the rows were looked up, as by Ctrl+A, stays.
        latest.current.onPosition(current => ({ ...current, selected: gone !== null && current.selected.has(gone) ? new Set([...current.selected].filter(id => id !== gone)) : current.selected, focusedId: focus === null ? null : position.focusedId,
          focusedIndex: focus ?? 0, scrollIndex, scrollId: scroll === null || shown ? listing.cache.row(scrollIndex)?.id ?? null : position.scrollId,
          scrollTop: top }));
      } catch (error) {
        const code = toFaultCode(error);
        if (code !== 'stale_request' && code !== 'cancelled') latest.current.onPosition(current => ({ ...current, scrollId: null }));
      } finally { if (active) restoring.current = false; }
    })();
    return () => { active = false; };
  }, [revision, ready, requestId]);

  // The current scroll offset and the entry at its top row.
  const measure = (): ScrollMark => {
    const { listing, synthetic, scroller, onPosition } = latest.current;
    const top = scroller.current?.scrollTop ?? 0, index = Math.floor(top / ROW_HEIGHT);
    const entry = synthetic ? syntheticRow(index) : listing.cache.row(index);
    return { top, index, scrollId: entry?.id ?? null, onPosition, requestId: synthetic ? undefined : listing.requestId, revision: synthetic ? 0 : listing.state.revision };
  };
  // Stores the current scroll position now, in place of one still waiting.
  const record = () => {
    pendingScroll.cancel();
    const mark = measure();
    mark.onPosition(scrollUpdate(mark));
  };
  const changed = () => {
    if (!latest.current.visible || restoring.current || latest.current.listing.state.viewPending || !isCurrent(latest.current)) return;
    const { listing, synthetic } = latest.current;
    if (!synthetic && listing.state.status !== 'complete' && listing.state.status !== 'capped') return;
    pendingScroll.push(measure());
  };
  const interrupt = () => {
    restoring.current = false;
    const { listing, synthetic } = latest.current;
    if (!synthetic && listing.state.seeded && isCurrent(latest.current)) scrolledSeed.current = listing.requestId;
  };
  return { changed, interrupt };
}
