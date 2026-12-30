import { t, useLanguage, locale } from '../../shared/i18n';
import { useCallback, useEffect, useImperativeHandle, useLayoutEffect, useRef, useState, type RefObject } from 'react';
import type { Entry } from '../../shared/contracts';
import { SETTLE_WAIT_MS, type ListingController } from './listing';
import type { ListPosition, PositionUpdate, TabView } from './navigation';
import { syntheticRow } from './synthetic';
import { formatModifiedAt, formatSize, typeLabel } from './metadata';
import { useFixedList } from './use-fixed-list';
import { useSelection } from './use-selection';
import { useListPosition, type ScrollHandle } from './use-list-position';
import { EntryIcon, useFileIcons } from './EntryIcon';
import { iconKey } from './icon-cache';
import { LIST_END_SPACE, ROW_HEIGHT } from './fixed-list';
import { INTERNAL_TRANSFER } from '../operations/use-file-transfer';
import type { TransferMode } from '../../shared/operations';
import { FileContextMenu, findMenuAction, type FileMenuAction } from './FileContextMenu';
import { usePreference } from '../../shared/preferences';
import { useMarquee } from './use-marquee';
import { filterTypingKey } from './filter-typing';
import { EMPTY_JUMP, typeJump } from './jump-typing';
import { ColumnHeading, useColumnWidths } from './ColumnHeading';
import { RenameField, type InlineRename } from './RenameField';
import type { ActivateOptions, KeptDropReason } from './use-pane-navigation';
import { navigationTiming } from './navigation-timing';
import { CompareBadge, compareMarkText } from '../compare/CompareStrip';
import type { CompareMarks } from '../compare/compare-runner';

/**
 * A file's name with its extension drawn fainter. The two parts are inline
 * neighbours, so the row's text and accessible name stay the whole name.
 */
function EntryName({ kind, name }: { readonly kind: Entry['kind']; readonly name: string }) {
  const dot = kind === 'file' ? name.lastIndexOf('.') : -1;
  if (dot <= 0 || dot === name.length - 1) return <>{name}</>;
  return <>{name.slice(0, dot)}<span className="file-ext">{name.slice(dot)}</span></>;
}

/** A menu item chosen during a refresh and waiting for the swap. `name` is set for "Open". */
export type MenuWait = { readonly label: string; readonly name?: string };

/** Opens the menu of the folder itself, with nothing selected. */
export type OpenFolderMenu = (at: { readonly x: number; readonly y: number }) => void;

const NO_MODIFIERS = { ctrlKey: false, shiftKey: false, metaKey: false } as const;

