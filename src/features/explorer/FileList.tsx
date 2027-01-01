import { t, useLanguage, locale } from '../../shared/i18n';
import { useCallback, useEffect, useImperativeHandle, useLayoutEffect, useRef, useState, type RefObject } from 'react';
import type { Entry } from '../../shared/contracts';
import { isRemotePath } from '../../shared/remote-path';
import { SETTLE_WAIT_MS, type ListingController } from './listing';
import type { ListPosition, PositionUpdate, TabView } from './navigation';
import { syntheticRow } from './synthetic';
import { formatModifiedAt, formatSize, permissionsText, typeLabel } from './metadata';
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
import { collects, heldLabel, holdKey, isPaste, leavesKeyboard, listKey, needsNoFocus, stepFrom, takesKeyboard, type HeldKey } from './list-keys';
import { ColumnHeading, useColumnWidths } from './ColumnHeading';
import { RenameField, type InlineRename } from './RenameField';
import type { ActivateOptions, KeptDropReason } from './use-pane-navigation';
import type { PasteTicket, useFileTransfer } from '../operations/use-file-transfer';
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

/** What was asked for and waits until the list can act. `name` is set for "Open". */
export type MenuWait = { readonly label: string; readonly name?: string; /** The numbers of the copies and cuts among what waits. */ readonly asks: readonly number[] };

/** Opens the menu of the folder itself, with nothing selected. */
export type OpenFolderMenu = (at: { readonly x: number; readonly y: number }) => void;

type Kept = { readonly id: string; readonly label: string; readonly name?: string; readonly ask?: number };
/** A paste also carries what it is about, a copy or cut its number. */
type Held = HeldKey & { readonly ticket?: PasteTicket; readonly ask?: number };
const isCollecting = (id: string | undefined) => id === 'copy' || id === 'cut';

const NO_MODIFIERS = { ctrlKey: false, shiftKey: false, metaKey: false } as const;

