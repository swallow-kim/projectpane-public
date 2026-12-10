import { locale, t, useLanguage } from '../shared/i18n';
import { LanguageControl } from '../shared/LanguageControl';
import { CopyJobTray } from '../features/operations/CopyJobTray';
import { useCallback, useEffect, useRef, useState } from 'react';
import { LayoutPanelLeft } from 'lucide-react';
import { Splitter, type LayoutCount } from './Splitter';
import { ExplorerPane, type PaneHandle } from '../features/explorer/ExplorerPane';
import { paneShortcut, targetPane } from '../features/explorer/shortcuts';
import { ImeShortcutGuard } from '../features/explorer/ime-shortcut-guard';
import { desktop } from '../shared/ipc';
import type { StartupConfig } from '../shared/startup';
import { ProjectToolbar } from '../features/projects/ProjectToolbar';
import { useProjectWorkspace } from '../features/projects/use-project-workspace';
import { captureWorkspace, restoreWorkspace } from '../features/projects/workspace-adapter';
import type { PaneState } from '../features/explorer/navigation';
import type { TallSide } from '../shared/projects';
import { OperationCloseDialog } from '../features/operations/OperationCloseDialog';
import { FileActionDialog } from '../features/operations/FileActionDialog';
import { DeleteDialog } from '../features/operations/DeleteDialog';
import { OperationTray } from '../features/operations/OperationTray';
import { useOperationState } from '../features/operations/use-operation-state';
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
import { FavoritesContext, useFavoritesStore } from '../features/favorites/use-favorites';
import { FavoritesDialog } from '../features/favorites/FavoritesDialog';
import { PreferencesDialog } from './PreferencesDialog';
import { QuickPalette } from '../features/navigation/QuickPalette';
import { paletteItems, type PaletteItem, type PaletteAction } from '../features/navigation/palette';
import { UpdateControl } from '../features/updates/UpdateControl';
import { warmShellMenu } from '../features/operations/operation-client';
import { readPreference, usePreference } from '../shared/preferences';
import type { ClipboardRecord } from '../features/operations/clipboard-record';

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
  return record.windows.kind === 'written'
    ? t('복사 {count}개 · Ctrl+V로 붙여넣기 (탐색기에서도 가능)', '{count} items copied · Ctrl+V to paste (also in File Explorer)', { count })
    : t('복사 {count}개 · 앱 안에서만 Ctrl+V (Windows 클립보드에 없음)', '{count} items copied · Ctrl+V in the app only (not on the Windows clipboard)', { count });
}

const pushListen: PushListen = (event, handler) => listen(event, () => handler());