export function FileList({ pane, path, tabId, visible, synthetic, listing, composing, position, onPosition, scrollHandle, revealEntry, rename, folderMenuHandle, onActivate, transfer, nativeTransfer, onNativeMenu, beginPointerDrag, beginDrag, canDrop, endDrag, drop, onSelectionPending, menuActions, cancelTransfer, typeFilter, onBack, eraseFilter, onMenuWait, onMenuDropped, onMenuOpenChange, onLeaveFocused, view, sort, toggleFoldersFirst, compareMarks }: {
  /** With "compare two panes" on: this folder's entries that differ from the other pane's, by entry id. */
  readonly compareMarks?: CompareMarks;
  // The folder and tab shown here. Until the pane's listing is for both, it is
  // still the one being left and this list neither reads nor shows it.
  readonly path: string;
  readonly tabId: string;
  readonly onMenuWait?: (wait: MenuWait | null) => void;
  /** Reports a kept item that was not run; `null` clears that report when an item runs. */
  readonly onMenuDropped?: (reason: KeptDropReason | null) => void;
  readonly onMenuOpenChange?: (open: boolean) => void;
  /** This list is being replaced (another folder, tab or project) while it holds the keyboard focus. */
  readonly onLeaveFocused?: () => void;
  readonly typeFilter?: (key: string) => boolean;
  /** The tab's sort and filter, shown on the column titles. */
  readonly view: TabView;
  /** Sorts by a column title; absent where the list cannot be sorted. */
  readonly sort?: (key: TabView['sort']) => void;
  /** Turns "Folders first" on or off from the column titles' menu. */
  readonly toggleFoldersFirst?: () => void;
  readonly onNativeMenu?: (at: { x: number; y: number }, entryId?: string) => boolean;
  readonly onBack?: () => void;
  readonly eraseFilter?: () => boolean;
  readonly cancelTransfer?: () => boolean;
  readonly nativeTransfer?: (action: 'absolute_path') => void;
  readonly beginPointerDrag?: (event: PointerEvent, entryId: string, started: () => void) => void;
  readonly menuActions?: readonly FileMenuAction[];
  readonly onSelectionPending?: (pending: boolean) => void;
  readonly transfer?: (action: 'copy' | 'move' | 'paste' | 'paste_legacy') => void;
  readonly beginDrag?: () => string | null;
  readonly canDrop?: () => boolean;
  readonly endDrag?: () => void;
  readonly drop?: (token: string, mode: TransferMode) => void;
  readonly pane: number;
  readonly visible: boolean;
  readonly synthetic: boolean;
  readonly listing: ListingController;
  readonly composing: () => boolean;
  readonly position: ListPosition;
  readonly onPosition: (update: PositionUpdate) => void;
  /** Receives this list's scroll position that is not stored yet, for the pane to store before it leaves. */
  readonly scrollHandle?: RefObject<ScrollHandle | null>;
  /** An entry the next listing scrolls into view, if it is the focused one. */
  readonly revealEntry?: RefObject<string | null>;
  /** The focused entry whose name is being edited in the list. */
  readonly rename?: InlineRename;
  /** Receives what a right-click on this list's empty space does, for the pane's bottom row. */
  readonly folderMenuHandle?: RefObject<OpenFolderMenu | null>;
  readonly onActivate: (entryId: string, options?: ActivateOptions) => void;
}) {
  useLanguage();
  const fileIcons = useFileIcons();
  const columns = useColumnWidths(pane);
  const scroller = useRef<HTMLDivElement>(null);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const closeMenu = useCallback(() => { setMenu(null); scroller.current?.focus({ preventScroll: true }); }, []);
  const menuReady = visible && !synthetic && !composing() && !listing.state.viewPending
    && (['complete', 'capped'].includes(listing.state.status) || listing.state.refreshing === true);
  useEffect(() => { if (!menuReady) setMenu(null); }, [menuReady]);
  const menuOpen = menu !== null && menuReady;
  useEffect(() => { onMenuOpenChange?.(menuOpen); }, [menuOpen]);
  useEffect(() => () => onMenuOpenChange?.(false), []);
  // A layout cleanup runs while the list is still in the page, so it can still tell that it, or the name field in it, has the focus.
  const leaveFocused = useRef(onLeaveFocused); leaveFocused.current = onLeaveFocused;
  useLayoutEffect(() => () => { if (scroller.current?.contains(document.activeElement)) leaveFocused.current?.(); }, []);
  // With the Windows menu as the default, a plain right-click on a row asks
  // Windows first and Shift+right-click opens this app's menu.
  const contextMenu = usePreference('contextMenu');
  // With "jump", characters typed in the list move to a matching name instead of starting a filter.
  const typing = usePreference('typing');
  const jump = useRef({ buffer: EMPTY_JUMP, token: 0 });
  const latestMenuActions = useRef(menuActions);
  latestMenuActions.current = menuActions;
  const latestPosition = useRef(position);
  latestPosition.current = position;
  // A menu item chosen over retained rows is bound to the selection and focused
  // entry of that moment. After the swap it runs only if both are unchanged and
  // still listed, as the item of the same id in the menu rebuilt from the
  // fresh snapshot, once the focused index points at the focused entry again.
  // With nothing selected the item acts on the folder, so the focus, which the
  // fresh rows may place on the first row, does not matter.
  const menuRun = useRef(0);
  const [queuedMenu, setQueuedMenu] = useState<{ readonly token: number; readonly id: string; readonly at: { x: number; y: number }; readonly focusedIndex: number | null; readonly unchanged: () => boolean } | null>(null);
  const runMenuAction = (action: FileMenuAction, at: { x: number; y: number }) => {
    if (!listing.state.refreshing) {
      // A new item replaces the report of an earlier one that was not run.
      onMenuDropped?.(null);
      action.run(at);
      return;
    }
    const token = ++menuRun.current;
    const chosen = latestPosition.current;
    const onFolder = chosen.selected.size === 0;
    const focusedId = onFolder ? null : chosen.focusedId;
    const ids = [...new Set([...(focusedId ? [focusedId] : []), ...chosen.selected])];
    const unchanged = () => {
      const now = latestPosition.current;
      return token === menuRun.current && (onFolder || now.focusedId === focusedId) && now.selected.size === chosen.selected.size
        && [...chosen.selected].every(id => now.selected.has(id));
    };
    const drop = (reason?: KeptDropReason) => {
      if (token !== menuRun.current) return;
      onMenuWait?.(null);
      if (reason) onMenuDropped?.(reason);
    };
    onMenuWait?.({ label: action.label, name: action.opens && focusedId ? focusedEntry(focusedId)?.name : undefined });
    void (async () => {
      const ready = await listing.settled(SETTLE_WAIT_MS);
      if (token !== menuRun.current) return;
      if (!ready) { drop(listing.state.status === 'error' ? undefined : 'unsettled'); return; }
      let focusedIndex = latestPosition.current.focusedIndex;
      try {
        for (const id of ids) {
          if (!unchanged()) break;
          const index = await listing.locate(id);
          if (index === null) { drop('changed'); return; }
          if (id === focusedId) focusedIndex = index;
        }
        if (focusedId && unchanged() && (await listing.entryAt(focusedIndex))?.id !== focusedId) { drop('changed'); return; }
      } catch { drop('changed'); return; }
      if (!unchanged()) { drop('changed'); return; }
      if (focusedId) onPosition(current => current.focusedId === focusedId && current.focusedIndex !== focusedIndex ? { ...current, focusedIndex } : current);
      setQueuedMenu({ token, id: action.id, at, focusedIndex: focusedId ? focusedIndex : null, unchanged });
    })();
  };
  // Runs after the focused index update above has been rendered, so the
  // rebuilt menu item reads the focused entry's own row.
  useEffect(() => {
    if (!queuedMenu || queuedMenu.token !== menuRun.current) return;
    setQueuedMenu(null);
    const runnable = queuedMenu.unchanged() && (queuedMenu.focusedIndex === null || position.focusedIndex === queuedMenu.focusedIndex);
    menuRun.current++;
    onMenuWait?.(null);
    const latest = findMenuAction(latestMenuActions.current, queuedMenu.id);
    if (!runnable || !latest || latest.disabled || listing.state.refreshing) { onMenuDropped?.('changed'); return; }
    // The person went on elsewhere: an open dialog is not replaced, and the name field does not take what is typed into another field.
    const typing = document.activeElement;
    if (document.querySelector('dialog[open]') || (latest.id === 'rename' && typing instanceof HTMLInputElement && !scroller.current?.contains(typing))) { onMenuDropped?.('elsewhere'); return; }
    latest.run(queuedMenu.at);
  }, [queuedMenu]);
  // Leaving the folder or tab abandons a waiting item without a message.
  useEffect(() => () => { menuRun.current++; onMenuWait?.(null); }, []);
  const initialized = useRef(position.focusedId !== null);
  const current = synthetic || (listing.path === path && listing.tabId === tabId);
  // Remembered rows stand in for the listing until it swaps in.
  const seeded = !synthetic && current && listing.state.seeded === true;
  // Remembered rows standing in for a listing still being read keep the list's length.
  const count = synthetic ? 100_000 : current ? listing.rowCount : 0;
  const virtual = useFixedList(count, scroller, LIST_END_SPACE);
  const first = virtual.rows[0]?.index ?? 0;
  const last = virtual.rows.at(-1)?.index ?? 0;
  // Until the row at the saved scroll position can be drawn, the list stays
  // empty (the bottom row says it is reading): it never shows the top of the
  // folder, or rows still being read, before jumping to the saved place. Once
  // shown, the rows stay for the life of this list.
  const target = position.scrollIndex;
  const settledEmpty = ['complete', 'capped'].includes(listing.state.status) && target >= count;
  const [placed, setPlaced] = useState(false);
  const awaiting = !synthetic && !placed && listing.state.status !== 'error' && !settledEmpty
    && !(current && count > target && listing.shownRow(target) !== undefined);
  useLayoutEffect(() => { if (!placed && !awaiting && current && count > 0) setPlaced(true); }, [placed, awaiting, current, count]);
  const rows = awaiting ? [] : virtual.rows;
  const selection = useSelection({ synthetic, listing, position, onPosition, count, reveal: virtual.scrollToIndex, onPending: onSelectionPending });
  const scroll = useListPosition({ visible, synthetic, listing, position, onPosition, scroller, path, tabId, count, sync: virtual.sync, handle: scrollHandle, reveal: revealEntry });
  const marquee = useMarquee({ scroller, enabled: visible && !composing() && !selection.pending && !menu
    && (synthetic || (!listing.state.viewPending && !listing.state.refreshing && ['complete', 'capped'].includes(listing.state.status))),
    revision: synthetic ? 0 : listing.state.revision, count, selected: position.selected,
    cancelSelection: selection.cancel, commit: selection.marquee });
  const firstEntry = synthetic ? syntheticRow(0) : current && !seeded ? listing.cache.row(0) : undefined;
  const hasFirstRow = firstEntry !== undefined;
  // The first painted rows of the new listing end the navigation clock begun by
  // use-pane-navigation; remembered rows painted before it do not.
  useEffect(() => {
    if (synthetic || !hasFirstRow) return;
    const frame = requestAnimationFrame(() => navigationTiming.firstRows(pane));
    return () => cancelAnimationFrame(frame);
  }, [synthetic, hasFirstRow, pane]);
  // A load that ends without ever showing a row (empty folder, error) must not
  // leave its start for a later, unrelated paint. Runs after the first-rows frame.
  const loadEnded = !synthetic && current && ['complete', 'capped', 'error'].includes(listing.state.status);
  useEffect(() => {
    if (!loadEnded) return;
    const frame = requestAnimationFrame(() => navigationTiming.cancel(pane));
    return () => cancelAnimationFrame(frame);
  }, [loadEnded, pane, listing.state.revision]);
  const loadedAnchor = synthetic ? undefined : current ? listing.cache.row(position.scrollIndex)?.id : undefined;
  useEffect(() => {
    // Scroll events already persist offsets. Only fill a missing anchor when
    // its page arrives; unconditional effect dispatches cascade during keys.
    if (position.scrollId === null && loadedAnchor !== undefined) scroll.changed();
  }, [loadedAnchor, position.scrollId]);
  useEffect(() => {
    if (synthetic || !current || listing.state.status === 'error') return;
    // Before the list reaches the saved position, ask for the rows there, not the ones the scroll is clamped to.
    if (awaiting && count <= target) listing.window(target, target + Math.max(0, last - first));
    else listing.window(first, last);
  }, [synthetic, current, first, last, count, listing, listing.state.revision, awaiting, target]);
  useEffect(() => {
    if (initialized.current || !firstEntry || !count) return;
    initialized.current = true;
    // Focus the first row without selecting it, as File Explorer does: a selected
    // first row flashed on every project switch before the saved position applied.
    onPosition(current => ({ ...current, focusedId: firstEntry.id, anchorId: firstEntry.id }));
  }, [firstEntry, count, onPosition, position]);
  const openFolderMenu: OpenFolderMenu = at => {
    if (!menuActions || !menuReady || selection.pending) return;
    onPosition(current => ({ ...current, selected: new Set(), focusedId: null, anchorId: null }));
    setMenu(at);
  };
  useImperativeHandle(folderMenuHandle, () => openFolderMenu);
  const focusedRowPoint = () => {
    const element = scroller.current?.querySelector('[data-focused="true"]') ?? scroller.current;
    const bounds = element?.getBoundingClientRect();
    return bounds ? { x: bounds.left + 16, y: bounds.top + 16 } : null;
  };
  const activate = (id: string, entry?: Entry) => {
    if (!synthetic && !composing() && !selection.pending) onActivate(id, entry && { name: entry.name, kind: entry.kind });
  };
  const renamingId = rename?.entry.id;
  useLayoutEffect(() => { if (renamingId !== undefined) virtual.scrollToIndex(position.focusedIndex); }, [renamingId]);
  const focusedEntry = (id: string) => {
    const entry = current ? listing.cache.row(position.focusedIndex) : undefined;
    return entry?.id === id ? entry : undefined;
  };
  // Leaving the folder or tab drops a search still running.
  useEffect(() => () => { jump.current.token++; }, []);
  const jumpTo = (key: string) => {
    const typed = typeJump(jump.current.buffer, key, performance.now());
    const token = jump.current.token + 1;
    jump.current = { buffer: typed.buffer, token };
    // Like other actions, a search needs the current, settled rows: retained
    // rows and a view being applied are not the list the worker searches.
    if (!current || !count || listing.state.viewPending || listing.state.refreshing || !['complete', 'capped'].includes(listing.state.status)) return;
    void listing.findPrefix(typed.prefix, typed.fromFocus ? selection.jumpOrigin() : null).then(found => {
      if (!found || token !== jump.current.token) return;
      scroll.interrupt();
      void selection.select(found.index, NO_MODIFIERS);
    }, () => { /* A changed or busy listing: the next character searches again. */ });
  };

  return <><div className="listing-table" style={columns.style}>
    <ColumnHeading widths={columns.widths} change={columns.change} view={view} sort={key => sort?.(key)} disabled={!sort} toggleFoldersFirst={toggleFoldersFirst} />
    <div ref={scroller} className="file-list marquee-list" data-marquee={marquee.active} role="listbox" aria-label={t('패널 {number} 파일 목록', 'Pane {number} file list', { number: pane + 1 })}
      onBlur={() => marquee.cancel()}
      onPointerMove={marquee.move} onPointerUp={marquee.up} onPointerCancel={() => marquee.cancel()} onLostPointerCapture={() => marquee.cancel()}
      onClickCapture={event => { if (marquee.click()) { event.preventDefault(); event.stopPropagation(); } }}
      onContextMenu={event => {
        if (!menuActions) return;
        event.preventDefault();
        openFolderMenu({ x: event.clientX, y: event.clientY });
      }}
      aria-multiselectable="true"
      aria-busy={!synthetic && (listing.state.status === 'loading' || listing.state.viewPending === true || listing.state.refreshing === true)}
      aria-activedescendant={rows.some(row => row.index === position.focusedIndex) ? `row-${pane}-${position.focusedIndex}` : undefined}
      onDragOver={event => { if (!selection.pending && canDrop?.() && event.dataTransfer.types.includes(INTERNAL_TRANSFER)) { event.preventDefault(); event.dataTransfer.dropEffect = event.shiftKey ? 'move' : 'copy'; } }}
      onDrop={event => {
        event.preventDefault();
        if (selection.pending || !canDrop?.()) return;
        drop?.(event.dataTransfer.getData(INTERNAL_TRANSFER), event.shiftKey ? 'move' : 'copy');
      }}
      tabIndex={0} onScroll={() => { setMenu(null); scroll.changed(); marquee.scroll(); }} onWheel={scroll.interrupt}
      onPointerDown={event => { scroll.interrupt(); marquee.down(event); }} onKeyDown={event => {
        if (event.defaultPrevented || composing() || event.nativeEvent.isComposing || event.keyCode === 229) return;
        // Keys typed in the name field are for its text; the window's own shortcuts still work.
        if (event.target instanceof HTMLInputElement) return;
        if (event.key === 'Escape' && marquee.cancel()) { event.preventDefault(); event.stopPropagation(); return; }
        if (marquee.active) { event.preventDefault(); event.stopPropagation(); return; }
        if (event.key === 'Backspace' && !event.ctrlKey && !event.altKey && !event.metaKey && !event.shiftKey && visible
          && event.target === event.currentTarget && !document.querySelector('dialog[open]')) {
          event.preventDefault(); event.stopPropagation();
          if (event.repeat) return;
          if (!eraseFilter?.()) onBack?.();
          return;
        }
        if (visible && event.target === event.currentTarget && !document.querySelector('dialog[open]') && filterTypingKey(event)) {
          // Jump to a matching name. Over rows that are not settled the key is dropped.
          if (typing === 'jump' && !synthetic) {
            event.preventDefault(); event.stopPropagation(); scroll.interrupt(); jumpTo(event.key); return;
          }
          // Redirect one printable key, including when the current filter has no
          // results. The original key's default insertion must not run twice.
          if (typeFilter?.(event.key)) {
            event.preventDefault(); event.stopPropagation(); selection.cancel(); scroll.interrupt(); return;
          }
        }
        // Before the refresh guard: the browser would otherwise send its own
        // contextmenu event, which opens the empty-area menu and clears the selection.
        if (!event.altKey && (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10'))) {
          if (menuActions && menuReady && !selection.pending) {
            event.preventDefault();
            const at = focusedRowPoint();
            if (at && !(event.ctrlKey && event.shiftKey && event.key === 'F10' && onNativeMenu?.(at))) setMenu(at);
          }
          return;
        }
        if (!synthetic && (listing.state.viewPending || listing.state.refreshing)) {
          // The retained rows are not an actionable snapshot. Suppress the
          // browser's default End/Page scrolling as well as stale selection.
          if (['Home', 'End', 'ArrowDown', 'ArrowUp', 'PageDown', 'PageUp', ' '].includes(event.key)
            || ((event.ctrlKey || event.metaKey) && ['a', 'c', 'x', 'v'].includes(event.key.toLowerCase()))) event.preventDefault();
          // Opening the focused row is kept and runs after the swap.
          if (event.key === 'Enter' && !event.ctrlKey && !event.altKey && !event.metaKey && !event.shiftKey) {
            event.preventDefault();
            if (!event.repeat && position.focusedId) activate(position.focusedId, focusedEntry(position.focusedId));
          }
          // So is a rename: a copy or a rename that just ended has selected its entry and reads the folder again.
          if (event.key === 'F2' && !event.ctrlKey && !event.altKey && !event.metaKey && !event.shiftKey && menuReady && !selection.pending) {
            const action = menuActions?.find(action => action.shortcut === 'F2');
            if (action && !action.disabled) { event.preventDefault(); if (!event.repeat) runMenuAction(action, focusedRowPoint() ?? { x: 0, y: 0 }); }
          }
          return;
        }
        // Shift reaches the menu only with Delete; other Shift chords keep their own meaning.
        if (!synthetic && menuReady && !selection.pending && !event.ctrlKey && !event.metaKey && (!event.shiftKey || event.key === 'Delete')) {
          const shortcut = event.altKey ? event.key === 'Enter' ? 'Alt+Enter' : null : event.shiftKey ? 'Shift+Delete' : event.key;
          const action = menuActions?.find(action => action.shortcut === shortcut);
          if (action) { event.preventDefault(); event.stopPropagation(); if (!event.repeat && !action.disabled) action.run(); return; }
        }
        if (event.altKey) return;
        if (!synthetic && transfer && !selection.pending && event.ctrlKey && event.shiftKey && !event.metaKey && ['c', 'v'].includes(event.key.toLowerCase())) {
          event.preventDefault(); event.stopPropagation();
          if (!event.repeat) { if (event.key.toLowerCase() === 'v') transfer('paste_legacy'); else nativeTransfer?.('absolute_path'); }
          return;
        }
        if (event.key === 'Escape' && selection.pending) { event.preventDefault(); event.stopPropagation(); selection.cancel(); return; }
        if (event.key === 'Escape' && cancelTransfer?.()) { event.preventDefault(); event.stopPropagation(); return; }
        if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'a') { event.preventDefault(); void selection.all(); return; }
        if (!synthetic && transfer && !selection.pending && event.ctrlKey && !event.metaKey && !event.shiftKey) {
          const action = { c: 'copy', x: 'move', v: 'paste' } as const;
          const key = event.key.toLowerCase();
          if (key === 'c' || key === 'x' || key === 'v') {
            event.preventDefault(); event.stopPropagation();
            if (!event.repeat) transfer(action[key]);
            return;
          }
        }
        if (!count) return;
        if (event.key === 'Enter') {
          if (!event.repeat && position.focusedId) { event.preventDefault(); activate(position.focusedId, focusedEntry(position.focusedId)); }
          return;
        }
        let next: number;
        const focusedIndex = selection.focusIndex();
        const page = Math.max(1, Math.floor((scroller.current?.clientHeight ?? ROW_HEIGHT) / ROW_HEIGHT));
        switch (event.key) {
          case 'Home': next = 0; break;
          case 'End': next = count - 1; break;
          case 'ArrowDown': next = focusedIndex + 1; break;
          case 'ArrowUp': next = focusedIndex - 1; break;
          case 'PageDown': next = focusedIndex + page; break;
          case 'PageUp': next = focusedIndex - page; break;
          case ' ': next = focusedIndex; break;
          default: return;
        }
        event.preventDefault(); scroll.interrupt();
        void selection.select(next, event, event.ctrlKey && !event.shiftKey && event.key !== ' ');
      }}>
      <div className="marquee-content" style={{ height: virtual.totalSize, position: 'relative' }}>
        {rows.map(row => {
          const entry = synthetic ? syntheticRow(row.index) : listing.state.viewPending ? undefined : listing.shownRow(row.index);
          const typeKey = entry ? iconKey(entry.kind, entry.name) : null;
          const type = entry ? typeLabel(entry.kind, entry.name, typeKey === null ? undefined : fileIcons.get(typeKey)?.typeName) : '';
          const modified = entry ? formatModifiedAt(entry.modifiedAtMs) : '';
          const size = entry ? formatSize(entry.sizeBytes) : '';
          // The mark is the row's description, not part of its name, so the row is still found by its name.
          const mark = entry ? compareMarks?.get(entry.id) : undefined;
          return <div role="option" id={`row-${pane}-${row.index}`} aria-selected={entry ? marquee.selected(row.index, entry.id) : false} aria-description={mark && compareMarkText(mark)}
            onContextMenu={event => {
              if (!menuActions) return;
              event.preventDefault(); event.stopPropagation();
              if (!entry || !menuReady || selection.pending) return;
              onPosition(current => ({ ...current, selected: current.selected.has(entry.id) ? current.selected : new Set([entry.id]),
                focusedId: entry.id, focusedIndex: row.index, anchorId: current.selected.has(entry.id) ? current.anchorId : entry.id }));
              const at = { x: event.clientX, y: event.clientY };
              if (event.shiftKey !== (contextMenu === 'windows') && onNativeMenu?.(at, entry.id)) return;
              setMenu(at);
            }}
            aria-posinset={row.index + 1} aria-setsize={count} className="file-row" key={row.key}
            data-entry-id={entry?.id} data-focused={entry?.id === position.focusedId} data-renaming={(entry && entry.id === renamingId) || undefined}
            draggable={!beginPointerDrag && !synthetic && Boolean(transfer) && !selection.pending && Boolean(entry && position.selected.has(entry.id))}
            onPointerDown={event => {
              if (event.button === 0 && !synthetic && transfer && !selection.pending && !composing() && entry) beginPointerDrag?.(event.nativeEvent, entry.id, () => {
                scroller.current?.focus({ preventScroll: true });
                onPosition(current => ({ ...current, selected: current.selected.has(entry.id) ? current.selected : new Set([entry.id]),
                  focusedId: entry.id, focusedIndex: row.index, anchorId: current.selected.has(entry.id) ? current.anchorId : entry.id }));
              });
            }}
            onDragStart={event => {
              if (composing() || selection.pending || !transfer) { event.preventDefault(); return; }
              const token = beginDrag?.();
              if (!token) { event.preventDefault(); return; }
              event.dataTransfer.effectAllowed = 'copyMove'; event.dataTransfer.setData(INTERNAL_TRANSFER, token);
            }} onDragEnd={endDrag}
            onClick={event => {
              if (!synthetic && (listing.state.viewPending || listing.state.refreshing)) {
                // A plain click over retained rows still selects that row;
                // range and toggle clicks need the fresh snapshot.
                if (entry && !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey) {
                  onPosition(current => ({ ...current, selected: new Set([entry.id]), focusedId: entry.id, focusedIndex: row.index, anchorId: entry.id }));
                }
                return;
              }
              scroller.current?.focus(); scroll.interrupt(); void selection.select(row.index, event);
            }}
            onDoubleClick={() => { if (entry) activate(entry.id, entry); }}
            style={{ height: row.size, transform: `translateY(${row.start}px)` }}>
            {entry && mark ? <span className="file-name" title={entry.name} data-compare={mark}>
              <span className="file-name__text"><EntryIcon kind={entry.kind} name={entry.name} /><EntryName kind={entry.kind} name={entry.name} /></span><CompareBadge kind={mark} />
            </span> : <span className="file-name" title={entry?.name}>
              {entry && <EntryIcon kind={entry.kind} name={entry.name} />}
              {entry ? <EntryName kind={entry.kind} name={entry.name} /> : (listing.state.viewPending ? t("정렬·필터 적용 중…", "Applying sort and filter…") : listing.state.status === 'error' ? t("항목을 불러오지 못했습니다", "Could not load this item") : t("불러오는 중…", "Loading…"))}
            </span>}
            <span className="kind" title={type}>{type}</span>
            <span className="size" title={entry?.sizeBytes === null ? t("폴더 또는 확인할 수 없는 크기", "Folder or unavailable size") : entry?.sizeBytes !== undefined ? `${entry.sizeBytes.toLocaleString(locale())} bytes` : undefined}>{size}</span>
            <span className="modified" title={modified === '—' ? t("수정한 날짜를 확인할 수 없습니다", "Date modified is unavailable") : modified ? t('{date} (PC 현지 시간)', '{date} (PC local time)', { date: modified }) : undefined}>{modified}</span>
          </div>;
        })}
        {rename && <RenameField key={rename.entry.id} {...rename} index={position.focusedIndex} returnFocus={() => scroller.current?.focus({ preventScroll: true })} />}
        {marquee.rectangle && <div className="file-marquee" aria-hidden="true" style={marquee.rectangle} />}
      </div>
    </div>
  </div>{menu && menuReady && menuActions && <FileContextMenu x={menu.x} y={menu.y} actions={menuActions} close={closeMenu} run={runMenuAction} />}
    {(selection.error || selection.pending) && <div className="selection-feedback" role={selection.error ? 'alert' : 'status'}>{selection.error ?? t("선택 중…", "Selecting…")}</div>}</>;
}