export function FileList({ pane, path, tabId, visible, synthetic, listing, composing, position, onPosition, scrollHandle, revealEntry, rename, folderMenuHandle, onActivate, transfer, transferBusy = false, waits, pasteWaits = false, nativeTransfer, onNativeMenu, beginPointerDrag, beginDrag, canDrop, endDrag, drop, onSelectionPending, menuActions, cancelTransfer, typeFilter, onBack, eraseFilter, onMenuWait, onMenuDropped, onMenuOpenChange, onLeaveFocused, view, sort, toggleFoldersFirst, compareMarks }: {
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
  /** Items are being collected, copied or moved; a transfer asked for now would be refused. */
  readonly transferBusy?: boolean;
  /** Keeps a copy, cut or paste that waits here from acting on anything else than it was pressed for. */
  readonly waits?: Pick<ReturnType<typeof useFileTransfer>, 'pasteTicket' | 'pasteStands' | 'pasteComes' | 'askCopy' | 'newestAsk' | 'superseded' | 'occupied' | 'finished' | 'runInTurn' | 'collectsLost' | 'waitGivenUp'>;
  /** A copy or cut in another pane waits for its list; a paste here comes after it. */
  readonly pasteWaits?: boolean;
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
  readonly onActivate: (entryId: string, options?: ActivateOptions) => Promise<boolean> | undefined;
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
  const [kept, setKept] = useState<Kept | null>(null);
  const latestKept = useRef(kept);
  const changeKept = (next: Kept | null) => { latestKept.current = next; setKept(next); };
  // Keys pressed while the list cannot act on them (it is being read, refreshed,
  // sorted or filtered, a selection is still collected, or an earlier key waits),
  // in the order they were pressed. They run one by one once it can.
  const [held, setHeld] = useState<readonly Held[]>([]);
  const latestHeld = useRef(held);
  latestHeld.current = held;
  const changeHeld = (keys: readonly Held[]) => { latestHeld.current = keys; setHeld(keys); };
  const lose = (waiting: readonly { readonly ask?: number }[]) => {
    const asks = waiting.flatMap(({ ask }) => ask ?? []);
    if (asks.length) waits?.collectsLost(asks);
  };
  const dropHeld = (reason?: KeptDropReason) => {
    const keys = latestHeld.current;
    if (!keys.length) return;
    changeHeld([]); lose(keys);
    if (reason && keys.some(key => heldLabel(key) !== null)) onMenuDropped?.(reason);
  };
  // Another selection, order or filter than the keys were pressed for. A paste is not about those.
  const dropForList = () => { if (!latestHeld.current.every(isPaste)) dropHeld('changed'); };
  // The folder was left or could not be read. The pane's own notices go with the folder, so this one is the app's.
  const giveUp = () => {
    const { current: before } = latestKept, keys = latestHeld.current;
    const label = before?.label ?? keys.map(heldLabel).find(value => value !== null);
    menuRun.current++; changeKept(null); changeHeld([]); lose(before ? [before, ...keys] : keys);
    if (label) waits?.waitGivenUp(label);
  };
  const viewKey = JSON.stringify(view ?? null);
  const pressedFor = useRef(viewKey);
  useEffect(() => {
    if (pressedFor.current === viewKey) return;
    pressedFor.current = viewKey;
    dropForList();
  }, [viewKey]);
  const waitLabel = held.map(heldLabel).find(label => label !== null);
  const waitAsks = [kept, ...held].flatMap(waiting => waiting?.ask ?? []);
  useEffect(() => {
    const wait = kept ? { label: kept.label, name: kept.name } : waitLabel ? { label: waitLabel } : null;
    onMenuWait?.(wait && { ...wait, asks: waitAsks });
  }, [kept, waitLabel, waitAsks.join()]);
  // The person went on elsewhere: an open dialog is not replaced, and the name field does not take what is typed into another field.
  const usedElsewhere = (id?: string) => document.querySelector('dialog[open]') !== null
    || (id === 'rename' && document.activeElement instanceof HTMLInputElement && !scroller.current?.contains(document.activeElement));
  const [queuedMenu, setQueuedMenu] = useState<{ readonly token: number; readonly id: string; readonly at: { x: number; y: number }; readonly focusedIndex: number | null; readonly unchanged: () => boolean } | null>(null);
  const runMenuAction = (action: FileMenuAction, at: { x: number; y: number }) => {
    // A paste is about no entry here, but may have to wait for a copy or cut as well.
    if (action.id === 'paste' && (listing.state.refreshing || pasteWaits)) { hold({ kind: 'action', id: 'paste' }); return; }
    if (!listing.state.refreshing) {
      // A new item replaces the report of an earlier one that was not run.
      onMenuDropped?.(null);
      action.run(at);
      return;
    }
    const token = ++menuRun.current;
    // Chosen instead of what waited before.
    lose(latestKept.current ? [latestKept.current] : []);
    const chosen = latestPosition.current;
    const onFolder = action.onFolder === true || chosen.selected.size === 0;
    const focusedId = onFolder ? null : chosen.focusedId;
    const unchanged = () => {
      const now = latestPosition.current;
      return token === menuRun.current && (action.onFolder === true || ((onFolder || now.focusedId === focusedId) && now.selected.size === chosen.selected.size
        && [...chosen.selected].every(id => now.selected.has(id))));
    };
    const drop = (reason: KeptDropReason) => {
      if (token !== menuRun.current) return;
      lose(latestKept.current ? [latestKept.current] : []); changeKept(null);
      // The keys pressed after it counted on it.
      dropHeld();
      onMenuDropped?.(reason);
    };
    changeKept({ id: action.id, label: action.label, name: action.opens && focusedId ? focusedEntry(focusedId)?.name : undefined,
      ask: isCollecting(action.id) ? waits?.askCopy() : undefined });
    void (async () => {
      const ready = await listing.settled(SETTLE_WAIT_MS);
      if (token !== menuRun.current) return;
      if (!ready) { if (listing.state.status === 'error') giveUp(); else drop('unsettled'); return; }
      let focusedIndex = latestPosition.current.focusedIndex;
      try {
        if (focusedId && unchanged()) {
          const index = await listing.locate(focusedId);
          if (index === null) { drop('changed'); return; }
          focusedIndex = index;
        }
        if (!onFolder && unchanged() && !await listing.listsAll(chosen.selected)) { drop('changed'); return; }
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
    const ask = latestKept.current?.ask;
    // A copy, cut or paste still runs, for example in another pane: this copy or cut comes after it.
    if (ask !== undefined && waits?.occupied()) return;
    setQueuedMenu(null);
    if (ask !== undefined && waits?.superseded(ask)) { menuRun.current++; changeKept(null); return; }
    const runnable = queuedMenu.unchanged() && (queuedMenu.focusedIndex === null || position.focusedIndex === queuedMenu.focusedIndex);
    menuRun.current++;
    const latest = findMenuAction(latestMenuActions.current, queuedMenu.id);
    const refused: KeptDropReason | null = !runnable || !latest || latest.disabled || listing.state.refreshing ? 'changed'
      : usedElsewhere(latest.id) ? 'elsewhere' : null;
    changeKept(null);
    if (refused || !latest) { lose([{ ask }]); dropHeld(); onMenuDropped?.(refused); return; }
    if (!leavesKeyboard(latest.id)) dropHeld('elsewhere');
    runAction(latest, queuedMenu.at, ask);
  }, [queuedMenu, waits?.finished]);
  // Leaving the folder or tab gives up what waits.
  const leave = useRef(() => {});
  leave.current = () => { giveUp(); onMenuWait?.(null); };
  useEffect(() => () => leave.current(), []);
  const initialized = useRef(position.focusedId !== null);
  // Raised when the focused row is about to change without a key; `focusing` is the run in which it has.
  const [focusRun, setFocusRun] = useState(0);
  const focusing = useRef(0);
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
  const selection = useSelection({ synthetic, listing, position, onPosition, count, reveal: virtual.scrollToIndex, onPending: onSelectionPending,
    onAbandoned: told => { if (told) dropHeld(); else dropForList(); } });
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
    // A key waiting for this row sees it focused in the next render.
    focusing.current = focusRun + 1; setFocusRun(focusing.current);
    // Focus the first row without selecting it, as File Explorer does: a selected
    // first row flashed on every project switch before the saved position applied.
    onPosition(current => ({ ...current, focusedId: firstEntry.id, anchorId: firstEntry.id }));
  }, [firstEntry, count, onPosition, position]);
  const openFolderMenu: OpenFolderMenu = at => {
    if (!menuActions || !menuReady || selection.pending) return;
    dropForList();
    onPosition(current => ({ ...current, selected: new Set(), focusedId: null, anchorId: null }));
    setMenu(at);
  };
  useImperativeHandle(folderMenuHandle, () => openFolderMenu);
  const focusedRowPoint = () => {
    const element = scroller.current?.querySelector('[data-focused="true"]') ?? scroller.current;
    const bounds = element?.getBoundingClientRect();
    return bounds ? { x: bounds.left + 16, y: bounds.top + 16 } : null;
  };
  // Entries asked for before the list was ready that may open a folder here once
  // Windows has been asked: what is pressed next is not for the folder left then.
  const [opening, setOpening] = useState(0);
  const activate = (id: string, entry?: Entry, inTurn = false) => {
    if (synthetic || composing() || selection.pending) return;
    const opened = onActivate(id, entry && { name: entry.name, kind: entry.kind, locked: entry.remote?.locked });
    if (!opened || (settled && !inTurn) || (entry?.kind === 'file' && !/\.lnk$/i.test(entry.name))) return;
    setOpening(count => count + 1);
    void opened.then(success => {
      if (!success) dropHeld('unopened');
      setOpening(count => count - 1);
    });
  };
  const renamingId = rename?.entry.id;
  useLayoutEffect(() => { if (renamingId !== undefined) virtual.scrollToIndex(position.focusedIndex); }, [renamingId]);
  const focusedEntry = (id: string) => {
    const entry = current ? listing.cache.row(position.focusedIndex) : undefined;
    return entry?.id === id ? entry : undefined;
  };
  // Leaving the folder or tab drops a search still running.
  useEffect(() => () => { jump.current.token++; }, []);
  // A search for typed letters is under way: what is pressed next is for the row it goes to.
  const [searching, setSearching] = useState(false);
  const jumpTo = (key: string, at = performance.now()) => {
    const typed = typeJump(jump.current.buffer, key, at);
    const token = jump.current.token + 1;
    jump.current = { buffer: typed.buffer, token };
    if (!count || !settled) { setSearching(false); return; }
    setSearching(true);
    void listing.findPrefix(typed.prefix, typed.fromFocus ? selection.jumpOrigin() : null).then(found => {
      if (!found || token !== jump.current.token) return;
      scroll.interrupt();
      void selection.select(found.index, NO_MODIFIERS);
    }, () => { if (token === jump.current.token) dropForList(); /* A changed or busy listing: the next character searches again. */ })
      .finally(() => { if (token === jump.current.token) setSearching(false); });
  };

  // The rows are the folder's current ones, in the current sort and filter.
  const settled = !synthetic && current && !listing.state.viewPending && !listing.state.refreshing && ['complete', 'capped'].includes(listing.state.status);
  // They are on their way; after an error nothing is.
  const settling = !synthetic && !settled && listing.state.status !== 'error';
  // The rows read so far can be walked and opened while the rest of the folder is read.
  const partly = settling && current && count > 0 && !listing.state.viewPending && !listing.state.refreshing;
  const pageRows = () => Math.max(1, Math.floor((scroller.current?.clientHeight ?? ROW_HEIGHT) / ROW_HEIGHT));
  const hold = (key: HeldKey) => {
    const before = latestHeld.current, last = before.at(-1), first = latestKept.current;
    const ticket = () => waits?.pasteTicket(isCollecting(first?.id) || before.some(collects), path);
    // The same shortcut again, while the first press still waits. It counts once, but from now on:
    // something may have been copied elsewhere in between.
    const renewed = (ask: number | undefined) => ask !== undefined && ask !== waits?.newestAsk() ? waits?.askCopy() : ask;
    if (first && !last && key.kind === 'action' && key.id === first.id) { changeKept({ ...first, ask: renewed(first.ask) }); return; }
    if (holdKey(before, key, position.selected.size > 0 || selection.pending) === before) {
      if (last && isPaste(key) && isPaste(last)) changeHeld([...before.slice(0, -1), { ...last, ticket: ticket() }]);
      else if (last?.kind === 'action' && key.kind === 'action' && last.id === key.id && collects(key)) changeHeld([...before.slice(0, -1), { ...last, ask: renewed(last.ask) }]);
      return;
    }
    changeHeld([...before, isPaste(key) ? { ...key, ticket: ticket() } : collects(key) ? { ...key, ask: waits?.askCopy() } : key]);
  };
  // A key's own work, on settled rows with the focused index at the focused row.
  const runAction = (action: FileMenuAction, at: { x: number; y: number }, ask: number | undefined, ticket?: PasteTicket) => {
    if (waits) waits.runInTurn(ask, () => action.run(at), ticket); else action.run(at);
  };
  const runHeld = (key: Held) => {
    const at = focusedRowPoint() ?? { x: 0, y: 0 };
    switch (key.kind) {
      case 'move': scroll.interrupt(); void selection.select(stepFrom(key.key, position.focusedIndex, count, pageRows()), key.modifiers, key.modifiers.ctrlKey && !key.modifiers.shiftKey && key.key !== ' '); break;
      case 'jump': scroll.interrupt(); jumpTo(key.key, key.at); break;
      case 'select-all': void selection.all(); break;
      case 'open': if (position.focusedId) activate(position.focusedId, focusedEntry(position.focusedId), true); break;
      case 'menu': if (!(key.native && onNativeMenu?.(at))) setMenu(at); break;
      case 'paste-legacy': waits?.runInTurn(undefined, () => transfer?.('paste_legacy'), key.ticket); break;
      case 'action': { const action = findMenuAction(menuActions, key.id); if (action) runAction(action, at, key.ask, key.ticket); }
    }
  };
  // The focused row was looked up in these rows: after a swap the focused index
  // can still point at a neighbour.
  const focusPlaced = useRef('');
  const focusKey = `${listing.requestId ?? ''}/${listing.state.revision}/${position.focusedId ?? ''}`;
  const canAct = settled && visible && !selection.pending && !searching && !opening && !transferBusy && kept === null;
  // The folder could not be read, or this pane is no longer shown.
  const pointless = !visible || (!settled && !settling);
  // The copy or cut the next paste is about is still to come, in the other pane.
  const pasteBlocked = held[0]?.ticket !== undefined && waits?.pasteComes(held[0].ticket) === true;
  useEffect(() => {
    if (pointless) { if (held.length) giveUp(); return; }
    if (focusRun < focusing.current) return;
    const [key, ...rest] = held;
    if (!key || !canAct || pasteBlocked || waits?.occupied()) return;
    if (composing() || usedElsewhere(key.kind === 'action' ? key.id : undefined)) { dropHeld('elsewhere'); return; }
    if (key.ticket && !waits?.pasteStands(key.ticket)) { dropHeld('uncopied'); return; }
    // As on a list that can act, only the copy or cut pressed last is left.
    if (key.ask !== undefined && waits?.superseded(key.ask)) { changeHeld(rest); return; }
    // It does not fit the selection, as F2 with several entries selected: it does nothing, and the next one runs.
    const action = key.kind === 'action' ? findMenuAction(menuActions, key.id) : undefined;
    if (key.kind === 'action' && (!action || action.disabled)) { lose([key]); changeHeld(rest); return; }
    const { focusedId } = position;
    if (focusedId && !needsNoFocus(key) && listing.cache.row(position.focusedIndex)?.id !== focusedId && focusPlaced.current !== focusKey) {
      let active = true;
      void (async () => {
        const index = await listing.locate(focusedId);
        if (index !== null) await listing.entryAt(index);
        if (!active) return;
        // Its row is gone, and with it what the keys were about.
        if (index === null) { dropHeld('changed'); return; }
        focusPlaced.current = focusKey;
        onPosition(current => current.focusedId === focusedId ? { ...current, focusedIndex: index } : current);
        setFocusRun(value => value + 1);
      })().catch(() => { if (active) dropHeld('changed'); });
      return () => { active = false; };
    }
    changeHeld(rest);
    if (takesKeyboard(key)) dropHeld('elsewhere');
    runHeld(key);
  }, [held, canAct, pasteBlocked, pointless, focusRun, waits?.finished]);
  const waitsForRows = held.length > 0 && settling;
  useEffect(() => {
    if (!waitsForRows) return;
    let active = true;
    void listing.settled(SETTLE_WAIT_MS).then(ready => { if (active && !ready && listing.state.status !== 'error') dropHeld('unsettled'); });
    return () => { active = false; };
  }, [waitsForRows]);

  return <><div className="listing-table" style={columns.style}>
    <ColumnHeading widths={columns.widths} change={columns.change} view={view} sort={key => sort?.(key)} disabled={!sort} toggleFoldersFirst={toggleFoldersFirst} permissions={isRemotePath(path)} />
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
        if (event.key === 'Escape' && (held.length || kept)) {
          event.preventDefault(); event.stopPropagation();
          menuRun.current++; changeKept(null); changeHeld([]);
          if (selection.pending) selection.cancel();
          return;
        }
        if (marquee.active) { event.preventDefault(); event.stopPropagation(); return; }
        if (event.key === 'Backspace' && !event.ctrlKey && !event.altKey && !event.metaKey && !event.shiftKey && visible
          && event.target === event.currentTarget && !document.querySelector('dialog[open]')) {
          event.preventDefault(); event.stopPropagation();
          if (event.repeat) return;
          if (eraseFilter?.()) dropForList(); else onBack?.();
          return;
        }
        if (visible && event.target === event.currentTarget && !document.querySelector('dialog[open]') && filterTypingKey(event)) {
          if (typing === 'jump' && !synthetic) {
            event.preventDefault(); event.stopPropagation();
            if (settling || held.length || kept || opening) hold({ kind: 'jump', key: event.key, at: performance.now() });
            else { scroll.interrupt(); jumpTo(event.key); }
            return;
          }
          // Redirect one printable key, including when the current filter has no
          // results. The original key's default insertion must not run twice.
          if (typeFilter?.(event.key)) {
            event.preventDefault(); event.stopPropagation(); dropForList(); selection.cancel(); scroll.interrupt(); return;
          }
        }
        // Before the refresh guard: the browser would otherwise send its own
        // contextmenu event, which opens the empty-area menu and clears the selection.
        if (!event.altKey && (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10'))) {
          if (menuActions && (held.length || selection.pending || searching || opening || (settling && !menuReady))) {
            event.preventDefault();
            if (!event.repeat) hold({ kind: 'menu', native: event.key === 'F10' && event.ctrlKey });
          } else if (menuActions && menuReady) {
            event.preventDefault();
            const at = focusedRowPoint();
            if (at && !(event.ctrlKey && event.shiftKey && event.key === 'F10' && onNativeMenu?.(at))) setMenu(at);
          }
          return;
        }
        const key = synthetic ? null : listKey(event, isRemotePath(path));
        // A movement or Ctrl+A takes the place of a selection still being collected; other keys wait for it.
        const direct = key?.kind === 'move' || key?.kind === 'open';
        if (key && ((settling && !(partly && direct)) || held.length || kept || searching || opening || (pasteWaits && isPaste(key)) || (selection.pending && key.kind !== 'move' && key.kind !== 'select-all'))) {
          // Also keeps the browser's own End and Page scrolling off rows about to be replaced.
          event.preventDefault();
          if (event.repeat) return;
          // Over retained rows an entry can be bound to the request at once.
          if (!held.length && !kept && !selection.pending && (listing.state.refreshing || listing.state.viewPending)) {
            if (key.kind === 'open') { if (position.focusedId) activate(position.focusedId, focusedEntry(position.focusedId)); return; }
            const action = key.kind === 'action' && !opening ? findMenuAction(menuActions, key.id) : undefined;
            if (action && !action.disabled) { runMenuAction(action, focusedRowPoint() ?? { x: 0, y: 0 }); return; }
          }
          hold(key);
          return;
        }
        if (!synthetic && (listing.state.viewPending || listing.state.refreshing)) return;
        // Shift reaches the menu only with Delete; other Shift chords keep their own meaning.
        if (!synthetic && menuReady && !selection.pending && !event.ctrlKey && !event.metaKey && (!event.shiftKey || event.key === 'Delete')) {
          const shortcut = event.altKey ? event.key === 'Enter' ? 'Alt+Enter' : null : event.shiftKey ? 'Shift+Delete' : event.key;
          const action = key?.kind === 'action' && key.id === 'delete' ? findMenuAction(menuActions, key.id) : menuActions?.find(action => action.shortcut === shortcut);
          if (action) { event.preventDefault(); event.stopPropagation(); if (!event.repeat && !action.disabled) action.run(); return; }
        }
        if (event.altKey) return;
        if (!synthetic && (transfer || nativeTransfer) && !selection.pending && event.ctrlKey && event.shiftKey && !event.metaKey && ['c', 'v'].includes(event.key.toLowerCase())) {
          event.preventDefault(); event.stopPropagation();
          if (!event.repeat) { if (event.key.toLowerCase() === 'v') transfer?.('paste_legacy'); else nativeTransfer?.('absolute_path'); }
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
        const move = listKey(event);
        if (move?.kind !== 'move') return;
        const next = stepFrom(move.key, selection.focusIndex(), count, pageRows());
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
              dropForList();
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
              dropForList();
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
            {entry?.remote ? <span className="kind permissions" title={`${permissionsText(entry.remote.mode)} (${entry.remote.mode.toString(8).padStart(3, '0')})`}>{permissionsText(entry.remote.mode)}</span>
              : <span className="kind" title={type}>{type}</span>}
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
