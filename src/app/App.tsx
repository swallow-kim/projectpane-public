import { locale, t, useLanguage } from '../shared/i18n';
import { CopyJobTray, type JobsState } from '../features/operations/CopyJobTray';
import { useCallback, useEffect, useRef, useState } from 'react';
import { Splitter, type LayoutCount } from './Splitter';
import { ExplorerPane, type PaneHandle, type SelectionMark } from '../features/explorer/ExplorerPane';
import { paneShortcut, targetPane } from '../features/explorer/shortcuts';
import { ImeShortcutGuard } from '../features/explorer/ime-shortcut-guard';
import { desktop } from '../shared/ipc';
import type { StartupConfig } from '../shared/startup';
import { ProjectTabs } from '../features/projects/ProjectTabs';
import { ProjectActionDialog } from '../features/projects/ProjectActionDialog';
import { projectActionAllowed, projectPresetMissing, selectedProject, type ProjectAction } from '../features/projects/project-actions';
import { useProjectWorkspace } from '../features/projects/use-project-workspace';
import { captureWorkspace, restoreWorkspace } from '../features/projects/workspace-adapter';
import { PROJECT_SWITCH_WAIT_MS, waitAtMost } from '../features/projects/switch-hold';
import { currentLocation, entryIdForName, type PaneState } from '../features/explorer/navigation';
import type { TallSide } from '../shared/projects';
import { OperationCloseDialog } from '../features/operations/OperationCloseDialog';
import { FileActionDialog } from '../features/operations/FileActionDialog';
import { DeleteDialog } from '../features/operations/DeleteDialog';
import { OperationTray } from '../features/operations/OperationTray';
import { useOperationState, type EndedOperation } from '../features/operations/use-operation-state';
import type { FileActionDraft } from '../shared/operations';
import { useFileTransfer } from '../features/operations/use-file-transfer';
import { clearDropFeedback, showDropFeedback } from '../features/operations/drop-feedback';
import { nativeDrop } from '../features/operations/native-drop';
import { bindFocusRefresh, unwatchedPanes } from '../features/explorer/focus-refresh';
import { bindShellMenuPhase } from '../features/explorer/shell-menu-phase';
import { bindMouseNavigation } from '../features/explorer/mouse-navigation';
import { bindWatchRefresh, WATCH_SYNC_BUSY_MS } from '../features/explorer/watch-refresh';
import { pollWatch } from '../shared/watch-ipc';
import { listen } from '@tauri-apps/api/event';
import type { PushListen } from '../shared/push-events';
import type { Favorite } from '../features/favorites/favorites';
import { FavoritesContext, useFavoritesStore } from '../features/favorites/use-favorites';
import { FavoritesDialog } from '../features/favorites/FavoritesDialog';
import { PreferencesDialog } from './PreferencesDialog';
import { searchRoot, type SearchRoot } from '../features/navigation/name-search';
import { QuickPalette, type PaletteMode } from '../features/navigation/QuickPalette';
import { COMPARE_SHORTCUT, compareLabel, compareUnavailable, paletteItems, TREE_SHORTCUT, treeLabel, type PaletteItem, type PaletteAction } from '../features/navigation/palette';
import { comparePair } from '../features/compare/compare-diff';
import { CompareRunner, type CompareResult } from '../features/compare/compare-runner';
import { releaseInfo, releaseText, setWindowProject, type ReleaseInfo } from '../shared/window-ipc';
import { UpdateControl, type UpdateSummary } from '../features/updates/UpdateControl';
import { MenuButton } from '../features/explorer/MenuButton';
import { JobsPanel } from './JobsPanel';
import { DRAG_REGION, titleBarContextMenu, useWindowActive, WindowControls } from './WindowControls';
import { HelpDialog } from './HelpDialog';
import { StatusBar, type StatusNotice } from './StatusBar';
import { applyAccent } from '../shared/theme';
import { ChevronDownIcon, MoreIcon, SearchIcon, UpdateIcon } from '../shared/icons';
import type { FileMenuAction } from '../features/explorer/FileContextMenu';
import { knownMenuPrograms } from '../features/explorer/menu-programs';
import { REMOTE_SERVERS } from '../shared/features';
import { LoginDialog } from '../features/remote/LoginDialog';
import { EditDialogs } from '../features/remote/EditsDialog';
import { EditsButton } from '../features/remote/EditStrip';
import { remoteEdits } from '../features/remote/remote-edits';
import { loadRemoteTabs } from '../features/remote/remote-tabs';
import { ServerUse } from '../features/remote/server-use';
import { ServerDialog } from '../features/remote/ServerDialog';
import { version as packageVersion } from '../../package.json';
import { fileActionNow, warmShellMenu } from '../features/operations/operation-client';
import { folderKey, ownChanges } from '../features/operations/own-changes';
import type { StartedCopy } from '../features/operations/copy-job-client';
import { isRemotePath } from '../shared/remote-path';
import { ServerActionDialog } from '../features/remote/ServerActionDialog';
import type { Naming, ServerAction } from '../features/remote/use-server-transfers';
import type { Job } from '../features/operations/job-text';
import { followCreatedEntries } from '../features/operations/created-entries';
import { readPreference, usePreference } from '../shared/preferences';
import type { ClipboardRecord } from '../features/operations/clipboard-record';
import { FolderTree } from '../features/tree/FolderTree';
import { TreeTargets, useTreeTarget } from '../features/tree/tree-targets';
import { treeAt, useFolderTrees } from '../features/tree/use-folder-trees';
import { TREE_MAX_WIDTH, TREE_MIN_WIDTH } from '../shared/projects-schema';

// The Windows menu is warmed after the first listing and this long without input.
const SHELL_MENU_WARM_IDLE_MS = 3000;
const SHELL_MENU_WARM_INPUTS = ['pointerdown', 'keydown', 'wheel'] as const;

const warningMessages = () => ({
  state_unavailable: t("창 위치를 저장할 수 없습니다.", "The window position could not be saved."),
  state_invalid: t("저장된 창 위치를 읽지 못해 기본 위치로 시작했습니다.", "The saved window position could not be read. The default position was used."),
  log_unavailable: t("진단 기록을 저장할 수 없습니다.", "Diagnostic logs could not be saved."),
  window_restore_failed: t("창 위치를 복원하지 못해 기본 위치로 시작했습니다.", "The window position could not be restored. The default position was used."),
});

