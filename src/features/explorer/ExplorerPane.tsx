import { t, useLanguage, locale } from '../../shared/i18n';
import { Fragment, useCallback, useEffect, useLayoutEffect, useImperativeHandle, useRef, useState, useSyncExternalStore, type MouseEvent, type Ref } from 'react';
import { desktop, listExtensionItems, listStaticVerbs, openFolderIn, openItemsIn, runStaticVerb } from '../../shared/ipc';
import { flushSync } from 'react-dom';
import { faultMessage, folderLaunchFaultMessage, itemsLaunchFaultMessage, launchFaultMessage, remoteLaunchFaultMessage, serverNameFaultMessage, terminalFaultMessage, toFaultCode, type FaultCode } from '../../shared/fault';
import { FileList, type MenuWait, type OpenFolderMenu } from './FileList';
import { ListingFeedback, listingStatus } from './ListingFeedback';
import { HOME, homeLabel } from '../places/places';
import { PlacesList } from '../places/PlacesList';
import { currentLocation, emptyPosition, entryIdForName, folderName, moveTab, rememberPosition, updateTab, type ListPosition, type PaneState, type PositionUpdate } from './navigation';
import type { PaneShortcut } from './shortcuts';
import { TabBar } from './TabBar';
import { NameFilter, type NameFilterHandle } from './NameFilter';
import { AddressBar } from './AddressBar';
import { FavoriteButtons } from '../favorites/FavoriteButtons';
import { BackIcon, CloseIcon, ForwardIcon, RefreshIcon, UpIcon } from '../../shared/icons';
import { usePaneNavigation } from './use-pane-navigation';
import { PaneFileActions } from '../operations/PaneFileActions';
import { createsEntry, type FileActionDraft, type FileActionKind } from '../../shared/operations';
import { relativePathsCopied, type FileTransfer } from '../operations/use-file-transfer';
import { operationError, prepareShellMenu } from '../operations/operation-client';
import { changesExtension, validRenameName } from '../operations/rename-name';
import type { RenameEntry, RenameRefusal } from './RenameField';
import { SETTLE_WAIT_MS } from './listing';
import { navigationTiming } from './navigation-timing';
import { readPreference, usePreference } from '../../shared/preferences';
import { watchablePath, type WatchPane, type WatchTarget } from './watch-refresh';
import { FileContextMenu, type FileMenuAction } from './FileContextMenu';
import { buildPaneMenu, cachedStaticVerbs, forgetStaticVerbs, rememberStaticVerbs, staticVerbKey, type MorePrograms, type NativeMenuAction, type PaneMenuEntry } from './pane-menu';
import { EXTENSION_PROGRAM, TYPE_COMMANDS, knownMenuPrograms, programEnabled, refreshMenuPrograms, useMenuPrograms } from './menu-programs';
import { MAX_ITEMS_AT_ONCE, type ChosenExtensionItem, type FolderProgram, type Identity, type ItemProgram, type ProgramItems, type StaticVerb } from '../../shared/contracts';
import { sortByColumn } from './column-sort';
import { CompareStrip, type PaneCompare } from '../compare/CompareStrip';
import type { CompareSource } from '../compare/compare-runner';
import { MAX_COMPARE_ENTRIES } from '../compare/compare-diff';
import type { TreeTarget } from '../tree/tree-targets';
import { openServerTerminal } from '../../shared/remote-ipc';
import type { ServerItems } from '../../shared/remote-files-ipc';
import { RemoteBanner } from '../remote/RemoteBanner';
import { EditStrip } from '../remote/EditStrip';
import { serverStatus, useServerTab } from '../remote/use-server-tab';
import { relativeServerPaths, serverPaths } from '../remote/server-paths';
import { kindShown, serverItems } from '../remote/transfer-plan';
import type { PaneItems, ServerAction } from '../remote/use-server-transfers';
import { isRemotePath } from '../../shared/remote-path';

// How long a pane's status notice stays before it goes away by itself.
const STATUS_NOTICE_MS = 6000;
// A request for extension items the pane's helper process was too busy for is made again.
const EXTENSION_ATTEMPTS = 4;
const EXTENSION_RETRY_MS = 100;

/** A pane's folder and what was selected in it. */
export type SelectionMark = { readonly tabId: string; readonly path: string; readonly selected: ReadonlySet<string>; readonly focusedId: string | null };
export type PaneHandle = {
  readonly initializeRoot?: (root: string) => void;
  readonly selectTab?: (id: string) => void;
  readonly openFolder?: (path: string) => void;
  /** Opens `path` and leaves the keyboard focus where it is. */
  readonly showFolder?: (path: string) => void;
  readonly focusList?: () => void;
  /** Opens `path` and selects this entry in it, or nothing when nobody knows which one it is, with the keyboard focus in the list. */
  readonly reveal?: (path: string, entryId: string | null) => void;
  /** What is selected in the shown folder now, for `selectCreated`; null when the pane shows no folder. */
  readonly selectionMark?: () => SelectionMark | null;
  /**
   * Reads the folder of `mark` again and selects its entries `names`, unless the pane has left it or something else was selected since.
   * With `renamed` they replace the marked entries, which may be gone from the list already.
   */
  readonly selectCreated?: (mark: SelectionMark, names: readonly string[], renamed?: boolean) => void;
  /** The shown folder for "compare two panes"; null when the pane shows no folder listing. */
  readonly compareSource?: () => CompareSource | null;
  readonly protectTab?: () => void;
  readonly transferTarget?: () => string | null;
  /** The folder the shown tab is at; empty at "This PC". */
  readonly folder?: () => string;
  readonly watchTarget?: () => WatchTarget | null;
  readonly watched?: () => boolean;
  readonly watchStatus?: (key: string, unavailable: boolean, dirty?: boolean) => void;
  readonly refreshFiles?: WatchPane['refreshFiles'];
  readonly snapshot: () => PaneState;
  readonly restore: (state: PaneState) => void;
  /** Reads ahead the folder `state` shows while the pane keeps its rows; settles when the saved rows can be drawn. */
  readonly prepare?: (state: PaneState) => Promise<void>;
  /** Undoes `prepare` when the switch does not happen. */
  readonly abandon?: () => void;
  readonly focusAddress: () => void;
  readonly cancelLoading: () => boolean;
  readonly shortcut: (shortcut: PaneShortcut) => boolean;
};

