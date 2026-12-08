import { useLayoutEffect, useRef, type RefObject } from 'react';
import { toFaultCode } from '../../shared/fault';
import { ROW_HEIGHT } from './fixed-list';
import type { ListingController } from './listing';
import type { ListPosition, PositionUpdate } from './navigation';
import { syntheticRow } from './synthetic';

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
  readonly sync?: () => void;
};
export function useListPosition(options: PositionOptions) {
  const latest = useRef(options);
  latest.current = options;
  const restoring = useRef(true);
  // The request whose remembered rows the user scrolled; its completion keeps that place.
  const scrolledSeed = useRef<string | undefined>(undefined);
  const isCurrent = ({ synthetic, listing, path, tabId }: PositionOptions) => synthetic || (listing.path === path && listing.tabId === tabId);
  const current = isCurrent(options);
  const revision = options.synthetic ? 0 : options.listing.state.revision;
  const requestId = options.synthetic ? undefined : options.listing.requestId;
  const seeded = !options.synthetic && current && options.listing.state.seeded === true;
  const ready = options.visible && current && (options.synthetic || options.listing.state.status === 'complete' || options.listing.state.status === 'capped');
  // Remembered rows are the ones that were on screen: show them at that scroll position at once.
  useLayoutEffect(() => {
    if (!seeded || !latest.current.visible) return;
    const { position, scroller, sync } = latest.current;
    const element = scroller.current;
    if (!element) return;
    element.scrollTop = position.scrollIndex * ROW_HEIGHT + position.scrollTop % ROW_HEIGHT;
    sync?.();
  }, [seeded, requestId]);
  useLayoutEffect(() => {
    restoring.current = true;
    if (!ready) return;
    if (scrolledSeed.current !== undefined) {
      const kept = scrolledSeed.current === requestId;
      scrolledSeed.current = undefined;
      if (kept) { restoring.current = false; record(); return; }
    }
    let active = true;
    const { position, listing, synthetic, scroller } = latest.current;
    void (async () => {
      try {
        const focus = !synthetic && position.focusedId ? await listing.locate(position.focusedId) : position.focusedIndex;
        const scroll = !synthetic && position.scrollId ? await listing.locate(position.scrollId) : position.scrollIndex;
        if (!active || !restoring.current) return;
        const element = scroller.current;
        // A refresh can remove the anchor. Keep its prior offset and let the
        // browser clamp to the shorter list instead of jumping back to row zero.
        if (element) element.scrollTop = Math.max(0, scroll ?? position.scrollIndex) * ROW_HEIGHT + position.scrollTop % ROW_HEIGHT;
        const top = element?.scrollTop ?? 0;
        const scrollIndex = Math.floor(top / ROW_HEIGHT);
        const selected = new Set(position.selected);
        if (focus === null && position.focusedId) selected.delete(position.focusedId);
        latest.current.onPosition(current => ({ ...current, selected, focusedId: focus === null ? null : position.focusedId,
          focusedIndex: focus ?? 0, scrollIndex, scrollId: scroll === null ? listing.cache.row(scrollIndex)?.id ?? null : position.scrollId,
          scrollTop: top }));
      } catch (error) {
        const code = toFaultCode(error);
        if (code !== 'stale_request' && code !== 'cancelled') latest.current.onPosition(current => ({ ...current, scrollId: null }));
      } finally { if (active) restoring.current = false; }
    })();
    return () => { active = false; };
  }, [revision, ready, requestId]);

  // Stores the current scroll offset and the entry at its top row.
  const record = () => {
    const { listing, synthetic, scroller, onPosition } = latest.current;
    const top = scroller.current?.scrollTop ?? 0, index = Math.floor(top / ROW_HEIGHT);
    const entry = synthetic ? syntheticRow(index) : listing.cache.row(index);
    const scrollId = entry?.id ?? null;
    onPosition(current => top === current.scrollTop && scrollId === current.scrollId ? current : { ...current, scrollTop: top, scrollIndex: index, scrollId });
  };
  const changed = () => {
    if (!latest.current.visible || restoring.current || latest.current.listing.state.viewPending || !isCurrent(latest.current)) return;
    const { listing, synthetic } = latest.current;
    if (!synthetic && listing.state.status !== 'complete' && listing.state.status !== 'capped') return;
    record();
  };
  const interrupt = () => {
    restoring.current = false;
    const { listing, synthetic } = latest.current;
    if (!synthetic && listing.state.seeded && isCurrent(latest.current)) scrolledSeed.current = listing.requestId;
  };
  return { changed, interrupt };
}