// What the copy or cut record holds and where Ctrl+V can paste it.
function recordStatus(record: ClipboardRecord | null): string | null {
  if (!record) return null;
  const count = record.transfer.count.toLocaleString(locale());
  if (record.transfer.mode === 'move') return t('잘라내기 {count}개 · ProjectPane 안에서 Ctrl+V (탐색기에는 붙여넣을 수 없음)', '{count} items cut · Ctrl+V inside ProjectPane (cannot be pasted in File Explorer)', { count });
  if ('items' in record.transfer) return t('복사 {count}개 · ProjectPane 안에서 Ctrl+V (탐색기에는 붙여넣을 수 없음)', '{count} items copied · Ctrl+V inside ProjectPane (cannot be pasted in File Explorer)', { count });
  return record.windows.kind === 'written'
    ? t('복사 {count}개 · Ctrl+V로 붙여넣기 (탐색기에서도 가능)', '{count} items copied · Ctrl+V to paste (also in File Explorer)', { count })
    : t('복사 {count}개 · 앱 안에서만 Ctrl+V (Windows 클립보드에 없음)', '{count} items copied · Ctrl+V in the app only (not on the Windows clipboard)', { count });
}

// The five layouts of the pane map, in the order they are drawn.
const PANE_MAP = [
  { layout: 1, side: null, cells: 1 }, { layout: 2, side: null, cells: 2 }, { layout: 3, side: 'left', cells: 3 },
  { layout: 3, side: 'right', cells: 3 }, { layout: 4, side: null, cells: 4 },
] as const;

// The tree beside the panes, which follows the active one. A tree inside a pane would be placed and bound here the same way.
const WINDOW_TREE = { kind: 'window' } as const;
/** A folder tree bound to one pane: it follows that pane and opens folders in it. */
function PaneFolderTree({ pane, targets, ...props }: { readonly pane: number; readonly targets: TreeTargets } & Omit<Parameters<typeof FolderTree>[0], 'target'>) {
  return <FolderTree {...props} target={useTreeTarget(targets, pane)} />;
}

const pushListen: PushListen = (event, handler) => listen(event, () => handler());