export function ExplorerPane({ pane, initialPath, projectRoot, projectName, homeRoot = false, active = false, visible, ref, activate, restored, onWorkspaceChange, fileActionsAvailable = false, serverActionsAvailable = false, beside, onFileAction, onRename, transfer, onShellMenuPending, onListingComplete, onReload, onWatchRead, compare, onTreeTarget }: {
  /** Set while a folder tree is shown: takes the folder this pane shows, and each new listing of it. */
  readonly onTreeTarget?: (pane: number, target: TreeTarget) => void;
  /** Set while this pane is one of the two being compared. */
  readonly compare?: PaneCompare;
  readonly onShellMenuPending?: (at: { x: number; y: number } | null) => void;
  /** The user reloaded this pane (F5 or its refresh button, menu item or retry). */
  readonly onReload?: (pane: number) => void;
  /** The pane started a watch-style read itself and gives its answer to the watch binding. */
  readonly onWatchRead?: (pane: number, result: ReturnType<NonNullable<WatchPane['refreshFiles']>>) => void;
  readonly onListingComplete?: () => void;
  readonly transfer?: FileTransfer;
  readonly fileActionsAvailable?: boolean;
  readonly serverActionsAvailable?: boolean;
  /** The folder of this PC that the pane beside shows. */
  readonly beside?: () => string | null;
  readonly onFileAction?: (question: FileActionDraft | ServerAction) => void;
  /** Renames the entry of `draft` at once; false when its acceptance could not be confirmed. */
  readonly onRename?: (draft: FileActionDraft, name: string) => Promise<boolean>;
  readonly restored?: PaneState;
  readonly onWorkspaceChange?: () => void;
  readonly pane: number;
  readonly initialPath: string | undefined;
  readonly projectRoot?: string;
  /** The project's root is "This PC": every address is drawn from the project's name. */
  readonly homeRoot?: boolean;
  /** The project's name, shown as the root of addresses inside the project. */
  readonly projectName?: string;
  /** The pane that keyboard commands go to; it is drawn with the accent color. */
  readonly active?: boolean;
  readonly visible: boolean;
  readonly ref: Ref<PaneHandle>;
  readonly activate: () => void;
}) {
  useLanguage();
  const nav = usePaneNavigation(pane, initialPath, visible, restored, projectRoot, homeRoot);
  useEffect(() => { onWorkspaceChange?.(); }, [nav.state, onWorkspaceChange]);
  const { tab, location, listing } = nav;
  // The tab shows "This PC": drives and other places, not a folder.
  const atHome = desktop && tab.source === 'real' && location.path === HOME;
  const listingComplete = tab.source === 'real' && ['complete', 'capped'].includes(listing.state.status);
  useEffect(() => { if (listingComplete) onListingComplete?.(); }, [listingComplete, onListingComplete]);
  const diagnostics = usePreference('diagnostics');
  const navigationMs = useSyncExternalStore(navigationTiming.subscribe, () => navigationTiming.last(pane));
  const diagnosticsText = t('이동 {nav}ms · 첫 배치 {batch}ms · 조회 {starts}회', 'Navigate {nav}ms · First batch {batch}ms · Reads {starts}', {
    nav: navigationMs === null ? '–' : navigationMs.toFixed(1), batch: listing.state.firstBatchMs === undefined ? '–' : listing.state.firstBatchMs.toFixed(1), starts: listing.starts });
  const watchKey = JSON.stringify([nav.generation, tab.id, location.path]);
  const [unavailableWatch, setUnavailableWatch] = useState<string | null>(null);
  const [changedWatch, setChangedWatch] = useState<string | null>(null);
  const watchReport = useRef<{ key: string; unavailable: boolean } | null>(null);
  const [composing, setComposing] = useState(false);
  const [selectionPending, setSelectionPending] = useState(false);
  const [tabNotice, setTabNotice] = useState<readonly [string, string] | null>(null);
  const [menuWait, setMenuWait] = useState<MenuWait | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const menuPrograms = usePreference('menuPrograms');
  const { programs: installed, commands } = useMenuPrograms();
  // What the "more programs" submenu of the open menu holds, and the end of the request for it.
  const [more, setMore] = useState<{ readonly target: string; readonly found: Exclude<MorePrograms, 'waiting'> } | null>(null);
  const moreFetch = useRef<Promise<void>>(Promise.resolve());
  const prebuildShellMenu = usePreference('shellMenuPrebuild');
  const [verbError, setVerbError] = useState<FaultCode | null>(null);
  const [folderError, setFolderError] = useState<FaultCode | null>(null);
  const [itemsError, setItemsError] = useState<{ readonly code: FaultCode; readonly program: ItemProgram } | null>(null);
  const [terminalError, setTerminalError] = useState<{ readonly code: FaultCode; readonly path: string } | null>(null);
  // The back and forward buttons' history menu, and the button that opened it.
  const [historyMenu, setHistoryMenu] = useState<{ x: number; y: number } | null>(null);
  const historyOpener = useRef<HTMLButtonElement | null>(null);
  const closeHistory = useCallback(() => { setHistoryMenu(null); historyOpener.current?.focus({ preventScroll: true }); }, []);
  useEffect(() => { setTabNotice(null); setHistoryMenu(null); }, [tab.id, nav.generation]);
  useEffect(() => { setVerbError(null); setFolderError(null); setItemsError(null); setTerminalError(null); }, [tab.id, nav.generation, location.path]);
  useEffect(() => {
    if (!tabNotice) return;
    const timer = setTimeout(() => setTabNotice(null), STATUS_NOTICE_MS);
    return () => clearTimeout(timer);
  }, [tabNotice]);
  const selectionPendingRef = useRef(false);
  const pendingRefresh = useRef<string | null>(null);
  const changeSelectionPending = useCallback((pending: boolean) => {
    selectionPendingRef.current = pending;
    setSelectionPending(pending);
  }, []);
  const incrementalWatch = usePreference('incrementalWatch');
  // Before the listing effects start a read, so the next listing already records the folder's changes.
  useLayoutEffect(() => { nav.listing.setTrackChanges(incrementalWatch); }, [nav.listing, incrementalWatch]);
  const reportWatch = (key: string, unavailable: boolean, dirty = false) => {
    if (key !== watchKey) return;
    watchReport.current = { key, unavailable };
    setUnavailableWatch(unavailable ? key : null);
    setChangedWatch(dirty && !unavailable ? key : null);
  };
  // A watch change: item by item when the setting is on, else a full read. The answer goes to the watch
  // binding (`refreshFiles` returns it, `onWatchRead` takes it), which tries again later when the listing was busy.
  // Nothing tells later that a folder on a server has changed, and what has changed while it was read may be
  // missing: it is read once more then.
  const readOnceMore = useRef<string | null>(null);
  const watchRead = (): ReturnType<NonNullable<WatchPane['refreshFiles']>> => {
    if (server) { if (!nav.reload() && !listing.hasJustBegun) readOnceMore.current = watchKey; return; }
    if (!incrementalWatch) { nav.reload(); return; }
    return nav.sync() || undefined;
  };
  useEffect(() => {
    if (readOnceMore.current === null || listing.state.refreshing) return;
    const key = readOnceMore.current;
    readOnceMore.current = null;
    if (key === watchKey && visible) refreshFiles();
  });
  const refreshFiles = () => {
    if (selectionPendingRef.current) { pendingRefresh.current = watchKey; return; }
    return watchRead();
  };
  useEffect(() => {
    if (pendingRefresh.current !== watchKey || !visible) { pendingRefresh.current = null; return; }
    if (selectionPending) return;
    // Automatic revalidation must not cancel a keyboard selection's page read.
    // Resume after its position update commits, and never on a different folder.
    pendingRefresh.current = null;
    // The binding did not start this read; it takes the answer so a busy one is retried.
    onWatchRead?.(pane, watchRead());
  }, [selectionPending, watchKey, visible]);
  // A reload the user asked for reads the folder now; a watch read still waiting for it is dropped.
  // "This PC" has no listing: its list reads the drives again when this changes.
  const [placesRefresh, setPlacesRefresh] = useState(0);
  const [placesCount, setPlacesCount] = useState(0);
  const reload = () => {
    if (atHome) { setPlacesRefresh(value => value + 1); return; }
    if (!nav.reload(true)) return;
    pendingRefresh.current = null;
    onReload?.(pane);
  };
  const composition = useRef(false);
  const address = useRef<HTMLInputElement>(null);
  const nameFilter = useRef<NameFilterHandle>(null);
  const folderMenu = useRef<OpenFolderMenu | null>(null);
  // The filter belongs to the shown tab; apply text still on its way before that tab is remembered as closed.
  const closeTab = (id: string) => { if (id === tab.id) nameFilter.current?.flushFilter(); nav.close(id); };
  const content = useRef<HTMLDivElement>(null);
  const [tabFocusRequest, setTabFocusRequest] = useState(0);
  const fulfilledFocusRequest = useRef(0);
  useLayoutEffect(() => {
    if (!visible || tabFocusRequest === fulfilledFocusRequest.current) return;
    fulfilledFocusRequest.current = tabFocusRequest;
    address.current?.focus(); address.current?.select();
  }, [visible, tabFocusRequest]);
  // A request to put the keyboard focus in the list, kept until the list of the folder it was made for is drawn.
  const [listFocusRequest, setListFocusRequest] = useState(0);
  const fulfilledListFocus = useRef(0);
  const focusList = () => content.current?.querySelector<HTMLElement>('[role="listbox"]')?.focus({ preventScroll: true });
  useLayoutEffect(() => {
    if (!visible || listFocusRequest === fulfilledListFocus.current) return;
    fulfilledListFocus.current = listFocusRequest;
    focusList();
  }, [visible, listFocusRequest, tab.id, location.path]);
  // Each folder, tab and project draws a new list. When the list that is replaced held the keyboard
  // focus, the new one takes it, so arrow keys, Enter and Backspace keep working without a click.
  // So does the list when the banner about a server goes away with the focus.
  const listLeftFocused = useRef(false);
  useLayoutEffect(() => {
    if (!listLeftFocused.current) return;
    listLeftFocused.current = false;
    if (visible && (!document.activeElement || document.activeElement === document.body)) focusList();
  });
  // Changes the shown folder's selection, focus and scroll place; a change made for a folder or tab already left is dropped.
  const changePosition = (change: PositionUpdate) => nav.setState(state => {
    if (!visible || state.activeId !== tab.id) return state;
    const target = state.tabs.find(value => value.id === tab.id);
    if (!target || currentLocation(target).path !== location.path) return state;
    const previous = currentLocation(target).position;
    const next = change(previous);
    return next === previous ? state : updateTab(state, rememberPosition(target, next));
  });
  // Compare two panes: tell the comparison whenever what this pane lists may have changed.
  const listingShown = listing.path === location.path && listing.tabId === tab.id;
  const notStored = () => setTabNotice(["접속했습니다. 입력한 비밀번호를 저장하지 못해 다음에 다시 묻습니다.", "Connected. The password could not be stored, so you will be asked again."]);
  const server = useServerTab(tab.source === 'real' ? location.path : HOME, listingShown ? listing.state : null, nav.reload, notStored);
  const compareReady = listingShown && !listing.state.viewPending && !listing.state.refreshing && ['complete', 'capped'].includes(listing.state.status);
  const compareFolder = JSON.stringify([tab.id, location.path, tab.view.filter]);
  const compareKey = JSON.stringify([listing.requestId ?? null, listing.state.revision, compareFolder]);
  const compared = compare !== undefined;
  const compareChanged = compare?.changed;
  const compareError = listingShown && listing.state.status === 'error';
  const compareCut = listingShown && listing.state.status === 'capped';
  const compareTooMany = compareCut || (listingShown && listing.state.total > MAX_COMPARE_ENTRIES);
  useEffect(() => { if (compared) compareChanged?.(); }, [compared, compareChanged, compareKey, compareReady, compareError, compareTooMany, visible, tab.source]);
  const treePath = tab.source === 'real' && location.path ? location.path : null;
  const treeListed = treePath && compareReady ? `${listing.requestId}/${listing.syncs}` : null;
  useEffect(() => { onTreeTarget?.(pane, { path: treePath, listed: treeListed }); }, [onTreeTarget, pane, treePath, treeListed]);
  // A narrow pane shortens this with an ellipsis; its tooltip keeps the whole text.
  const selectionText = t('{count}개 선택', '{count} selected', { count: location.position.selected.size.toLocaleString(locale()) });
  const itemCount = t('{count}개', '{count} items', { count: (tab.source === 'synthetic' ? 100_000 : atHome ? placesCount : listing.state.total).toLocaleString(locale()) });
  const selectDiffering = () => {
    if (compare?.status !== 'ready') return;
    const selected = new Set(compare.marks.keys());
    changePosition(current => ({ ...current, selected }));
    focusList();
  };
  useEffect(() => {
    const reset = () => { composition.current = false; setComposing(false); };
    window.addEventListener('blur', reset);
    return () => window.removeEventListener('blur', reset);
  }, []);
  const focusAddress = () => { address.current?.focus(); address.current?.select(); };
  const cancelLoading = () => {
    if (tab.source !== 'real' || listing.state.status !== 'loading') return false;
    listing.cancel(); return true;
  };
  const showFolder = (path: string): boolean => {
    if (tab.source === 'synthetic') {
      if (nav.state.tabs.length >= 32) { setTabNotice(["탭이 32개입니다. 실제 폴더 탭에서 열거나 탭을 닫으세요.", "There are 32 tabs. Open this folder in an existing folder tab or close a tab."]); return false; }
      nav.add(path);
    } else nav.navigate(path);
    return true;
  };
  // The entry whose name is edited in the list, and why the last name was not applied once the field was gone.
  const renameSetting = usePreference('rename');
  const [renaming, setRenaming] = useState<{ readonly entry: RenameEntry; readonly tabId: string; readonly path: string } | null>(null);
  const [renameRefusal, setRenameRefusal] = useState<RenameRefusal | null>(null);
  const renamedEntry = renaming && renaming.tabId === tab.id && renaming.path === location.path ? renaming.entry : null;
  // Those whose name was sent: such an entry leaves the list because it was renamed.
  const applyingRenames = useRef(new Set<NonNullable<typeof renaming>>());
  const applyRename = async (target: NonNullable<typeof renaming>, name: string): Promise<RenameRefusal | null> => {
    applyingRenames.current.add(target);
    try { return await sendRename(target, name); } finally { applyingRenames.current.delete(target); }
  };
  const sendRename = async (target: NonNullable<typeof renaming>, name: string): Promise<RenameRefusal | null> => {
    const { entry, tabId, path } = target;
    if (isRemotePath(path)) {
      try {
        const tell = await transfer?.servers.rename({ folder: path, old: entry.name, pane }, name);
        // The field is closed first, so that one read of the folder is enough to select the entry too.
        // By now it can belong to another entry.
        flushSync(() => setRenaming(now => now === target ? null : now));
        tell?.();
        return null;
      } catch (error) { const code = toFaultCode(error); return () => serverNameFaultMessage(code); }
    }
    if (!validRenameName(name)) return () => t("Windows에서 사용할 수 있는 파일명을 입력하세요. 금지 문자·예약 이름·끝의 점이나 공백은 사용할 수 없습니다.", "Enter a valid Windows filename. Forbidden characters, reserved names, and trailing dots or spaces are not allowed.");
    try {
      if (!await listing.settled(SETTLE_WAIT_MS)) return () => t("새로 고침이 끝나지 않아 이름을 바꾸지 않았습니다. 잠시 후 다시 시도하세요.", "The refresh did not finish, so the name was not changed. Try again shortly.");
      const draft: FileActionDraft = { kind: 'rename', root: path, selection: { identity: listing.operationIdentity(tabId, path), entryIds: [entry.id] }, renameEntry: { name: entry.name, kind: entry.kind } };
      if (changesExtension(entry.name, name, entry.kind === 'folder')) {
        // The question needs a dialog; one that was opened meanwhile keeps its place.
        if (document.querySelector('dialog[open]')) return () => t("다른 창이 열려 있어 이름을 바꾸지 않았습니다. 창을 닫고 다시 시도하세요.", "Another dialog is open, so the name was not changed. Close it and try again.");
        onFileAction?.({ ...draft, renameTo: name }); return null;
      }
      if (!await onRename?.(draft, name)) setRenameRefusal(() => () => t("작업 접수 상태를 확인하지 못했습니다. 상단 파일 작업 버튼을 확인하세요. 자동으로 다시 실행하지 않습니다.", "The request status could not be confirmed. Check File operations at the top. It will not run again automatically."));
      return null;
    } catch (error) { return () => operationError(error, 'rename'); }
  };
  // A refresh can remove the entry, or the tab or folder changes: the field has nothing to rename then.
  useEffect(() => {
    if (!renaming || (renamedEntry && location.position.focusedId === renaming.entry.id)) return;
    setRenaming(null);
    if (renamedEntry && !applyingRenames.current.has(renaming)) setTabNotice(["이름을 바꾸던 항목이 목록에서 사라져 이름 변경을 취소했습니다.", "The item being renamed is no longer in the list, so the rename was cancelled."]);
  }, [renaming, renamedEntry, location.position.focusedId]);
  // The entry the next listing scrolls into view.
  const revealEntry = useRef<string | null>(null);
  // New entries whose selection waits for a read that may have begun before they existed, or for the name field to close.
  const createdWait = useRef<Parameters<NonNullable<PaneHandle['selectCreated']>> | null>(null);
  const selectCreated: NonNullable<PaneHandle['selectCreated']> = (mark, names, renamed = false) => {
    createdWait.current = null;
    const { selected, focusedId } = location.position;
    const unchanged = visible && tab.id === mark.tabId && location.path === mark.path
      && ((focusedId === mark.focusedId && selected.size === mark.selected.size && [...mark.selected].every(id => selected.has(id)))
        || (renamed && focusedId === null && selected.size === 0));
    // A name filter may hide the entries; what is selected must be in the list. A menu, a click that
    // waits for its row or a name being typed belongs to the entries selected now.
    if (!unchanged || !names.length || tab.view.filter || menuOpen || menuWait || selectionPendingRef.current || composition.current || (renaming && !renamed)) return;
    nav.scroll.current?.flush();
    if (renaming || !listing.refresh(location.path, tab.id, tab.view)) { createdWait.current = [mark, names, renamed]; return; }
    const ids = names.map(name => entryIdForName(name, location.path)), first = ids[0]!;
    revealEntry.current = first;
    changePosition(current => ({ ...current, selected: new Set(ids), focusedId: first, anchorId: first }));
  };
  useEffect(() => { if (createdWait.current && !renaming && !listing.state.refreshing) selectCreated(...createdWait.current); });
  useImperativeHandle(ref, () => ({
    initializeRoot: nav.initializeRoot,
    selectTab: id => { nav.select(id); setTabFocusRequest(value => value + 1); },
    openFolder: path => { if (showFolder(path)) requestAnimationFrame(focusAddress); },
    showFolder, focusList,
    reveal: (path, entryId) => {
      if (tab.source === 'synthetic') {
        if (nav.state.tabs.length >= 32) { setTabNotice(["탭이 32개입니다. 실제 폴더 탭에서 열거나 탭을 닫으세요.", "There are 32 tabs. Open this folder in an existing folder tab or close a tab."]); return; }
        nav.add(path);
      } else {
        // The same place the pane goes to when it moves up: the entry is selected, focused and scrolled to.
        const shown: ListPosition = entryId === null ? emptyPosition() : { ...location.position, selected: new Set([entryId]), focusedId: entryId, anchorId: entryId, scrollId: entryId };
        if (path === location.path) {
          // Already here: read the folder again without its name filter, which may hide the entry, and place the list on it.
          nav.scroll.current?.flush();
          const view = { ...tab.view, filter: '' };
          nav.update(value => ({ ...rememberPosition(value, shown), view }));
          listing.refresh(location.path, tab.id, view);
        } else nav.navigate(path, entryId ?? undefined);
      }
      setListFocusRequest(value => value + 1);
    },
    selectionMark: () => visible && desktop && tab.source === 'real' && location.path
      ? { tabId: tab.id, path: location.path, selected: location.position.selected, focusedId: location.position.focusedId } : null,
    selectCreated,
    compareSource: () => !desktop || !visible || tab.source !== 'real' || !location.path || compareError ? null
      : { folder: compareFolder, key: compareKey, total: listingShown ? listing.state.total : 0, ready: compareReady, server: server !== null, cut: compareCut, readAll: signal => listing.readAll(signal) },
    protectTab: nav.protect,
    transferTarget: () => visible && itemsReady && !composition.current ? location.path : null,
    folder: () => tab.source === 'real' ? location.path : '',
    watchTarget: () => visible && tab.source === 'real' && watchablePath(location.path)
      ? { key: watchKey, path: location.path,
        ready: !composition.current && !selectionPending && !listing.state.viewPending && ['complete', 'capped'].includes(listing.state.status) }
      : null,
    watched: () => visible && tab.source === 'real' && watchablePath(location.path)
      && watchReport.current?.key === watchKey && !watchReport.current.unavailable,
    watchStatus: reportWatch,
    focusAddress, cancelLoading, snapshot: nav.snapshot, restore: nav.restore, prepare: nav.prepare, abandon: nav.abandon,
    refreshFiles,
    shortcut(shortcut) {
      if (!visible || composition.current) return false;
      switch (shortcut) {
        case 'cancel': return cancelLoading();
        case 'new-tab': nav.add(); requestAnimationFrame(focusAddress); break;
        case 'close-tab':
          if (tab.protected) { setTabNotice(["닫기 보호된 탭입니다. 자물쇠 버튼으로 보호를 해제하세요.", "This tab is protected from closing. Use the lock button to unlock it."]); break; }
          closeTab(tab.id); requestAnimationFrame(focusAddress); break;
        case 'reopen-tab': nav.reopen(); requestAnimationFrame(focusAddress); break;
        case 'palette': case 'find-files': case 'compare': case 'tree': return false;
        case 'back': nav.travel(-1); break;
        case 'forward': nav.travel(1); break;
        case 'up': nav.up(); break;
        case 'refresh': reload(); break;
        default: focusAddress();
      }
      return true;
    },
  }));
  const synthetic = tab.source === 'synthetic';
  const canNavigate = desktop && !synthetic;
  const serverBanner = server && (server.connecting || server.fault) ? <RemoteBanner server={server} alone={listing.rowCount === 0} retry={reload}
    onLeaveFocused={() => { listLeftFocused.current = true; }} /> : null;
  const rowsReady = canNavigate && !composing && !selectionPending && !listing.state.viewPending && ['complete', 'capped'].includes(listing.state.status);
  // Menu items stay enabled over retained rows; FileList runs the chosen item
  // after the swap, and the actions themselves still check filesReady.
  const rowsSteady = canNavigate && !composing && !selectionPending && !listing.state.viewPending
    && (['complete', 'capped'].includes(listing.state.status) || listing.state.refreshing === true);
  // What works with files, and all that Windows and its programs do, is for folders of this PC.
  const filesReady = rowsReady && !server && fileActionsAvailable;
  // Copying, moving, making, renaming and deleting work on servers too, in their own way.
  const itemsReady = server ? rowsReady && serverActionsAvailable : filesReady;
  const filesSteady = rowsSteady && !server && fileActionsAvailable;
  // Right after a refresh the focused index can still point at a neighbour;
  // only the row that carries the focused id describes the focused entry.
  const indexedEntry = listing.cache.row(location.position.focusedIndex);
  const focusedEntry = indexedEntry && indexedEntry.id === location.position.focusedId ? indexedEntry : undefined;
  const recycleEligible = !focusedEntry || !location.position.selected.has(focusedEntry.id) || ['file', 'folder'].includes(focusedEntry.kind);
  const captureSelection = (draggedId?: string) => {
    const selected = draggedId && !location.position.selected.has(draggedId) ? [draggedId] : [...location.position.selected];
    if (!filesReady || composition.current || !selected.length) return null;
    try { return { identity: listing.operationIdentity(tab.id, location.path), entryIds: selected }; }
    catch { setTabNotice(["선택 항목을 확인하지 못했습니다. 목록을 새로 고친 뒤 다시 선택하세요.", "Could not verify the selection. Refresh the list and select the items again."]); return null; }
  };
  /** What is chosen here, for copying and moving: on a server it goes by name, and not every name can be part of a path. */
  const chosenItems = (draggedId?: string): PaneItems | 'unnamable' | null => {
    if (!server) return captureSelection(draggedId);
    const { selected } = location.position;
    if (!itemsReady || composition.current || !(selected.size || draggedId)) return null;
    return serverItems(location.path, draggedId && !selected.has(draggedId) ? [draggedId] : [...selected]) ?? 'unnamable';
  };
  const tellUnnamable = () => setTabNotice(["경로로 쓸 수 없는 이름이 있어 실행하지 않았습니다. 그 항목을 빼고 다시 시도하세요.", "Nothing was done, because one of the names cannot be part of a path. Leave that item out and try again."]);
  const chosenOnServer = (): ServerItems | null => {
    const items = chosenItems();
    if (items === 'unnamable') tellUnnamable();
    return items !== null && items !== 'unnamable' && 'folder' in items ? items : null;
  };
  const transferAction = (action: 'copy' | 'move' | 'paste' | 'paste_legacy') => {
    if (action === 'paste' || action === 'paste_legacy') {
      if (itemsReady && !composition.current) transfer?.paste(location.path, action === 'paste_legacy', pane);
      return;
    }
    const items = chosenItems();
    // The next paste is about this, and must not paste what was copied before.
    if (items === 'unnamable') { tellUnnamable(); transfer?.notTaken(); return; }
    if (items) { if (action === 'copy') transfer?.copy(items); else transfer?.cut(items); }
  };
  // Where relative paths begin. The root of the project is no place for them when one of the two is on a server and the other is not.
  const pathsBegin = projectRoot !== undefined && isRemotePath(projectRoot) === isRemotePath(location.path) ? projectRoot : undefined;
  const nativeAction = (action: 'reveal' | 'properties' | 'absolute_path' | 'relative_path') => {
    if (!filesReady || composition.current) return;
    const selection = captureSelection();
    if (selection) transfer?.exportNative(selection, action, action === 'relative_path' ? pathsBegin ?? location.path : null);
  };
  const copyServerPaths = (action?: NativeMenuAction) => {
    const { selected } = location.position;
    if (!rowsReady || composition.current || !selected.size) return;
    if (selected.size > MAX_ITEMS_AT_ONCE) { setTabNotice(["경로는 한 번에 128개까지 복사합니다. 선택을 줄여 다시 시도하세요.", "Up to 128 paths can be copied at a time. Select fewer items and try again."]); return; }
    const relative = action === 'relative_path', base = pathsBegin ?? location.path;
    const below = relative ? relativeServerPaths(base, location.path, [...selected]) : null;
    const copied = !relative ? serverPaths(location.path, [...selected], focusedEntry) : below === null ? null : { paths: below };
    if (!copied) { setTabNotice(["경로로 쓸 수 없는 이름이 있어 복사하지 않았습니다. 그 항목을 빼고 다시 시도하세요.", "Nothing was copied, because one of the names cannot be part of a path. Leave that item out and try again."]); return; }
    if ('name' in copied) transfer?.copyText(copied.name, () => t("이름을 텍스트로 복사했습니다", "Copied the name as text"));
    else transfer?.copyText(copied.paths, () => relative ? relativePathsCopied(selected.size, base) : t('서버 경로 {count}개를 텍스트로 복사했습니다', 'Copied {count} server paths as text', { count: selected.size }));
  };
  const openNativeMenu = (at: { x: number; y: number }, entryId?: string) => {
    if (!filesReady || composition.current || transfer?.busy) return false;
    const selection = captureSelection(entryId);
    if (!selection || selection.entryIds.length < 1 || selection.entryIds.length > 128) return false;
    onShellMenuPending?.(at);
    transfer?.exportNative(selection, 'context_menu', null);
    return true;
  };
  // The folder's own commands, from its empty space: nothing needs to be selected.
  const folderIdentity = (): Identity | null => {
    if (!filesReady || composition.current) return null;
    try { return listing.operationIdentity(tab.id, location.path); }
    catch { setTabNotice(["현재 폴더를 확인하지 못했습니다. 목록을 새로 고친 뒤 다시 시도하세요.", "Could not verify the current folder. Refresh the list and try again."]); return null; }
  };
  const openFolderMenu = (at: { x: number; y: number }) => {
    if (transfer?.busy) return;
    const identity = folderIdentity();
    if (!identity) return;
    onShellMenuPending?.(at);
    transfer?.folderMenu(identity);
  };
  const openFolder = (program: FolderProgram) => {
    const identity = folderIdentity();
    if (!identity) return;
    setFolderError(null); setItemsError(null);
    void openFolderIn(identity, program).catch((error: unknown) => {
      const code = toFaultCode(error);
      // The program may have been removed: read the installed ones again.
      if (code === 'not_found') void refreshMenuPrograms().catch(() => {});
      if (code !== 'cancelled' && code !== 'stale_request') setFolderError(code);
    });
  };
  const openTerminal = () => {
    const { path } = location;
    setTerminalError(null);
    void openServerTerminal(path).catch((error: unknown) => { setTerminalError({ code: toFaultCode(error), path }); });
  };
  const openItems = (program: ItemProgram) => {
    const selection = captureSelection();
    if (!selection) return;
    setItemsError(null); setFolderError(null);
    void openItemsIn(selection.identity, selection.entryIds, program).catch((error: unknown) => {
      const code = toFaultCode(error);
      if (code === 'not_found') void refreshMenuPrograms().catch(() => {});
      if (code !== 'cancelled' && code !== 'stale_request') setItemsError({ code, program });
    });
  };
  const openHistory = (event: MouseEvent<HTMLButtonElement>) => {
    event.preventDefault();
    if (!canNavigate || tab.history.length < 2) return;
    historyOpener.current = event.currentTarget;
    setHistoryMenu({ x: event.clientX, y: event.clientY });
  };
  // Newest first; the current entry is shown but cannot be chosen.
  const historyActions: FileMenuAction[] = tab.history.map((entry, index) => ({ id: `history-${index}`, group: 'open' as const,
    label: folderName(entry.path) || homeLabel(), description: entry.path, disabled: index === tab.cursor, run: () => nav.travelTo(index) })).reverse();
  // Until a refresh has found the focused entry's new row, the menu goes by what
  // it was before, or its items would leave for a moment and come back.
  const lastFocused = useRef<{ readonly path: string; readonly entry: NonNullable<typeof focusedEntry> } | null>(null);
  if (focusedEntry) lastFocused.current = { path: location.path, entry: focusedEntry };
  const known = lastFocused.current;
  const menuFocus = focusedEntry ?? (known?.path === location.path && known.entry.id === location.position.focusedId ? known.entry : undefined);
  const menuEntry: PaneMenuEntry | undefined = menuFocus && { name: menuFocus.name, kind: menuFocus.kind, selected: location.position.selected.has(menuFocus.id), locked: menuFocus.remote?.locked };
  const verbKey = canNavigate ? staticVerbKey(location.position.selected.size, menuEntry) : null;
  // The entry a registered command applies to; none for the folder's empty space.
  const verbTarget = (key: string): { readonly identity: Identity; readonly entryId: string | null } | null => {
    const entryId = key === 'background' ? null : location.position.focusedId;
    if (key !== 'background' && entryId === null) return null;
    try { return { identity: listing.operationIdentity(tab.id, location.path), entryId }; }
    catch { return null; }
  };
  const menuPlace = location.position.selected.size ? 'items' : 'space';
  const shownPrograms = new Set(installed?.filter(program => programEnabled(program, menuPlace, menuPrograms, installed)).map(program => program.id));
  // What the open menu, or an item chosen from it, is about: the folder and its
  // selection. A refresh can drop an entry from the selection while the menu is
  // open, and what an extension offered for it must not run on the folder.
  // Until a copy or cut that waits for this pane's list has run, a paste in another pane would use an earlier one.
  const awaitedAsks = menuWait?.asks.join() ?? '';
  useEffect(() => awaitedAsks ? transfer?.awaitItems(pane, awaitedAsks.split(',').map(Number)) : undefined, [awaitedAsks, pane]);
  const menuTarget = (menuOpen || menuWait) && location.position.selected.size <= MAX_ITEMS_AT_ONCE ? JSON.stringify([location.path, ...[...location.position.selected].sort()]) : null;
  // The submenu's item is there from the start or not at all, by the settings alone.
  const moreShown = location.position.selected.size <= MAX_ITEMS_AT_ONCE
    && ([...shownPrograms].some(id => id.startsWith(EXTENSION_PROGRAM)) || (shownPrograms.has(TYPE_COMMANDS) && verbKey !== null && verbKey.startsWith('file:')));
  // Fill the "more programs" submenu while the menu is open: with the commands
  // Windows registers for the file's type and with what the extensions that are
  // turned on offer here. Nobody is asked while all of them are off. The pane's
  // helper process answers one request at a time, and the rest gives up when
  // the menu closes.
  useEffect(() => {
    if (!menuOpen || !desktop || !filesReady || menuTarget === null) return;
    const entryIds = [...location.position.selected];
    let identity: Identity;
    try { identity = listing.operationIdentity(tab.id, location.path); }
    catch { return; }
    const place = entryIds.length ? 'items' : 'space';
    const target = verbKey !== null && verbKey.startsWith('file:') ? verbTarget(verbKey) : null;
    let wanted = true;
    // The pane's helper process can be busy with another request, as right after a refresh.
    const patiently = async <T,>(request: () => Promise<T>): Promise<T> => {
      for (let attempt = 1; ; attempt++) {
        try { return await request(); }
        catch (error) {
          if (toFaultCode(error) !== 'busy' || attempt === EXTENSION_ATTEMPTS) throw error;
          await new Promise(resolve => setTimeout(resolve, EXTENSION_RETRY_MS));
          if (!wanted) throw error;
        }
      }
    };
    const ask = async () => {
      const known = await knownMenuPrograms().catch(() => []);
      const choices = readPreference('menuPrograms');
      const on = known.filter(program => programEnabled(program, place, choices, known)).map(program => program.id);
      const programs = on.filter(id => id.startsWith(EXTENSION_PROGRAM));
      let verbs: readonly StaticVerb[] = [];
      let items: readonly ProgramItems[] = [];
      let failed = false;
      if (wanted && verbKey !== null && target && on.includes(TYPE_COMMANDS)) {
        const cached = cachedStaticVerbs(verbKey);
        try {
          verbs = cached ?? (await patiently(() => listStaticVerbs(target.identity, target.entryId))).filter(verb => verb.program === TYPE_COMMANDS);
          // A failed answer is not kept, so the next menu asks again.
          if (!cached) rememberStaticVerbs(verbKey, verbs);
        } catch { failed = true; }
      }
      if (wanted && programs.length) {
        try { items = await patiently(() => listExtensionItems(identity, entryIds, programs)); }
        catch (error) {
          const code = toFaultCode(error);
          // A program is gone: read the installed ones again for the next menu.
          if (code === 'invalid_request') void refreshMenuPrograms().catch(() => {});
          // Extensions are not asked about a link, which is no failure.
          failed ||= code !== 'invalid_path';
        }
      }
      if (wanted) setMore({ target: menuTarget, found: failed && !verbs.length && !items.length ? 'failed' : { verbs, items } });
    };
    moreFetch.current = ask();
    return () => { wanted = false; };
  }, [menuOpen, filesReady, menuTarget, verbKey]);
  // The items end with their menu, or once an item chosen during a refresh has run.
  useEffect(() => { if (!menuOpen && !menuWait) setMore(null); }, [menuOpen, menuWait]);
  // With the setting on, opening this menu builds the Windows menu for the
  // selection ahead, so its "Windows menu" item shows it without the wait.
  // Only a speed-up: nothing waits for it and its failure is not shown. It
  // starts after this menu's other requests, because the pane's helper process
  // and the shell menu host each answer one request at a time.
  useEffect(() => {
    if (!menuOpen || !desktop || !prebuildShellMenu || !filesReady || composition.current || transfer?.busy) return;
    const entryIds = [...location.position.selected];
    if (entryIds.length < 1 || entryIds.length > 128) return;
    let identity: Identity;
    try { identity = listing.operationIdentity(tab.id, location.path); }
    catch { return; }
    let wanted = true;
    void moreFetch.current.then(() => wanted ? prepareShellMenu({ identity, entryIds }) : undefined).catch(() => {});
    return () => { wanted = false; };
  }, [menuOpen, filesReady, prebuildShellMenu]);
  const runRegisteredVerb = (verbId: string) => {
    if (!filesReady || composition.current || verbKey === null) return;
    const key = verbKey;
    const target = verbTarget(key);
    if (!target) { setTabNotice(["선택 항목을 확인하지 못했습니다. 목록을 새로 고친 뒤 다시 선택하세요.", "Could not verify the selection. Refresh the list and select the items again."]); return; }
    setVerbError(null);
    void runStaticVerb(target.identity, target.entryId, verbId).catch((error: unknown) => {
      const code = toFaultCode(error);
      // Windows no longer lists the command: ask again.
      if (code === 'invalid_request') { forgetStaticVerbs(key); void refreshMenuPrograms().catch(() => {}); }
      if (code !== 'cancelled' && code !== 'stale_request') setVerbError(code);
    });
  };
  const runExtension = (item: ChosenExtensionItem) => {
    if (transfer?.busy) return;
    if (!location.position.selected.size) {
      const identity = folderIdentity();
      if (identity) transfer?.extensionItem(identity, [], item);
      return;
    }
    const selection = captureSelection();
    if (selection) transfer?.extensionItem(selection.identity, selection.entryIds, item);
  };
  // An alert stays until it is closed or replaced; a status goes away by itself.
  const alertNotice = (text: string, close: () => void) => <div className="listing-feedback" role="alert"><span>{text}</span>
    <button type="button" className="notice-close" aria-label={t("알림 닫기", "Dismiss")} title={t("알림 닫기", "Dismiss")} onClick={close}><CloseIcon /></button></div>;
  const notices = [
    nav.actionError && alertNotice(faultMessage(nav.actionError), nav.dismissActionError),
    nav.launchError && alertNotice((server ? remoteLaunchFaultMessage : launchFaultMessage)(nav.launchError), nav.dismissLaunchError),
    verbError && alertNotice(verbError === 'invalid_request'
      ? t("이 명령은 더 이상 Windows에 등록되어 있지 않습니다. 메뉴를 다시 여세요.", "This command is no longer registered in Windows. Open the menu again.")
      : launchFaultMessage(verbError), () => setVerbError(null)),
    folderError && alertNotice(folderLaunchFaultMessage(folderError), () => setFolderError(null)),
    renameRefusal && alertNotice(renameRefusal(), () => setRenameRefusal(null)),
    itemsError && alertNotice(itemsLaunchFaultMessage(itemsError.code, itemsError.program), () => setItemsError(null)),
    terminalError?.path === location.path && alertNotice(terminalFaultMessage(terminalError.code), () => setTerminalError(null)),
    nav.keptDropped && alertNotice(nav.keptDropped === 'changed'
      ? t("목록이나 선택이 바뀌어 요청한 작업을 실행하지 않았습니다. 다시 시도하세요.", "The list or the selection changed, so the requested action was not run. Try again.")
      : nav.keptDropped === 'elsewhere' ? t("다른 곳을 사용하는 중이라 요청한 작업을 실행하지 않았습니다. 다시 시도하세요.", "Something else was in use, so the requested action was not run. Try again.")
      : nav.keptDropped === 'unopened' ? t("앞의 항목을 열지 못해 뒤에 누른 작업은 실행하지 않았습니다. 다시 시도하세요.", "The item before it could not be opened, so what was pressed after it was not run. Try again.")
      : nav.keptDropped === 'uncopied' ? t("앞의 복사나 잘라내기가 끝나지 않았거나 다른 것으로 바뀌어 붙여넣지 않았습니다. 다시 시도하세요.", "The copy or cut before it did not finish or was replaced, so nothing was pasted. Try again.")
      : t("목록 읽기가 끝나지 않아 요청한 작업을 실행하지 않았습니다. 잠시 후 다시 시도하세요.", "The list was not read in time, so the requested action was not run. Try again shortly."), () => nav.dropKept(null)),
    tabNotice && <div className="listing-feedback" role="status">{t(...tabNotice)}</div>,
    nav.state.selectionLimited && alertNotice(t("선택 상태 한도에 도달했습니다. 기존 선택을 해제하거나 탭을 닫은 뒤 다시 시도하세요.", "The selection state limit has been reached. Clear an existing selection or close a tab, then try again."),
      () => nav.setState(value => ({ ...value, selectionLimited: false }))),
  ].filter(Boolean);
  const unwatched = !synthetic && location.path && !server && (!watchablePath(location.path) || unavailableWatch === watchKey)
    ? t("이 폴더는 자동 갱신 없이 표시됩니다. F5 또는 앱으로 돌아와 목록을 갱신하세요.", "This folder does not refresh automatically. Press F5 or return to the app to refresh the list.") : null;
  const focusedRowPoint = () => {
    const list = content.current?.querySelector<HTMLElement>('[role="listbox"]');
    const bounds = (list?.querySelector('[data-focused="true"]') ?? list)?.getBoundingClientRect();
    return bounds ? { x: bounds.left + 16, y: bounds.top + 16 } : { x: 16, y: 16 };
  };
  /** Asks what is needed for the selection, or the shown folder, on a server. */
  const requestOnServer = (kind: 'new_folder' | 'new_file' | 'rename' | 'delete' | 'permissions') => {
    if (!itemsReady || composition.current) return;
    const folder = location.path;
    if (kind === 'new_folder' || kind === 'new_file') { onFileAction?.({ ask: 'create', folder, kind: kind === 'new_file' ? 'file' : 'folder' }); return; }
    const items = chosenOnServer();
    if (!items) return;
    if (kind === 'delete' || kind === 'permissions') {
      const chosen = [...location.position.selected], kinds = listing.entriesOf(chosen).then(entries => entries.map(kindShown));
      // Only who confirms is told that this has not worked.
      kinds.catch(() => undefined);
      if (kind === 'delete') { onFileAction?.({ ask: 'delete', items, kinds }); return; }
      const kept = listing.cache.byId(), entries = chosen.map(id => kept.get(id));
      onFileAction?.({ ask: 'mode', items, kinds, modes: entries.map(entry => entry?.remote && !entry.remote.link ? entry.remote.mode : null),
        // A row that is not kept can be a folder or a link.
        folders: entries.some(entry => !entry || entry.kind === 'folder'), links: entries.some(entry => !entry || entry.remote?.link) });
      return;
    }
    if (items.names.length !== 1 || !focusedEntry || !location.position.selected.has(focusedEntry.id)) return;
    const { id, name } = focusedEntry, entryKind = focusedEntry.kind === 'folder' ? 'folder' : 'file';
    if (renameSetting === 'list') { setRenameRefusal(null); setRenaming({ entry: { id, name, kind: entryKind }, tabId: tab.id, path: folder }); }
    else onFileAction?.({ ask: 'rename', folder, name, kind: entryKind });
  };
  const download = (target?: string) => {
    const items = chosenOnServer();
    if (items) transfer?.download(items, target, beside?.() ?? '');
  };
  const requestFileAction = (kind: FileActionKind) => {
    if (server) { if (kind === 'new_folder' || kind === 'new_file' || kind === 'rename' || kind === 'delete') requestOnServer(kind); return; }
    if (!filesReady || composition.current || ((kind === 'recycle' || kind === 'delete') && !recycleEligible)) return;
    try {
      if (!['copy', 'move', 'recycle', 'delete', 'new_folder', 'new_file'].includes(kind) && location.position.selected.size > 1024) { setTabNotice(["이 작업은 한 번에 최대 1,024개를 지원합니다. 선택을 줄여 다시 시도하세요.", "This action supports up to 1,024 items at a time. Select fewer items and try again."]); return; }
      if (createsEntry(kind)) listing.operationIdentity(tab.id, location.path);
      const selection = createsEntry(kind) ? null : captureSelection();
      if (!createsEntry(kind) && !selection) return;
      if (kind === 'compress' || kind === 'extract') {
        const entry = focusedEntry;
        if (!entry || (kind === 'extract' && (selection?.entryIds.length !== 1 || entry.kind !== 'file'))) return;
        onFileAction?.({ kind, root: location.path, selection,
          archiveName: kind === 'compress' ? `${selection?.entryIds.length === 1 ? entry.name : t("압축 파일", "Archive")}.zip` : entry.name.replace(/\.(zip|7z|rar|tar|gz|bz2|xz|tgz|egg|alz)$/i, '') + t(" (압축 해제)", " (extracted)"),
          archiveFormat: entry.name.split('.').at(-1)?.toLowerCase() });
      } else if (kind === 'rename') {
        if (selection?.entryIds.length !== 1) return;
        const entry = focusedEntry;
        if (!entry || entry.id !== selection.entryIds[0] || !['file', 'folder'].includes(entry.kind)) return;
        const renameEntry = { name: entry.name, kind: entry.kind as 'file' | 'folder' };
        if (renameSetting === 'list') { setRenameRefusal(null); setRenaming({ entry: { id: entry.id, ...renameEntry }, tabId: tab.id, path: location.path }); return; }
        onFileAction?.({ kind, root: location.path, selection, renameEntry });
      } else {
        const entry = kind === 'copy' && selection?.entryIds.length === 1 && focusedEntry?.id === selection.entryIds[0] ? focusedEntry : undefined;
        onFileAction?.({ kind, root: location.path, selection, ...(entry ? { copyEntry: { name: entry.name, folder: entry.kind === 'folder' } } : {}) });
      }
    } catch { /* A view transition disables file actions until its current snapshot is ready. */ }
  };
  return <section className="pane" data-pane={pane} data-active={active || undefined} hidden={!visible} aria-label={t('패널 {number}', 'Pane {number}', { number: pane + 1 })} onFocusCapture={activate} onPointerDownCapture={activate}
    onCompositionStartCapture={() => { composition.current = true; setComposing(true); }}
    onCompositionEndCapture={() => { composition.current = false; setComposing(false); }}>
    {/* Two rows above the list: the tabs, then navigation, address, refresh and filter. */}
    <div className="pane-header"><TabBar pane={pane} state={nav.state} composing={() => composition.current} select={nav.select}
      add={() => { nav.add(); requestAnimationFrame(focusAddress); }} close={id => { closeTab(id); if (id === tab.id) requestAnimationFrame(focusAddress); }}
      reopen={() => { nav.reopen(); requestAnimationFrame(focusAddress); }} protect={() => { setTabNotice(null); nav.protect(); }}
      move={direction => nav.setState(value => moveTab(value, value.activeId, direction))} />
      <div className="pane-bar"><form className="navigation-toolbar" onSubmit={event => {
        event.preventDefault();
        if (!composition.current) nav.openAddress(tab.draft);
      }}>
        <button type="button" aria-label={t("뒤로", "Back")} title={t("뒤로 (Alt+← · Backspace) · 우클릭: 탐색 기록", "Back (Alt+← · Backspace) · Right-click: history")} aria-haspopup="menu" disabled={!canNavigate || tab.cursor === 0} onClick={() => nav.travel(-1)} onContextMenu={openHistory}><BackIcon /></button>
        <button type="button" aria-label={t("앞으로", "Forward")} title={t("앞으로 (Alt+→) · 우클릭: 탐색 기록", "Forward (Alt+→) · Right-click: history")} aria-haspopup="menu" disabled={!canNavigate || tab.cursor === tab.history.length - 1} onClick={() => nav.travel(1)} onContextMenu={openHistory}><ForwardIcon /></button>
        <button type="button" aria-label={t("상위 폴더", "Up one level")} title={t("상위 폴더 (Alt+↑)", "Up one level (Alt+↑)")} disabled={!canNavigate || location.path === HOME} onClick={nav.up}><UpIcon /></button>
        <AddressBar pane={pane} input={address} path={location.path} draft={tab.draft} changeDraft={draft => nav.update(value => ({ ...value, draft }))}
          projectRoot={projectRoot} projectName={projectName} homeRoot={homeRoot} atHome={atHome} navigate={path => { if (composition.current) return; if (path === HOME) nav.home(); else nav.navigate(path); }} canNavigate={canNavigate} composing={() => composition.current} busy={composing} />
        <button type="button" aria-label={t("새로 고침", "Refresh")} title={t("새로 고침 (F5)", "Refresh (F5)")} disabled={!canNavigate || (!location.path && !atHome)} onClick={reload}><RefreshIcon /></button>
        {!synthetic && listing.state.status === 'loading' && <button type="button" className="text-button" onClick={() => listing.cancel()}>{t("취소", "Cancel")}</button>}
        {!synthetic && <FavoriteButtons path={location.path} canNewTab={nav.state.tabs.length < 32} disabled={!canNavigate || composing} open={(path, newTab) => { if (newTab) nav.add(path); else nav.navigate(path); }} />}
      </form>
      <NameFilter ref={nameFilter} key={`${nav.generation}/view/${tab.id}/${location.path}`} pane={pane} view={tab.view} disabled={!canNavigate || atHome} change={nav.changeView}
        returnToList={() => content.current?.querySelector<HTMLElement>('[role="listbox"]')?.focus({ preventScroll: true })} />
      </div></div>
    <div ref={content} className="pane-content" id={`pane-content-${pane}`} role="tabpanel" aria-labelledby={`tab-${tab.id}`}>
      {/* Notices are drawn over the list so they never move its rows. */}
      <div className="pane-list">
      {!synthetic && !atHome && !serverBanner && <ListingFeedback state={listing.state} retry={reload} />}
      {atHome ? <PlacesList key={`${nav.generation}/${tab.id}/home`} pane={pane} visible={visible} position={location.position} onPosition={changePosition}
        open={path => nav.navigate(path)} notStored={notStored} onBack={() => nav.travel(-1)} onLeaveFocused={() => { listLeftFocused.current = true; }} onCount={setPlacesCount}
        refresh={placesRefresh} composing={() => composition.current} /> : <FileList key={`${nav.generation}/${tab.id}/${location.path}`} pane={pane} path={location.path} tabId={tab.id} visible={visible} synthetic={synthetic} listing={listing} composing={() => composition.current}
        scrollHandle={nav.scroll} revealEntry={revealEntry} folderMenuHandle={folderMenu}
        rename={renaming && renamedEntry ? { entry: renamedEntry, apply: name => applyRename(renaming, name), close: () => setRenaming(null),
          // An answer from a server can come when something else is selected.
          refused: refusal => setRenameRefusal(() => server ? () => `${renamedEntry.name}: ${refusal()}` : refusal) } : undefined}
        view={tab.view} sort={canNavigate ? key => nav.changeView(sortByColumn(tab.view, key)) : undefined}
        toggleFoldersFirst={canNavigate ? () => nav.changeView({ ...tab.view, foldersFirst: !tab.view.foldersFirst }) : undefined}
        typeFilter={key => nameFilter.current?.typeFilter(key) ?? false} eraseFilter={() => nameFilter.current?.eraseFilter() ?? false} onBack={() => nav.travel(-1)} onNativeMenu={canNavigate ? openNativeMenu : undefined}
        menuActions={canNavigate ? buildPaneMenu({
          selected: location.position.selected.size, focused: menuEntry, steady: server ? rowsSteady && serverActionsAvailable : filesSteady,
          server: server ? { beside: beside?.() ?? null, terminal: openTerminal, download, permissions: () => requestOnServer('permissions') } : undefined, path: location.path, projectRoot: pathsBegin, recycleEligible,
          transfer: { available: Boolean(transfer), busy: Boolean(transfer?.busy) },
          commands,
          more: !moreShown ? undefined : more !== null && more.target === menuTarget ? more.found : 'waiting',
          programs: shownPrograms,
          run: {
            open: verb => { if (location.position.focusedId) nav.activate(location.position.focusedId, { name: focusedEntry?.name, kind: focusedEntry?.kind, locked: focusedEntry?.remote?.locked, ...(verb ? { verb } : {}) }); },
            native: (action: NativeMenuAction) => { if (server) copyServerPaths(action); else nativeAction(action); },
            windowsMenu: at => { if (location.position.selected.size) openNativeMenu(at ?? focusedRowPoint()); else openFolderMenu(at ?? focusedRowPoint()); },
            openFolderIn: openFolder,
            openItemsIn: openItems,
            transfer: transferAction,
            file: requestFileAction,
            staticVerb: runRegisteredVerb,
            extensionItem: runExtension,
            refresh: reload,
          },
        }) : undefined}
        onSelectionPending={changeSelectionPending} onMenuWait={wait => { setMenuWait(wait); if (wait) nav.dropKept(null); }} onMenuDropped={nav.dropKept} onMenuOpenChange={setMenuOpen}
        cancelTransfer={transfer?.clear}
        transfer={itemsReady ? transferAction : undefined}
        transferBusy={Boolean(transfer?.busy)} waits={transfer} pasteWaits={transfer?.awaiting.some(other => other !== pane)}
        nativeTransfer={server ? copyServerPaths : filesReady ? nativeAction : undefined}
        beginPointerDrag={(event, id, started) => {
          const items = chosenItems(id);
          if (items === 'unnamable') transfer?.beginPointerDrag(null, event, () => { started(); tellUnnamable(); });
          else if (items) transfer?.beginPointerDrag(items, event, started);
        }}
        beginDrag={() => { const selection = captureSelection(); return selection ? transfer?.beginDrag(selection) ?? null : null; }}
        canDrop={() => filesReady && !composition.current && (transfer?.canDrop() ?? false)} endDrag={() => transfer?.endDrag()}
        drop={(token, mode) => { if (filesReady && !composition.current) transfer?.drop(token, mode, location.path); }}
        compareMarks={compare?.marks}
        onLeaveFocused={() => { listLeftFocused.current = true; }}
        position={location.position} onPosition={changePosition} onActivate={nav.activate} />}
      {notices.length > 0 && <div className="pane-notices">{notices.map((notice, index) => <Fragment key={index}>{notice}</Fragment>)}</div>}
      </div>
    </div>
    {historyMenu && <FileContextMenu x={historyMenu.x} y={historyMenu.y} label={t("탐색 기록", "History")} actions={historyActions} close={closeHistory} />}
    {serverBanner}
    {server && <EditStrip server={server} />}
    {compare && <CompareStrip pane={pane} compare={compare} selectDiffering={selectDiffering} />}
    {/* The bottom row: what the list holds on the left, the file actions on the right.
        It is always in view, so a right-click on it opens the folder's menu like the list's empty space. */}
    <footer onContextMenu={event => {
      if (!folderMenu.current) return;
      event.preventDefault();
      folderMenu.current({ x: event.clientX, y: event.clientY });
    }}><div className="pane-status">{server ? <span role="status" className="server-status"><span title={serverStatus(server, listing.state)}>{serverStatus(server, listing.state)}</span><span title={t('서버 폴더는 자동으로 갱신되지 않습니다. F5를 누르거나 앱으로 돌아오면 다시 읽습니다.', 'Folders on servers do not refresh automatically. They are read again when you press F5 or return to the app.')}> · {t('자동 갱신 없음(F5)', 'No automatic refresh (F5)')}</span><span> · {itemCount}</span></span>
        : <span role="status">{synthetic ? t("합성 데이터", "Synthetic data") : atHome ? homeLabel() : listingStatus(listing.state)} · {itemCount}</span>}{nav.opening ? <span role="status">{t('여는 중: {name}', 'Opening: {name}', { name: nav.opening })}</span>
        : menuWait && <span role="status">{menuWait.name ? t('여는 중: {name}', 'Opening: {name}', { name: menuWait.name }) : t('실행 대기 중: {label}', 'Waiting to run: {label}', { label: menuWait.label })}</span>}<span className="selection-status" aria-live="polite" data-some={location.position.selected.size > 0 || undefined} title={selectionText}>{selectionText}</span>{changedWatch === watchKey && <span className="watch-changed" role="status">{t('변경 감지됨', 'Changes detected')}</span>}{unwatched && <span className="listing-feedback" aria-live="polite" title={unwatched}>{unwatched}</span>}<span className={diagnostics ? 'listing-first-batch shown' : 'listing-first-batch'}>{synthetic ? t("가상 목록", "Virtual list") : diagnostics ? diagnosticsText : t("읽기 전용", "Read only")}</span></div>
      {desktop && <PaneFileActions pane={pane} enabled={itemsReady} selected={menuEntry?.selected && menuEntry.locked && location.position.selected.size === 1 ? 0 : location.position.selected.size} recycleEligible={recycleEligible} onServer={server !== null} request={requestFileAction}
        transferEnabled={Boolean(transfer) && !transfer?.busy} transfer={transferAction} />}
    </footer>
  </section>;
}