export function App({ startup }: { readonly startup: StartupConfig }) {
  useLanguage();
  const favorites = useFavoritesStore();
  const [showFavorites, setShowFavorites] = useState(false);
  const [showPreferences, setShowPreferences] = useState(false);
  const [updatePreparing, setUpdatePreparing] = useState(false);
  const [shellMenuPending, setShellMenuPending] = useState<{ x: number; y: number } | null>(null);
  const shellMenuBusySeen = useRef(false);
  const shellMenuRequestedAt = useRef<number | null>(null);
  const shellMenuWarmed = useRef(false);
  const [listed, setListed] = useState(false);
  const listingComplete = useCallback(() => setListed(true), []);
  const [palette, setPalette] = useState<readonly PaletteItem[] | null>(null);
  const panes = useRef<Array<PaneHandle | null>>([]);
  const active = useRef<number | null>(null);
  const composing = useRef(false);
  const [layout, setLayout] = useState<LayoutCount>(4);
  const [columns, setColumns] = useState(50);
  const [rows, setRows] = useState(50);
  // Which column holds the tall pane (pane 0) of the three-pane layout.
  const [tallSide, setTallSide] = useState<TallSide>('left');
  const [fileAction, setFileAction] = useState<FileActionDraft | null>(null);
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
  const operationDone = useCallback(() => { watchBinding.current?.expedite(); refreshFiles('unwatched'); }, [refreshFiles]);
  const paneWatchRead = useCallback((pane: number, result: Parameters<NonNullable<typeof watchBinding.current>['track']>[1]) => { watchBinding.current?.track(pane, result); }, []);
  const paneReloaded = useCallback((pane: number) => { watchBinding.current?.reloaded(pane); }, []);
  const changeFileAction = useCallback((draft: FileActionDraft | null) => {
    fileActionOpen.current = draft !== null;
    setFileAction(draft);
    if (!draft && pendingRefresh.current) refreshFiles(pendingRefresh.current);
  }, [refreshFiles]);
  const operations = useOperationState(operationDone, startup.push?.operations === true);
  const [restored, setRestored] = useState<readonly PaneState[] | undefined>();
  const projects = useProjectWorkspace(startup, root => captureWorkspace(root,
    { layout, columns, rows, tallSide, activePane: Math.min(active.current ?? 0, layout - 1) }, panes.current), loaded => {
    if (!loaded) return;
    const next = restoreWorkspace(loaded.project.rootPath, loaded.workspace);
    active.current = next.activePane; setLayout(next.layout); setColumns(next.columns); setRows(next.rows); setTallSide(next.tallSide);
    setRestored(next.panes);
    next.panes.forEach((state, index) => panes.current[index]?.restore(state));
  }, favorites.flush);
  const { capture } = projects;
  // A pane's folder or tab changed, so its watch target may have too.
  const workspaceChanged = useCallback(() => { capture(); watchBinding.current?.check(); }, [capture]);
  const transferTarget = useCallback((x: number, y: number) => {
    if (document.querySelector('dialog[open]') || composing.current || !Number.isFinite(x) || !Number.isFinite(y)) return null;
    const list = document.elementFromPoint(x, y)?.closest('.file-list');
    const pane = list?.closest<HTMLElement>('[data-pane]');
    return pane ? panes.current[Number(pane.dataset.pane)]?.transferTarget?.() ?? null : null;
  }, []);
  const transfer = useFileTransfer(projects.toolbar.selectedId, changeFileAction, transferTarget, operations.refresh);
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
  const openPalette = () => {
    if (!projects.ready || projects.busy || closing || composing.current || document.querySelector('dialog[open]')) return;
    setPalette(paletteItems(projects.toolbar.projects, panes.current.map(pane => pane?.snapshot()), favorites.folders, Math.min(active.current ?? 0, layout - 1), layout));
  };
  const paletteOpen = useRef(openPalette); paletteOpen.current = openPalette;
  const runPalette = (action: PaletteAction) => {
    if (projects.busy || closing) return;
    const pane = panes.current[Math.min(active.current ?? 0, layout - 1)];
    if (action.kind === 'project') { projects.toolbar.onSelect(action.id); return; }
    if (action.kind === 'tab') {
      if (action.pane >= layout) setLayout(action.pane < 2 ? 2 : 4);
      active.current = action.pane; panes.current[action.pane]?.selectTab?.(action.id); return;
    }
    if (action.kind === 'folder') { pane?.openFolder?.(action.path); return; }
    if (action.command === 'protect') pane?.protectTab?.();
    else pane?.shortcut(action.command);
  };
  refreshBusy.current = !projects.ready || projects.busy || transfer.busy || closing;
  const incrementalWatch = usePreference('incrementalWatch');
  const watchOn = projects.ready && !projects.busy && !closing;
  watchEnabled.current = watchOn;
  useEffect(() => {
    if (!desktop) return;
    const binding = bindWatchRefresh(() => panes.current, () => watchEnabled.current,
      () => !refreshBusy.current && !composing.current && !document.hidden && !document.querySelector('dialog[open]'),
      pollWatch, () => { watchFailedRef.current = true; setWatchFailed(true); },
      { mode: startup.push?.watch ? 'push' : 'poll', listen: startup.push?.watch ? pushListen : undefined,
        busyRefreshMs: incrementalWatch ? WATCH_SYNC_BUSY_MS : undefined });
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
  useEffect(() => { changeFileAction(null); }, [projects.toolbar.selectedId, changeFileAction]);
  useEffect(() => {
    const frame = requestAnimationFrame(() => performance.mark('projectpane-ui-ready'));
    return () => cancelAnimationFrame(frame);
  }, []);
  useEffect(() => {
    const guard = new ImeShortcutGuard();
    const captureKeydown = (event: KeyboardEvent) => {
      if (guard.shouldSuppress(event, composing.current)) { event.preventDefault(); return; }
      // The project toolbar isolates its own keyboard events. Only the global
      // palette command crosses that boundary; dialogs and IME still own input.
      if (paneShortcut(event, composing.current) === 'palette' && !document.querySelector('dialog[open]')) {
        event.preventDefault(); if (!event.repeat) paletteOpen.current();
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
    if (count > layout && projects.rootPath) {
      for (let index = layout; index < count; index++) panes.current[index]?.initializeRoot?.(projects.rootPath);
    }
    setLayout(count);
    if (active.current !== null && active.current >= count) {
      active.current = 0;
      panes.current[0]?.focusAddress();
    }
  };

  return <FavoritesContext.Provider value={favorites}><main onCompositionStartCapture={() => { composing.current = true; }} onCompositionEndCapture={() => { composing.current = false; }}
    onDragOver={event => { if (event.dataTransfer.types.includes('Files')) event.preventDefault(); }} onDrop={event => event.preventDefault()}>
    {shellMenuPending && <div className="shell-menu-pending" role="status" style={{ left: shellMenuPending.x, top: shellMenuPending.y }}>{t("Windows 메뉴 준비 중…", "Preparing the Windows menu…")}</div>}
    {desktop && <OperationCloseDialog updating={updatePreparing} />}
    {showFavorites && <FavoritesDialog close={() => setShowFavorites(false)} />}
    {showPreferences && <PreferencesDialog close={() => setShowPreferences(false)} />}
    {palette && <QuickPalette items={palette} dismiss={() => setPalette(null)} run={runPalette} />}
    <header className="app-header"><h1>ProjectPane</h1>
      <LanguageControl />
      <button className="favorites-manage" onClick={() => setShowPreferences(true)}>{t("설정", "Settings")}</button>
      {desktop && <UpdateControl ready={projects.ready} persisted={Boolean(projects.toolbar.selectedId) && !projects.toolbar.readOnly} onPreparing={setUpdatePreparing} />}
      {desktop && <CopyJobTray revision={transfer.copyRevision} refresh={operationDone} push={startup.push?.copyJobs === true} />}
      {desktop && <OperationTray state={operations.state} unavailable={operations.error || operations.state?.closeState === 'blocked'} refresh={operations.refresh} />}
      <button className="favorites-manage" disabled={!projects.ready || projects.busy || closing} title={t("프로젝트·탭·즐겨찾기·최근 폴더·명령 (Ctrl+Shift+P)", "Projects, tabs, favorites, recent folders and commands (Ctrl+Shift+P)")} onClick={openPalette}>{t("빠른 이동", "Quick navigation")}</button>
      {desktop && <button className="favorites-manage" onClick={() => setShowFavorites(true)}>{t("즐겨찾기 관리", "Manage favorites")}</button>}
      <div inert={projects.busy} className="layout-toolbar" role="group" aria-label={t("패널 분할", "Pane layout")}>
        {([1, 2] as const).map(count => <button key={count} aria-pressed={layout === count} onClick={() => changeLayout(count)}>{t('{count}패널', count === 1 ? '{count} pane' : '{count} panes', { count })}</button>)}
        {/* The full label is the name and the tooltip; the picture stands for the side so the header stays on one row at the minimum width. */}
        {(['left', 'right'] as const).map(side => { const label = side === 'left' ? t("3패널 (긴 패널 왼쪽)", "3 panes (tall left)") : t("3패널 (긴 패널 오른쪽)", "3 panes (tall right)");
          return <button key={side} className="layout-three" aria-label={label} title={label} aria-pressed={layout === 3 && tallSide === side} onClick={() => changeLayout(3, side)}><span>{t('{count}패널', '{count} panes', { count: 3 })}</span><LayoutPanelLeft size={13} aria-hidden="true" data-tall-side={side} /></button>; })}
        <button aria-pressed={layout === 4} onClick={() => changeLayout(4)}>{t('{count}패널', '{count} panes', { count: 4 })}</button>
      </div>
      <details className="app-help"><summary>{t("도움말", "Help")}</summary><div>
        <p>{t("라이선스·제3자 고지와 MPL 소스 안내: 앱 실행 파일 옆 licenses 폴더. 설치형 기본 위치는 %LOCALAPPDATA%\\ProjectPane\\licenses입니다.", "Licenses, third-party notices and MPL source information are in the licenses folder beside the app. The default installed location is %LOCALAPPDATA%\\ProjectPane\\licenses.")}</p>
        <p>{t("복사·잘라내기·붙여넣기: Ctrl+C / X / V · 절대경로 복사: Ctrl+Shift+C · 잘라낸 항목은 앱 안에서만 붙여넣기 · 외부 끌기: 복사만", "Copy, cut, paste: Ctrl+C / X / V · Copy absolute path: Ctrl+Shift+C · Cut items paste only inside the app · External drag: copy only")}</p>
        <p>{t("WSL·네트워크는 복사, 파일 이동은 로컬 고정 드라이브를 지원합니다. 다른 드라이브의 폴더 이동은 로컬 NTFS의 일반 폴더에 한정합니다. 휴지통은 고정 드라이브의 파일과 폴더를 지원합니다.", "Copy is supported for WSL and network locations. File moves require local fixed drives. Cross-drive folder moves require regular folders on local NTFS drives. Recycling supports files and folders on fixed drives.")}</p>
        {!desktop && <p>{t("브라우저 합성 목록 시험 · 실제 파일 조회는 데스크톱 앱에서 실행하세요.", "Browser preview with synthetic files. Use the desktop app to browse actual files.")}</p>}
      </div></details>
    </header>
    {startup.error && <div className="notice" role="alert">{t("시작 경로를 적용하지 못했습니다. --folder 옵션을 확인하거나 경로를 직접 입력하세요.", "The startup path could not be applied. Check the --folder option or enter a path.")}</div>}
    {startup.warnings.map(warning => <div className="notice" role="alert" key={warning}>{warningMessages()[warning]}</div>)}
    {watchFailed && <div className="notice" role="status">{t("자동 갱신을 사용할 수 없습니다. F5 또는 앱으로 돌아와 목록을 갱신하세요.", "Automatic refresh is unavailable. Press F5 or return to the app to refresh.")}</div>}
    {desktop && projects.available && <ProjectToolbar {...projects.toolbar} />}
    {desktop && projects.ready && !projects.available && <div className="notice" role="status">{t("프로젝트 저장 서비스를 사용할 수 없습니다. ", "Project storage is unavailable. ")}<button onClick={projects.toolbar.onRetry}>{t("프로젝트 다시 시도", "Retry project storage")}</button></div>}
    {projects.toolbar.readOnly && <div className="notice"><button disabled={projects.busy} onClick={projects.recoverAsNew}>{t("현재 상태를 새 프로젝트로 저장", "Save current state as a new project")}</button></div>}
    {projects.warnings.length > 0 && <div className="notice" role="alert">{t("저장된 상태를 복구하거나 일부 상태를 적용하지 못했습니다. ", "The saved state was recovered or could not be fully applied. ")}{projects.toolbar.readOnly ? t("원본 보호를 위해 저장을 차단했습니다.", "Saving is blocked to protect the original.") : t("현재 상태를 확인하세요.", "Please review the current state.")}</div>}
    {!projects.ready && <div className="notice" role="status">{t("프로젝트 불러오는 중…", "Loading projects…")}</div>}
    {fileAction && (fileAction.kind === 'recycle' || fileAction.kind === 'delete'
      ? <DeleteDialog draft={fileAction} mode={fileAction.kind === 'recycle' ? 'recycle' : 'permanent'} projectId={projects.toolbar.selectedId} close={() => changeFileAction(null)} submitted={() => transfer.submitted(fileAction)} />
      : <FileActionDialog draft={fileAction} projectId={projects.toolbar.selectedId} close={() => changeFileAction(null)} submitted={draft => { transfer.submitted(draft); operations.refresh(); }} />)}
    <div className="explorer-workspace" id="project-workspace" role={desktop && projects.available ? 'tabpanel' : undefined} aria-label={t("현재 프로젝트 탐색기", "Current project explorer")}>
    <div inert={projects.busy} className={`panes layout-${layout}${layout === 3 ? ` tall-${tallSide}` : ''}`} style={{ gridTemplateColumns: layout === 1 ? 'minmax(0, 1fr)' : `minmax(0, ${columns}fr) 0px minmax(0, ${100 - columns}fr)`, gridTemplateRows: layout >= 3 ? `minmax(min-content, ${rows}fr) 0px minmax(min-content, ${100 - rows}fr)` : 'minmax(min-content, 1fr)' }}>
      {projects.ready && [0, 1, 2, 3].map(pane => <ExplorerPane key={pane} pane={pane} visible={pane < layout} initialPath={projects.rootPath ?? startup.folders[pane]} projectRoot={projects.rootPath}
        restored={restored?.[pane]} onWorkspaceChange={workspaceChanged} fileActionsAvailable={operations.available && !projects.busy} onFileAction={changeFileAction} transfer={transfer} onShellMenuPending={changeShellMenuPending} onListingComplete={listingComplete} onReload={paneReloaded} onWatchRead={paneWatchRead}
        ref={handle => { panes.current[pane] = handle; }} activate={() => { active.current = pane; projects.capture(); }} />)}
      {layout > 1 && <Splitter axis="columns" value={columns} change={setColumns} />}
      {layout >= 3 && <Splitter axis="rows" value={rows} change={setRows} />}
    </div>
    </div>
    {desktop && <div className="app-status">
      {favorites.error && <div className="notice" role="alert">{favorites.error} <button disabled={favorites.busy} onClick={() => void favorites.reload()}>{t("즐겨찾기 다시 불러오기", "Reload favorites")}</button></div>}
      <div className="transfer-status" role="status">{transfer.busy ? (transfer.stage ?? t("파일 요청 처리 중…", "Processing file request…")) : [transfer.notice, recordStatus(transfer.clipboard)].filter(Boolean).join(' · ') || t("준비됨", "Ready")}</div>
      {transfer.canCancelPreparing && <button onClick={transfer.cancelPreparing}>{t("항목 수집 취소", "Cancel collection")}</button>}
      {transfer.error && <div className="notice" role="alert">{transfer.error}</div>}

    </div>}
  </main></FavoritesContext.Provider>;
}