export function App({ startup }: { readonly startup: StartupConfig }) {
  useLanguage();
  const favorites = useFavoritesStore();
  const [showFavorites, setShowFavorites] = useState(false);
  const [showPreferences, setShowPreferences] = useState(false);
  const [showHelp, setShowHelp] = useState(false);
  const [addingServer, setAddingServer] = useState(false);
  const [showUpdate, setShowUpdate] = useState(false);
  const closeUpdate = useCallback(() => setShowUpdate(false), []);
  // Once for each login from the tree or the search whose password Windows did not keep.
  const [notStored, setNotStored] = useState(0);
  const passwordNotStored = useCallback(() => setNotStored(count => count + 1), []);
  const [showJobs, setShowJobs] = useState(false);
  const closeJobs = useCallback(() => setShowJobs(false), []);
  // Raised to show the results that tell which files on servers are not whole.
  const [unclear, setUnclear] = useState(0);
  const [update, setUpdate] = useState<UpdateSummary>({ currentVersion: null, available: false });
  const [projectAction, setProjectAction] = useState<ProjectAction | null>(null);
  const [copyJobs, setCopyJobs] = useState<JobsState>({ present: false, attention: false, running: null });
  const [operationJobs, setOperationJobs] = useState({ present: false, attention: false });
  const [updatePreparing, setUpdatePreparing] = useState(false);
  const [shellMenuPending, setShellMenuPending] = useState<{ x: number; y: number } | null>(null);
  const shellMenuBusySeen = useRef(false);
  const shellMenuRequestedAt = useRef<number | null>(null);
  const shellMenuWarmed = useRef(false);
  const [listed, setListed] = useState(false);
  const listingComplete = useCallback(() => setListed(true), []);
  const [palette, setPalette] = useState<{ readonly items: (onServers: readonly Favorite[]) => readonly PaletteItem[]; readonly mode: PaletteMode; readonly findRoot: SearchRoot | null } | null>(null);
  const panes = useRef<Array<PaneHandle | null>>([]);
  const active = useRef<number | null>(null);
  // The pane that was active before the active one; "compare two panes" pairs the two.
  const previousActive = useRef<number | null>(null);
  // The same pane as `active`, as state: the active pane is drawn with the accent color.
  const [activePane, setActivePane] = useState(0);
  const setActive = (pane: number | null) => {
    if (pane !== null && active.current !== null && active.current !== pane) previousActive.current = active.current;
    active.current = pane; setActivePane(pane ?? 0);
  };
  // Compare two panes: the two panes, the active one first, and what the comparison has found. Not saved with the project.
  const [compare, setCompare] = useState<{ readonly panes: readonly [number, number]; readonly result: CompareResult } | null>(null);
  const compareRunner = useRef<CompareRunner | null>(null);
  const compareChanged = useCallback(() => { compareRunner.current?.check(); }, []);
  const stopCompare = useCallback(() => { compareRunner.current?.dispose(); compareRunner.current = null; setCompare(null); }, []);
  useEffect(() => () => compareRunner.current?.dispose(), []);
  const [release, setRelease] = useState<ReleaseInfo | null>(null);
  const windowActive = useWindowActive();
  const composing = useRef(false);
  const [layout, setLayout] = useState<LayoutCount>(4);
  const [columns, setColumns] = useState(50);
  const [rows, setRows] = useState(50);
  // Which column holds the tall pane (pane 0) of the three-pane layout.
  const [tallSide, setTallSide] = useState<TallSide>('left');
  const folderTrees = useFolderTrees();
  const [treeTargets] = useState(() => new TreeTargets());
  const windowTree = treeAt(folderTrees.trees, WINDOW_TREE);
  const treeShown = desktop && windowTree?.visible === true;
  const [fileAction, setFileAction] = useState<FileActionDraft | ServerAction | null>(null);
  const fileActionOpen = useRef(false);
  const pendingRefresh = useRef<'all' | 'unwatched' | null>(null);
  const focusRefresh = useRef<ReturnType<typeof bindFocusRefresh> | null>(null);
  const watchBinding = useRef<ReturnType<typeof bindWatchRefresh> | null>(null);
  const watchFailedRef = useRef(false);
  const refreshFiles = useCallback((scope: 'all' | 'unwatched' = 'all') => {
    if (fileActionOpen.current) { pendingRefresh.current = pendingRefresh.current === 'all' ? 'all' : scope; return; }
    pendingRefresh.current = null;
    focusRefresh.current?.acknowledge();
    // With the item-by-item setting on a read may answer 'busy' (with it off, `reload` answers nothing): the binding retries it.
    const read = (index: number) => watchBinding.current?.track(index, panes.current[index]?.refreshFiles?.());
    if (scope === 'all') panes.current.forEach((_, index) => read(index));
    else unwatchedPanes(panes.current, !watchFailedRef.current).forEach(read);
  }, []);
  /** A file that is edited on this PC has gone into this folder on a server. */
  const folderUploaded = useCallback((folder: string) => {
    if (fileActionOpen.current) { pendingRefresh.current ??= 'unwatched'; return; }
    panes.current.forEach((pane, index) => { if (pane?.folder?.() === folder) watchBinding.current?.track(index, pane.refreshFiles?.()); });
  }, []);
  useEffect(() => remoteEdits.onUploaded(folderUploaded), [folderUploaded]);
  // The latest copy or rename whose new entries a pane shows: they are selected when it is done, but not
  // while a dialog or a transfer uses the list as it is, because selecting them reads the folder again.
  const [created] = useState(() => followCreatedEntries<{ readonly pane: number; readonly mark: SelectionMark; readonly names: readonly string[]; readonly renamed: boolean }>(
    ({ pane, mark, names, renamed }) => panes.current[pane]?.selectCreated?.(mark, names, renamed),
    () => fileActionOpen.current || refreshBusy.current));
  const operationDone = useCallback((ended: readonly EndedOperation[]) => { created.ended(ended); watchBinding.current?.expedite(); refreshFiles('unwatched'); }, [created, refreshFiles]);
  const copyJobsDone = useCallback((ended: readonly Job[]) => operationDone(ended.map(job => ({ id: job.id, succeeded: job.status === 'succeeded' }))), [operationDone]);
  const paneWatchRead = useCallback((pane: number, result: Parameters<NonNullable<typeof watchBinding.current>['track']>[1]) => { watchBinding.current?.track(pane, result); }, []);
  const paneReloaded = useCallback((pane: number) => { watchBinding.current?.reloaded(pane); }, []);
  const changeFileAction = useCallback((draft: FileActionDraft | ServerAction | null) => {
    fileActionOpen.current = draft !== null;
    setFileAction(draft);
    if (draft) return;
    created.release();
    if (pendingRefresh.current) refreshFiles(pendingRefresh.current);
  }, [created, refreshFiles]);
  const operations = useOperationState(operationDone, startup.push?.operations === true);
  const [restored, setRestored] = useState<readonly PaneState[] | undefined>();
  /** So many panes were on the screen since the project was opened, each with what the person has left in it. */
  const panesShown = useRef(0);
  const projects = useProjectWorkspace(startup, root => captureWorkspace(root,
    { layout, columns, rows, tallSide, activePane: Math.min(active.current ?? 0, layout - 1) }, panes.current), loaded => {
    if (!loaded) return;
    const next = restoreWorkspace(loaded.project.rootPath, loaded.workspace, loadRemoteTabs(loaded.project.id, loaded.source));
    // A change of the open project gives its panes back as they were.
    panesShown.current = Math.max(loaded.source === 'session' && loaded.project.id === projectId.current ? panesShown.current : 0, next.layout);
    setActive(next.activePane); setLayout(next.layout); setColumns(next.columns); setRows(next.rows); setTallSide(next.tallSide); folderTrees.restore(loaded.project.id, loaded.workspace.trees);
    setRestored(next.panes);
    next.panes.forEach((state, index) => panes.current[index]?.restore(state));
  }, favorites.flush, {
    // The panes the next project shows read their saved rows while this one stays on screen.
    prepare: async loaded => {
      const next = restoreWorkspace(loaded.project.rootPath, loaded.workspace, loadRemoteTabs(loaded.project.id, loaded.source));
      const waits = next.panes.slice(0, next.layout).map((state, index) => panes.current[index]?.prepare?.(state) ?? Promise.resolve());
      await waitAtMost(waits, PROJECT_SWITCH_WAIT_MS);
    },
    abandon: () => { panes.current.forEach(pane => pane?.abandon?.()); },
  });
  const { capture } = projects;
  // What panes, the tree and searches take as the project's root folder; none for a project rooted at "This PC".
  const uiRoot = projects.homeRoot ? undefined : projects.remoteRoot ?? projects.rootPath;
  // A pane's folder or tab changed, so its watch target may have too.
  const projectId = useRef(projects.toolbar.selectedId); projectId.current = projects.toolbar.selectedId;
  const summaries = useRef(projects.toolbar.projects); summaries.current = projects.toolbar.projects;
  const serverUse = useRef<ServerUse>(null); serverUse.current ??= new ServerUse();
  const [serversShown, setServersShown] = useState(false);
  const shownFolders = useCallback(() => panes.current.flatMap(pane => pane?.snapshot().tabs.map(tab => currentLocation(tab).path) ?? []), []);
  const followServers = useCallback(() => {
    if (!desktop || !REMOTE_SERVERS) return;
    const folders = shownFolders();
    serverUse.current?.show(projectId.current, folders, id => summaries.current.find(project => project.id === id)?.remoteRoot);
    if (folders.some(isRemotePath)) setServersShown(true);
  }, [shownFolders]);
  const workspaceChanged = useCallback(() => { capture(); watchBinding.current?.check(); followServers(); }, [capture, followServers]);
  // The root can change without a tab.
  useEffect(followServers, [followServers, projects.toolbar.selectedId, projects.remoteRoot]);
  const transferTarget = useCallback((x: number, y: number) => {
    if (document.querySelector('dialog[open]') || composing.current || !Number.isFinite(x) || !Number.isFinite(y)) return null;
    const list = document.elementFromPoint(x, y)?.closest('.file-list');
    const pane = list?.closest<HTMLElement>('[data-pane]');
    return pane ? panes.current[Number(pane.dataset.pane)]?.transferTarget?.() ?? null : null;
  }, []);
  const shownNow = (pane = Math.min(active.current ?? 0, layout - 1)) => ({ pane, mark: panes.current[pane]?.selectionMark?.() });
  const copyStarted = (job: StartedCopy, destination: string, { pane, mark } = shownNow()) => {
    if (job.copyNames.length && mark && folderKey(mark.path) === folderKey(destination)) created.expect(job.id, { pane, mark, names: job.copyNames, renamed: false });
    else created.forget();
  };
  const renameStarted = (draft: FileActionDraft, name: string, id: string, { pane, mark } = shownNow()) => {
    const entryId = draft.selection?.entryIds[0];
    // Something else may be selected already, when a click elsewhere applied the name.
    if (mark && mark.path === draft.root && mark.selected.size === 1 && entryId !== undefined && mark.selected.has(entryId)) created.expect(id, { pane, mark, names: [name], renamed: true });
    else created.forget();
  };
  const rename = async (pane: number, draft: FileActionDraft, name: string) => {
    // A quick rename can be done, and its old name gone from the list, before its start is answered.
    const shown = shownNow(pane);
    const id = await fileActionNow(draft, name, projects.toolbar.selectedId);
    if (id !== null) renameStarted(draft, name, id, shown);
    operations.refresh();
    return id !== null;
  };
  // The core has done it when it answers: the lists are read again, and the item is selected unless something else is by then.
  const namingOnServer = ({ folder, old, pane: at }: Naming) => {
    const { pane, mark } = shownNow(at);
    const isShown = mark?.path === folder && (old === undefined || (mark.selected.size === 1 && mark.selected.has(entryIdForName(old, folder))));
    return (name: string) => {
      const id = crypto.randomUUID();
      if (mark && isShown) created.expect(id, { pane, mark, names: [name], renamed: old !== undefined }); else created.forget();
      operationDone([{ id, succeeded: true }]);
    };
  };
  const transfer = useFileTransfer(projects.toolbar.selectedId, changeFileAction, transferTarget, operations.refresh,
    () => { const shown = shownNow(); return (job, destination) => copyStarted(job, destination, shown); }, namingOnServer, projects.busy);
  /** The folder of this PC that is shown beside `pane`, as the comparison of two panes takes it. */
  const besideFolder = (pane: number) => {
    const pair = comparePair(pane, previousActive.current, layout);
    const folder = pair && panes.current[pair[1]]?.folder?.();
    return folder && !isRemotePath(folder) ? folder : null;
  };
  useEffect(() => { if (desktop && projects.ready && projects.available) void favorites.reload(); }, [projects.ready, projects.available, favorites.reload]);
  const importNative = useRef(transfer.importNative);
  importNative.current = transfer.importNative;
  useEffect(() => {
    if (!desktop) return;
    let disposed = false;
    const unlisten: (() => void)[] = [];
    const bind = (name: string, drop = false) => listen<{ paths?: string[]; position?: { x: number; y: number } }>(name, event => {
      if (disposed) return;
      const payload = nativeDrop(event.payload, window.devicePixelRatio, drop);
      if (!payload) { clearDropFeedback(); return; }
      const { x, y, paths } = payload;
      const target = transferTarget(x, y);
      if (!target) { clearDropFeedback(); return; }
      if (drop) { clearDropFeedback(); if (Array.isArray(paths)) importNative.current(target, paths); }
      else showDropFeedback(x, y, 'copy');
    }).then(stop => { if (disposed) stop(); else unlisten.push(stop); });
    void Promise.all([bind('tauri://drag-enter'), bind('tauri://drag-over'), bind('tauri://drag-drop', true),
      listen('tauri://drag-leave', () => { if (!disposed) clearDropFeedback(); }).then(stop => { if (disposed) stop(); else unlisten.push(stop); })])
      .catch(() => { clearDropFeedback(); /* Keyboard/menu paste remains available. */ });
    return () => { disposed = true; unlisten.forEach(stop => stop()); clearDropFeedback(); };
  }, [transferTarget]);
  useEffect(() => { clearDropFeedback(); }, [projects.toolbar.selectedId, projects.busy, transfer.busy, fileAction]);
  const changeShellMenuPending = useCallback((at: { x: number; y: number } | null) => {
    shellMenuBusySeen.current = false; shellMenuRequestedAt.current = at ? performance.now() : null; setShellMenuPending(at);
  }, []);
  useEffect(() => {
    if (transfer.busy) shellMenuBusySeen.current = true;
    else if (shellMenuBusySeen.current) { shellMenuBusySeen.current = false; setShellMenuPending(null); }
  }, [transfer.busy]);
  useEffect(() => {
    if (!shellMenuPending) return;
    const timer = window.setTimeout(() => setShellMenuPending(null), 10_000);
    return () => window.clearTimeout(timer);
  }, [shellMenuPending]);
  useEffect(() => {
    if (!desktop) return;
    const binding = bindShellMenuPhase(listen, phase => {
      if (phase === 'preparing') return;
      const requestedAt = shellMenuRequestedAt.current;
      shellMenuRequestedAt.current = null;
      // Read at log time, so turning diagnostics on or off applies without a reload.
      if (phase === 'tracking' && requestedAt !== null && readPreference('diagnostics')) {
        console.info(`[diagnostics] Windows menu: request to tracking ${(performance.now() - requestedAt).toFixed(1)} ms`);
      }
      setShellMenuPending(null);
    });
    return () => binding.dispose();
  }, []);
  // Once per run, for users of the Windows menu: build one in the background
  // after the first listing and 3 s without input, so the next opens sooner.
  useEffect(() => {
    if (!desktop || !listed || shellMenuWarmed.current) return;
    let timer = 0;
    const restart = () => { window.clearTimeout(timer); timer = window.setTimeout(warm, SHELL_MENU_WARM_IDLE_MS); };
    const stop = () => { window.clearTimeout(timer); for (const type of SHELL_MENU_WARM_INPUTS) window.removeEventListener(type, restart, true); };
    const warm = () => {
      stop(); shellMenuWarmed.current = true;
      if (readPreference('shellMenuUsed')) void warmShellMenu().catch(() => { /* Only a speed-up: the menu still opens cold. */ });
    };
    for (const type of SHELL_MENU_WARM_INPUTS) window.addEventListener(type, restart, { capture: true, passive: true });
    restart();
    return stop;
  }, [listed]);
  const refreshBusy = useRef(false);
  const watchEnabled = useRef(false);
  const [watchFailed, setWatchFailed] = useState(false);
  const closing = operations.state !== null && operations.state.closeState !== 'open';
  const openPalette = (mode: PaletteMode = 'go') => {
    if (!projects.ready || projects.busy || closing || composing.current || document.querySelector('dialog[open]')) return;
    const now = panes.current.map(pane => pane?.snapshot()), activeNow = Math.min(active.current ?? 0, layout - 1);
    const findRoot = desktop ? searchRoot(uiRoot, panes.current[activeNow]?.folder?.() ?? '', projectsShown ? projects.rootPath : undefined) : null;
    setPalette({ mode, findRoot, items: onServers => paletteItems(projects.toolbar.projects, now, [...favorites.here, ...onServers], activeNow, layout,
      { on: compare !== null, available: layout >= 2 }, desktop ? { on: treeShown } : undefined, desktop && REMOTE_SERVERS) });
  };
  const paletteOpen = useRef(openPalette); paletteOpen.current = openPalette;
  // Turns "compare two panes" on for the active pane and one other visible pane, or off.
  const toggleCompare = () => {
    if (compare) { stopCompare(); return; }
    if (!projects.ready || projects.busy || closing) return;
    const pair = comparePair(Math.min(active.current ?? 0, layout - 1), previousActive.current, layout);
    if (!pair) return;
    compareRunner.current?.dispose();
    const runner = new CompareRunner(() => [panes.current[pair[0]]?.compareSource?.() ?? null, panes.current[pair[1]]?.compareSource?.() ?? null],
      result => setCompare(current => current && current.panes === pair ? { panes: pair, result } : current));
    compareRunner.current = runner;
    // The two panes report their listings once they are drawn as compared; that first report starts the reading.
    setCompare({ panes: pair, result: runner.result });
  };
  const treeFocus = useRef(false);
  const compareToggle = useRef(toggleCompare); compareToggle.current = toggleCompare;
  // Shows the window's folder tree with the keyboard focus in it, or hides it and gives the focus back to the active pane.
  const toggleTree = () => {
    if (!desktop || !projects.ready || projects.busy || closing) return;
    const focused = document.activeElement?.closest('.folder-tree') !== null;
    folderTrees.toggle(WINDOW_TREE);
    if (!treeShown) treeFocus.current = true;
    else if (focused) panes.current[Math.min(active.current ?? 0, layout - 1)]?.focusList?.();
  };
  const treeToggle = useRef(toggleTree); treeToggle.current = toggleTree;
  const runPalette = (action: PaletteAction) => {
    if (projects.busy || closing) return;
    const pane = panes.current[Math.min(active.current ?? 0, layout - 1)];
    if (action.kind === 'project') { projects.toolbar.onSelect(action.id); return; }
    if (action.kind === 'tab') {
      if (action.pane >= layout) setLayout(action.pane < 2 ? 2 : 4);
      setActive(action.pane); panes.current[action.pane]?.selectTab?.(action.id); return;
    }
    if (action.kind === 'folder') { pane?.openFolder?.(action.path); return; }
    if (action.kind === 'reveal') { pane?.reveal?.(action.path, action.entryId); return; }
    if (action.command === 'compare') { toggleCompare(); return; }
    if (action.command === 'tree') { toggleTree(); return; }
    if (action.command === 'add-server') { setAddingServer(true); return; }
    if (action.command === 'protect') pane?.protectTab?.();
    else pane?.shortcut(action.command);
  };
  refreshBusy.current = !projects.ready || projects.busy || transfer.busy || closing;
  useEffect(() => { created.release(); }, [created, projects.ready, projects.busy, transfer.busy, closing]);
  const incrementalWatch = usePreference('incrementalWatch');
  const watchOn = projects.ready && !projects.busy && !closing;
  watchEnabled.current = watchOn;
  useEffect(() => {
    if (!desktop) return;
    const binding = bindWatchRefresh(() => panes.current, () => watchEnabled.current,
      () => !refreshBusy.current && !composing.current && !document.hidden && !document.querySelector('dialog[open]'),
      pollWatch, () => { watchFailedRef.current = true; setWatchFailed(true); },
      { mode: startup.push?.watch ? 'push' : 'poll', listen: startup.push?.watch ? pushListen : undefined,
        busyRefreshMs: incrementalWatch ? WATCH_SYNC_BUSY_MS : undefined, own: path => ownChanges.covers(path) });
    watchBinding.current = binding;
    return () => { binding.dispose(); watchBinding.current = null; };
    // The binding is made again when the setting changes, so its busy interval follows it.
    // Toggling re-reads nothing: the paths are already watched, so no admission read follows. A list that is
    // already open starts to apply changes item by item after its next full read; its first change is read in full once.
  }, [incrementalWatch]);
  // The layout shows or hides panes and watching pauses while a project loads or the app closes.
  useEffect(() => { watchBinding.current?.check(); }, [layout, watchOn]);
  useEffect(() => {
    if (!desktop) return;
    const binding = bindFocusRefresh(window, document, () => refreshFiles('unwatched'), () => !refreshBusy.current && !composing.current && !document.querySelector('dialog[open]'));
    focusRefresh.current = binding;
    return () => { binding.dispose(); focusRefresh.current = null; };
  }, [refreshFiles]);
  useEffect(() => { focusRefresh.current?.resume(); }, [projects.ready, projects.busy, transfer.busy, closing, fileAction]);
  useEffect(() => { projects.capture(); }, [layout, columns, rows, tallSide, projects.capture]);
  useEffect(() => { changeFileAction(null); setProjectAction(null); }, [projects.toolbar.selectedId, changeFileAction]);
  // A comparison ends by itself when the project changes or the layout hides one of its two panes.
  useEffect(() => { stopCompare(); }, [projects.toolbar.selectedId, stopCompare]);
  useEffect(() => { if (compare && compare.panes.some(pane => pane >= layout)) stopCompare(); }, [layout, compare, stopCompare]);
  const project = selectedProject(projects.toolbar);
  // The native title bar names the open project; without one it shows the app name alone.
  // It is told once the projects are loaded, and again whenever the open project or its name changes.
  const projectName = project?.name ?? null;
  const projectsReady = projects.ready;
  useEffect(() => { if (desktop && projectsReady) void setWindowProject(projectName); }, [projectName, projectsReady]);
  // Read the installed programs as soon as the app is up, so that the first right-click menu has them.
  useEffect(() => {
    if (desktop && projectsReady) void knownMenuPrograms().catch(() => { /* The first menu asks again. */ });
  }, [projectsReady]);
  // What was saved in files from servers and is not there yet, since the run before.
  useEffect(() => {
    if (desktop && REMOTE_SERVERS && projectsReady) void remoteEdits.look().catch(() => { /* It is still there at the next start. */ });
  }, [projectsReady]);
  useEffect(() => {
    if (!desktop) return;
    let current = true;
    void releaseInfo().then(info => { if (current) setRelease(info); });
    return () => { current = false; };
  }, []);
  // The selected project's color is the accent of the whole window; none follows the Windows accent color.
  useEffect(() => { applyAccent(project?.color); }, [project?.color]);
  useEffect(() => {
    const frame = requestAnimationFrame(() => performance.mark('projectpane-ui-ready'));
    return () => cancelAnimationFrame(frame);
  }, []);
  useEffect(() => {
    const guard = new ImeShortcutGuard();
    const captureKeydown = (event: KeyboardEvent) => {
      if (guard.shouldSuppress(event, composing.current)) { event.preventDefault(); return; }
      // The project toolbar isolates its own keyboard events. Only the window's own
      // commands cross that boundary: the palette in either mode, "compare two
      // panes" and the folder tree. Dialogs and IME still own input.
      const shortcut = paneShortcut(event, composing.current);
      if ((shortcut === 'palette' || shortcut === 'find-files' || shortcut === 'compare' || shortcut === 'tree') && !document.querySelector('dialog[open]')) {
        event.preventDefault();
        if (event.repeat) return;
        if (shortcut === 'compare') compareToggle.current(); else if (shortcut === 'tree') treeToggle.current(); else paletteOpen.current(shortcut === 'palette' ? 'go' : 'find');
      }
    };
    const keyup = (event: KeyboardEvent) => { guard.keyup(event.code); };
    const reset = () => { composing.current = false; guard.reset(); };
    window.addEventListener('keydown', captureKeydown, true);
    window.addEventListener('keyup', keyup, true);
    window.addEventListener('blur', reset);
    return () => {
      window.removeEventListener('keydown', captureKeydown, true);
      window.removeEventListener('keyup', keyup, true);
      window.removeEventListener('blur', reset);
    };
  }, []);
  useEffect(() => {
    const keydown = (event: KeyboardEvent) => {
      const shortcut = paneShortcut(event, composing.current);
      if (!shortcut || event.defaultPrevented || projects.busy) return;
      if (document.querySelector('dialog[open]')) return;
      const target = panes.current[targetPane(active.current, shortcut, layout)];
      if (!target) return;
      if (target.shortcut(shortcut)) event.preventDefault();
    };
    window.addEventListener('keydown', keydown);
    return () => {
      window.removeEventListener('keydown', keydown);
    };
  }, [layout, projects.busy]);

  // The mouse binding lives for the whole app; read the busy state through a ref.
  const projectsBusy = useRef(projects.busy);
  projectsBusy.current = projects.busy;
  useEffect(() => {
    const binding = bindMouseNavigation(window, document, (pane, delta) => panes.current[pane ?? active.current ?? 0]?.shortcut(delta < 0 ? 'back' : 'forward'),
      () => !projectsBusy.current && !document.querySelector('dialog[open]'));
    return () => binding.dispose();
  }, []);

  const changeLayout = (count: LayoutCount, side: TallSide = tallSide) => {
    setTallSide(side);
    // A pane that comes for the first time and shows no folder begins at the root. This PC can be where the person has gone.
    if (uiRoot) for (let index = Math.max(layout, panesShown.current); index < count; index++) panes.current[index]?.initializeRoot?.(uiRoot);
    panesShown.current = Math.max(panesShown.current, count);
    setLayout(count);
    if (active.current !== null && active.current >= count) {
      setActive(0);
      panes.current[0]?.focusAddress();
    }
  };

  const projectsShown = desktop && projects.available;
  const presetItems: FileMenuAction[] = ([['savePreset', t("프리셋 저장", "Save preset")], ['restorePreset', t("프리셋 복원", "Restore preset")], ['deletePreset', t("프리셋 삭제", "Delete preset")]] as const).map(([action, label]) => ({
    id: action, group: action === 'deletePreset' ? 'organize' : 'open', label, disabled: !projectActionAllowed(projects.toolbar, action),
    description: projectPresetMissing(projects.toolbar, action) ? t("저장된 프리셋이 없습니다", "No preset is saved") : undefined,
    run: () => setProjectAction(action),
  }));
  const jobsAttention = copyJobs.attention || operationJobs.attention;
  const updateLabel = update.available ? t("새 업데이트", "Update available") : t("업데이트 확인", "Check for updates");
  const moreItems: FileMenuAction[] = [
    // With one pane the item says in its own words why it cannot run: a disabled item shows no tooltip.
    { id: 'compare', group: 'organize', label: !compare && layout < 2 ? `${compareLabel(false)} (${t("패널 2개 이상 필요", "needs two panes")})` : compareLabel(compare !== null), shortcut: COMPARE_SHORTCUT, disabled: !compare && layout < 2,
      description: !compare && layout < 2 ? compareUnavailable() : t("두 패널에 보이는 폴더에서 서로 다른 항목을 표시합니다", "Marks the entries that differ between the folders shown in two panes"), run: toggleCompare },
    ...(desktop ? [{ id: 'tree', group: 'organize' as const, label: treeLabel(treeShown), shortcut: TREE_SHORTCUT, disabled: !projects.ready || projects.busy || closing, run: toggleTree } satisfies FileMenuAction] : []),
    ...(desktop ? [{ id: 'jobs', group: 'open' as const, label: t("작업 기록", "Jobs"), attention: jobsAttention, run: () => setShowJobs(true) }] : []),
    { id: 'settings', group: 'open', label: t("설정", "Settings"), run: () => setShowPreferences(true) },
    ...(desktop ? [{ id: 'favorites', group: 'open' as const, label: t("즐겨찾기 관리", "Manage favorites"), run: () => setShowFavorites(true) }] : []),
    { id: 'help', group: 'info', label: t("도움말", "Help"), run: () => setShowHelp(true) },
  ];
  const notices: StatusNotice[] = [
    ...(startup.error ? [{ id: 'startup-error', role: 'alert' as const, text: t("시작 경로를 적용하지 못했습니다. --folder 옵션을 확인하거나 경로를 직접 입력하세요.", "The startup path could not be applied. Check the --folder option or enter a path.") }] : []),
    ...startup.warnings.map(warning => ({ id: `startup-${warning}`, role: 'alert' as const, text: warningMessages()[warning] })),
    ...(watchFailed ? [{ id: 'watch', role: 'status' as const, text: t("자동 갱신을 사용할 수 없습니다. F5 또는 앱으로 돌아와 목록을 갱신하세요.", "Automatic refresh is unavailable. Press F5 or return to the app to refresh.") }] : []),
    ...(desktop && projects.ready && !projects.available ? [{ id: 'projects-unavailable', role: 'status' as const, text: t("프로젝트 저장 서비스를 사용할 수 없습니다. ", "Project storage is unavailable. ").trim(),
      action: { label: t("프로젝트 다시 시도", "Retry project storage"), run: projects.toolbar.onRetry } }] : []),
    ...(projectsShown && projects.toolbar.error ? [{ id: 'project-error', role: 'alert' as const, text: projects.toolbar.error, sticky: true,
      action: { label: t("다시 시도", "Retry"), run: projects.toolbar.onRetry, disabled: Boolean(projects.toolbar.saving) || Boolean(projects.toolbar.readOnly) || projects.toolbar.capabilities?.retry === false } }] : []),
    ...(projects.warnings.length > 0 ? [{ id: 'project-warnings', role: 'alert' as const, text: t("저장된 상태를 복구하거나 일부 상태를 적용하지 못했습니다. ", "The saved state was recovered or could not be fully applied. ") + (projects.toolbar.readOnly ? t("원본 보호를 위해 저장을 차단했습니다.", "Saving is blocked to protect the original.") : t("현재 상태를 확인하세요.", "Please review the current state.")),
      ...(projects.toolbar.readOnly ? { sticky: true, action: { label: t("현재 상태를 새 프로젝트로 저장", "Save current state as a new project"), run: projects.recoverAsNew, disabled: projects.busy } } : {}) }]
      : projects.toolbar.readOnly ? [{ id: 'project-read-only', text: t("복구 상태 · 저장 차단됨", "Recovery mode · Saving disabled"), sticky: true,
        action: { label: t("현재 상태를 새 프로젝트로 저장", "Save current state as a new project"), run: projects.recoverAsNew, disabled: projects.busy } }] : []),
    ...(!projects.ready ? [{ id: 'projects-loading', role: 'status' as const, text: t("프로젝트 불러오는 중…", "Loading projects…"), sticky: true }] : []),
    ...(desktop && favorites.error ? [{ id: 'favorites-error', role: 'alert' as const, text: favorites.error,
      action: { label: t("즐겨찾기 다시 불러오기", "Reload favorites"), run: () => { void favorites.reload(); }, disabled: favorites.busy } }] : []),
    ...(desktop && transfer.error ? [{ id: 'transfer-error', role: 'alert' as const, text: transfer.error }] : []),
    ...(notStored ? [{ id: `password-${notStored}`, role: 'status' as const, text: t("접속했습니다. 입력한 비밀번호를 저장하지 못해 다음에 다시 묻습니다.", "Connected. The password could not be stored, so you will be asked again.") }] : []),
  ];
  const shownActive = Math.min(activePane, layout - 1);
  // A project switch leaves the screen as it is (inert, nothing greyed out) until the next project is shown.
  const shownBusy = projects.busy && !projects.switching;
  // The status bar and Settings show the same text: the version and, for a released build, its date.
  const versionText = release ? releaseText(release) : update.currentVersion ?? packageVersion;
  const findLabel = t("프로젝트, 폴더, 명령 찾기", "Find projects, folders, commands");

  return <FavoritesContext.Provider value={favorites}><main data-switching={projects.switching || undefined} onCompositionStartCapture={() => { composing.current = true; }} onCompositionEndCapture={() => { composing.current = false; }}
    onDragOver={event => { if (event.dataTransfer.types.includes('Files')) event.preventDefault(); }} onDrop={event => event.preventDefault()}>
    {shellMenuPending && <div className="shell-menu-pending" role="status" style={{ left: shellMenuPending.x, top: shellMenuPending.y }}>{t("Windows 메뉴 준비 중…", "Preparing the Windows menu…")}</div>}
    {desktop && <OperationCloseDialog updating={updatePreparing} showResults={() => setUnclear(count => count + 1)} showEdits={() => remoteEdits.show({ list: true })} />}
    {addingServer && <ServerDialog close={() => setAddingServer(false)} />}
    {desktop && REMOTE_SERVERS && <EditDialogs />}
    {desktop && REMOTE_SERVERS && <LoginDialog />}
    {showFavorites && <FavoritesDialog close={() => setShowFavorites(false)} />}
    {showPreferences && <PreferencesDialog close={() => setShowPreferences(false)} version={versionText} />}
    {showHelp && <HelpDialog close={() => setShowHelp(false)} />}
    {palette && <QuickPalette items={palette.items} mode={palette.mode} findRoot={palette.findRoot} dismiss={() => setPalette(null)} run={runPalette} notStored={passwordNotStored} />}
    {projectsShown && projectAction && <ProjectActionDialog key={`${projectAction}-${project?.id ?? ''}`} {...projects.toolbar} action={projectAction} close={() => setProjectAction(null)}
      serverFolders={() => [...new Set(shownFolders().filter(isRemotePath))]} notStored={passwordNotStored} />}
    {desktop && <UpdateControl ready={projects.ready} persisted={Boolean(projects.toolbar.selectedId) && !projects.toolbar.readOnly} readOnly={Boolean(projects.toolbar.readOnly)} onPreparing={setUpdatePreparing}
      open={showUpdate} close={closeUpdate} onSummary={setUpdate} />}
    {/* One row, which is also the window's title bar: project tabs on the left; the pane map, layout presets, search,
        updates and the rest on the right, then the window buttons. Its empty parts drag the window. */}
    <header className="top-bar app-header" data-window-active={windowActive} {...(desktop ? DRAG_REGION : {})} onContextMenu={desktop ? titleBarContextMenu : undefined}>
      <h1 className="sr-only">ProjectPane</h1>
      {projectsShown ? <ProjectTabs {...projects.toolbar} onAction={setProjectAction} /> : <div className="project-bar" {...(desktop ? DRAG_REGION : {})} />}
      <div className="top-tools" {...(desktop ? DRAG_REGION : {})}>
        <div inert={projects.busy} className="pane-map layout-toolbar" role="group" aria-label={t("패널 분할", "Pane layout")}>
          {PANE_MAP.map(choice => { const label = choice.layout === 3 ? (choice.side === 'left' ? t("3패널 (긴 패널 왼쪽)", "3 panes (tall left)") : t("3패널 (긴 패널 오른쪽)", "3 panes (tall right)"))
            : t('{count}패널', choice.layout === 1 ? '{count} pane' : '{count} panes', { count: choice.layout });
            return <button type="button" key={`${choice.layout}${choice.side ?? ''}`} aria-label={label} title={label} aria-pressed={layout === choice.layout && (choice.side === null || tallSide === choice.side)}
              onClick={() => choice.side ? changeLayout(3, choice.side) : changeLayout(choice.layout)}>
              {/* A picture of the layout itself, so the control needs no text at any width. */}
              <span className="pane-map-picture" data-layout={`${choice.layout}${choice.side ?? ''}`} aria-hidden="true">{Array.from({ length: choice.cells }, (_, index) => <i key={index} />)}</span></button>; })}
        </div>
        {projectsShown && <MenuButton className="tool-button" label={t("프리셋", "Preset")} title={t("프리셋 · 저장, 복원, 삭제", "Preset · Save, restore or delete")} items={presetItems}>{t("프리셋", "Preset")}<ChevronDownIcon className="tool-button__chevron" /></MenuButton>}
        <button type="button" className="tool-button find-button" disabled={!projects.ready || shownBusy || closing} aria-label={`${findLabel} · Ctrl+Shift+P`} aria-keyshortcuts="Control+Shift+P"
          title={t("프로젝트·탭·즐겨찾기·최근 폴더·명령 (Ctrl+Shift+P)", "Projects, tabs, favorites, recent folders and commands (Ctrl+Shift+P)")} onClick={() => openPalette()}>
          <SearchIcon /><span className="find-button__label">{findLabel}</span><kbd>Ctrl+Shift+P</kbd></button>
        {desktop && <button type="button" className="icon-button update-button" aria-label={updateLabel} title={updateLabel} aria-haspopup="dialog" onClick={() => setShowUpdate(true)}>
          <UpdateIcon />{update.available && <span className="attention-dot" aria-hidden="true" />}</button>}
        <JobsPanel open={showJobs} close={closeJobs} empty={!copyJobs.present && !operationJobs.present} button={<>
          <MenuButton className="icon-button more-button" label={t("더 보기", "More")} title={jobsAttention ? t("더 보기 · 진행 중이거나 확인이 필요한 작업이 있습니다", "More · A job is running or needs review") : t("더 보기", "More")} describedBy="jobs-state" items={moreItems} align="end">
            <MoreIcon />{jobsAttention && <span className="attention-dot" aria-hidden="true" />}</MenuButton>
          <span id="jobs-state" className="sr-only">{jobsAttention ? t("진행 중이거나 확인이 필요한 작업이 있습니다.", "A job is running or needs review.") : ''}</span></>}>
          {desktop && <CopyJobTray revision={transfer.copyRevision} servers={serversShown} unclear={unclear} refresh={copyJobsDone} push={startup.push?.copyJobs === true} onState={setCopyJobs} />}
          {desktop && <OperationTray state={operations.state} unavailable={operations.error || operations.state?.closeState === 'blocked'} refresh={operations.refresh} onState={setOperationJobs} />}
        </JobsPanel>
      </div>
      {desktop && <WindowControls />}
    </header>
    {fileAction && ('ask' in fileAction ? <ServerActionDialog action={fileAction} close={() => changeFileAction(null)} servers={transfer.servers} /> : fileAction.kind === 'recycle' || fileAction.kind === 'delete'
      ? <DeleteDialog draft={fileAction} mode={fileAction.kind === 'recycle' ? 'recycle' : 'permanent'} projectId={projects.toolbar.selectedId} close={() => changeFileAction(null)} submitted={() => transfer.submitted(fileAction)} />
      : <FileActionDialog draft={fileAction} projectId={projects.toolbar.selectedId} close={() => changeFileAction(null)} renamed={renameStarted} submitted={(draft, copy) => { if (copy) copyStarted(copy.job, copy.destination); transfer.submitted(draft); operations.refresh(); }} />)}
    <div className="explorer-workspace" id="project-workspace" role={projectsShown ? 'tabpanel' : undefined} aria-label={t("현재 프로젝트 탐색기", "Current project explorer")} data-tree={treeShown || undefined}>
    {treeShown && <div className="tree-side" inert={projects.busy}>
      <PaneFolderTree key={windowTree.id} id={windowTree.id} width={windowTree.width} pane={shownActive} targets={treeTargets} projectRoot={uiRoot} projectName={project?.name}
        paused={projects.busy} takeFocus={treeFocus} open={path => panes.current[shownActive]?.showFolder?.(path)} close={toggleTree} notStored={passwordNotStored} />
      <Splitter axis="columns" value={windowTree.width} change={width => folderTrees.resize(windowTree.id, width)}
        pixels={{ min: TREE_MIN_WIDTH, max: TREE_MAX_WIDTH, label: t("폴더 트리 폭", "Folder tree width") }} />
    </div>}
    <div inert={projects.busy} className={`panes layout-${layout}${layout === 3 ? ` tall-${tallSide}` : ''}`} style={{ gridTemplateColumns: layout === 1 ? 'minmax(0, 1fr)' : `minmax(0, ${columns}fr) var(--pane-gap) minmax(0, ${100 - columns}fr)`, gridTemplateRows: layout >= 3 ? `minmax(min-content, ${rows}fr) var(--pane-gap) minmax(min-content, ${100 - rows}fr)` : 'minmax(min-content, 1fr)' }}>
      {projects.ready && [0, 1, 2, 3].map(pane => <ExplorerPane key={pane} pane={pane} visible={pane < layout} active={pane === shownActive} initialPath={projects.homeRoot ? '' : uiRoot ?? startup.folders[pane]} projectRoot={uiRoot} homeRoot={projects.homeRoot} projectName={project?.name}
        restored={restored?.[pane]} onWorkspaceChange={workspaceChanged} fileActionsAvailable={operations.available && !shownBusy} serverActionsAvailable={!shownBusy} beside={() => besideFolder(pane)} onFileAction={changeFileAction} onRename={(draft, name) => rename(pane, draft, name)} transfer={transfer} onShellMenuPending={changeShellMenuPending} onListingComplete={listingComplete} onReload={paneReloaded} onWatchRead={paneWatchRead} onTreeTarget={treeShown ? treeTargets.report : undefined}
        compare={compare && compare.panes.includes(pane) ? { other: compare.panes[compare.panes[0] === pane ? 1 : 0], status: compare.result.status, marks: compare.result.marks[compare.panes[0] === pane ? 0 : 1], changed: compareChanged, off: stopCompare } : undefined}
        ref={handle => { panes.current[pane] = handle; }} activate={() => { if (active.current !== pane) setActive(pane); projects.capture(); }} />)}
      {layout > 1 && <Splitter axis="columns" value={columns} change={setColumns} />}
      {layout >= 3 && <Splitter axis="rows" value={rows} change={setRows} />}
    </div>
    </div>
    <StatusBar notices={notices} running={copyJobs.running} version={versionText}
      saveStatus={projectsShown ? { title: projects.toolbar.saveStatusText,
        text: (projects.toolbar.saving ? t("저장 중…", "Saving…") : projects.toolbar.error ? t("저장 실패", "Save failed") : projects.toolbar.saveStatusText ?? t("저장 상태 없음", "No save status")) + (projects.toolbar.readOnly ? t(" · 읽기 전용", " · Read-only") : '') } : null}>
      {desktop && <div className="transfer-status" role="status">{transfer.busy ? (transfer.stage ?? t("파일 요청 처리 중…", "Processing file request…")) : [transfer.notice, recordStatus(transfer.clipboard)].filter(Boolean).join(' · ')}</div>}
      {desktop && transfer.canCancelPreparing && <button type="button" className="text-button" onClick={transfer.cancelPreparing}>{t("항목 수집 취소", "Cancel collection")}</button>}
      {desktop && REMOTE_SERVERS && <EditsButton />}
    </StatusBar>
  </main></FavoritesContext.Provider>;
}
