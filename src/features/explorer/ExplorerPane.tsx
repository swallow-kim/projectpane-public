import { t, useLanguage, locale } from '../../shared/i18n';
import { Fragment, useCallback, useEffect, useLayoutEffect, useImperativeHandle, useRef, useState, useSyncExternalStore, type MouseEvent, type Ref } from 'react';
import { desktop } from '../../shared/ipc';
import { faultMessage, launchFaultMessage } from '../../shared/fault';
import { FileList, type MenuWait } from './FileList';
import { ListingFeedback, listingStatus } from './ListingFeedback';
import { currentLocation, folderName, moveTab, parentPath, rememberPosition, updateTab, type PaneState } from './navigation';
import type { PaneShortcut } from './shortcuts';
import { TabBar } from './TabBar';
import { ViewToolbar, type ViewToolbarHandle } from './ViewToolbar';
import { FavoriteButtons } from '../favorites/FavoriteButtons';
import { ArrowLeft, ArrowRight, ArrowUp, RotateCw, CornerDownLeft, X } from 'lucide-react';
import { usePaneNavigation } from './use-pane-navigation';
import { PaneFileActions } from '../operations/PaneFileActions';
import type { FileActionDraft, FileActionKind } from '../../shared/operations';
import type { FileTransfer } from '../operations/use-file-transfer';
import { navigationTiming } from './navigation-timing';
import { usePreference } from '../../shared/preferences';
import { watchablePath, type WatchTarget } from './watch-refresh';
import { FileContextMenu, type FileMenuAction } from './FileContextMenu';

// How long a pane's status notice stays before it goes away by itself.
const STATUS_NOTICE_MS = 6000;

export type PaneHandle = {
  readonly initializeRoot?: (root: string) => void;
  readonly selectTab?: (id: string) => void;
  readonly openFolder?: (path: string) => void;
  readonly protectTab?: () => void;
  readonly transferTarget?: () => string | null;
  readonly watchTarget?: () => WatchTarget | null;
  readonly watched?: () => boolean;
  readonly watchStatus?: (key: string, unavailable: boolean, dirty?: boolean) => void;
  readonly refreshFiles?: () => void;
  readonly snapshot: () => PaneState;
  readonly restore: (state: PaneState) => void;
  readonly focusAddress: () => void;
  readonly cancelLoading: () => boolean;
  readonly shortcut: (shortcut: PaneShortcut) => boolean;
};

export function ExplorerPane({ pane, initialPath, projectRoot, visible, ref, activate, restored, onWorkspaceChange, fileActionsAvailable = false, onFileAction, transfer, onShellMenuPending }: {
  readonly onShellMenuPending?: (at: { x: number; y: number } | null) => void;
  readonly transfer?: FileTransfer;
  readonly fileActionsAvailable?: boolean;
  readonly onFileAction?: (draft: FileActionDraft) => void;
  readonly restored?: PaneState;
  readonly onWorkspaceChange?: () => void;
  readonly pane: number;
  readonly initialPath: string | undefined;
  readonly projectRoot?: string;
  readonly visible: boolean;
  readonly ref: Ref<PaneHandle>;
  readonly activate: () => void;
}) {
  useLanguage();
  const nav = usePaneNavigation(pane, initialPath, visible, restored, projectRoot);
  useEffect(() => { onWorkspaceChange?.(); }, [nav.state, onWorkspaceChange]);
  const { tab, location, listing } = nav;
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
  // The back and forward buttons' history menu, and the button that opened it.
  const [historyMenu, setHistoryMenu] = useState<{ x: number; y: number } | null>(null);
  const historyOpener = useRef<HTMLButtonElement | null>(null);
  const closeHistory = useCallback(() => { setHistoryMenu(null); historyOpener.current?.focus({ preventScroll: true }); }, []);
  useEffect(() => { setTabNotice(null); setHistoryMenu(null); }, [tab.id, nav.generation]);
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
  useEffect(() => {
    if (pendingRefresh.current !== watchKey || !visible) { pendingRefresh.current = null; return; }
    if (selectionPending) return;
    // Automatic revalidation must not cancel a keyboard selection's page read.
    // Resume after its position update commits, and never on a different folder.
    pendingRefresh.current = null;
    nav.reload();
  }, [selectionPending, watchKey, visible]);
  const composition = useRef(false);
  const address = useRef<HTMLInputElement>(null);
  const viewToolbar = useRef<ViewToolbarHandle>(null);
  const content = useRef<HTMLDivElement>(null);
  const [tabFocusRequest, setTabFocusRequest] = useState(0);
  const fulfilledFocusRequest = useRef(0);
  useLayoutEffect(() => {
    if (!visible || tabFocusRequest === fulfilledFocusRequest.current) return;
    fulfilledFocusRequest.current = tabFocusRequest;
    address.current?.focus(); address.current?.select();
  }, [visible, tabFocusRequest]);
  useEffect(() => {
    const reset = () => { composition.current = false; setComposing(false); };
    window.addEventListener('blur', reset);
    return () => window.removeEventListener('blur', reset);
  }, []);
  const focusAddress = () => { address.current?.focus(); address.current?.select(); };
  const cancelLoading = () => {
    if (tab.source !== 'real' || listing.state.status !== 'loading') return false;
    listing.stop(); return true;
  };
  useImperativeHandle(ref, () => ({
    initializeRoot: nav.initializeRoot,
    selectTab: id => { nav.setState(value => value.tabs.some(item => item.id === id) ? { ...value, activeId: id } : value); setTabFocusRequest(value => value + 1); },
    openFolder: path => {
      if (tab.source === 'synthetic') {
        if (nav.state.tabs.length >= 32) { setTabNotice(["탭이 32개입니다. 실제 폴더 탭에서 열거나 탭을 닫으세요.", "There are 32 tabs. Open this folder in an existing folder tab or close a tab."]); return; }
        nav.add(path);
      } else nav.navigate(path);
      requestAnimationFrame(focusAddress);
    },
    protectTab: nav.protect,
    transferTarget: () => visible && filesReady && !composition.current ? location.path : null,
    watchTarget: () => visible && tab.source === 'real' && watchablePath(location.path)
      ? { key: watchKey, path: location.path,
        ready: !composition.current && !selectionPending && !listing.state.viewPending && ['complete', 'capped'].includes(listing.state.status) }
      : null,
    watched: () => visible && tab.source === 'real' && watchablePath(location.path)
      && watchReport.current?.key === watchKey && !watchReport.current.unavailable,
    watchStatus: (key, unavailable, dirty = false) => {
      if (key !== watchKey) return;
      watchReport.current = { key, unavailable };
      setUnavailableWatch(unavailable ? key : null);
      setChangedWatch(dirty && !unavailable ? key : null);
    },
    focusAddress, cancelLoading, snapshot: () => nav.state, restore: nav.restore,
    refreshFiles: () => {
      if (selectionPendingRef.current) { pendingRefresh.current = watchKey; return; }
      nav.reload();
    },
    shortcut(shortcut) {
      if (!visible || composition.current) return false;
      switch (shortcut) {
        case 'cancel': return cancelLoading();
        case 'new-tab': nav.add(); requestAnimationFrame(focusAddress); break;
        case 'close-tab':
          if (tab.protected) { setTabNotice(["닫기 보호된 탭입니다. 자물쇠 버튼으로 보호를 해제하세요.", "This tab is protected from closing. Use the lock button to unlock it."]); break; }
          nav.close(tab.id); requestAnimationFrame(focusAddress); break;
        case 'reopen-tab': nav.reopen(); requestAnimationFrame(focusAddress); break;
        case 'palette': return false;
        case 'back': nav.travel(-1); break;
        case 'forward': nav.travel(1); break;
        case 'up': nav.up(); break;
        case 'refresh': nav.reload(); break;
        default: focusAddress();
      }
      return true;
    },
  }));
  const synthetic = tab.source === 'synthetic';
  const canNavigate = desktop && !synthetic;
  const filesReady = canNavigate && fileActionsAvailable && !composing && !selectionPending && !listing.state.viewPending && ['complete', 'capped'].includes(listing.state.status);
  // Menu items stay enabled over retained rows; FileList runs the chosen item
  // after the swap, and the actions themselves still check filesReady.
  const filesSteady = canNavigate && fileActionsAvailable && !composing && !selectionPending && !listing.state.viewPending
    && (['complete', 'capped'].includes(listing.state.status) || listing.state.refreshing === true);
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
  const transferAction = (action: 'copy' | 'move' | 'paste') => {
    if (!filesReady || composition.current) return;
    if (action === 'paste') { transfer?.paste(location.path); return; }
    const selection = captureSelection();
    if (selection) transfer?.capture(action, selection);
  };
  const nativeAction = (action: 'reveal' | 'properties' | 'context_menu' | 'clipboard' | 'absolute_path' | 'relative_path' | 'paste' | 'system-paste') => {
    if (!filesReady || composition.current) return;
    if (action === 'paste') { transfer?.pasteDefault(location.path); return; }
    if (action === 'system-paste') { transfer?.importNative(location.path); return; }
    const selection = captureSelection();
    if (selection) transfer?.exportNative(selection, action, action === 'relative_path' ? projectRoot ?? location.path : null);
  };
  const openNativeMenu = (at: { x: number; y: number }, entryId?: string) => {
    if (!filesReady || composition.current || transfer?.busy) return false;
    const selection = captureSelection(entryId);
    if (!selection || selection.entryIds.length < 1 || selection.entryIds.length > 128) return false;
    onShellMenuPending?.(at);
    transfer?.exportNative(selection, 'context_menu', null);
    return true;
  };
  const openHistory = (event: MouseEvent<HTMLButtonElement>) => {
    event.preventDefault();
    if (!canNavigate || tab.history.length < 2) return;
    historyOpener.current = event.currentTarget;
    setHistoryMenu({ x: event.clientX, y: event.clientY });
  };
  // Newest first; the current entry is shown but cannot be chosen.
  const historyActions: FileMenuAction[] = tab.history.map((entry, index) => ({
    label: folderName(entry.path), description: entry.path, disabled: index === tab.cursor, run: () => nav.travelTo(index) })).reverse();
  // An alert stays until it is closed or replaced; a status goes away by itself.
  const alertNotice = (text: string, close: () => void) => <div className="listing-feedback" role="alert"><span>{text}</span>
    <button type="button" className="notice-close" aria-label={t("알림 닫기", "Dismiss")} title={t("알림 닫기", "Dismiss")} onClick={close}><X size={12} aria-hidden="true" /></button></div>;
  const notices = [
    nav.actionError && alertNotice(faultMessage(nav.actionError), nav.dismissActionError),
    nav.launchError && alertNotice(launchFaultMessage(nav.launchError), nav.dismissLaunchError),
    nav.keptDropped && alertNotice(nav.keptDropped === 'changed'
      ? t("목록이나 선택이 바뀌어 요청한 작업을 실행하지 않았습니다. 다시 시도하세요.", "The list or the selection changed, so the requested action was not run. Try again.")
      : t("새로 고침이 끝나지 않아 요청한 작업을 실행하지 않았습니다. 잠시 후 다시 시도하세요.", "The refresh did not finish, so the requested action was not run. Try again shortly."), () => nav.dropKept(null)),
    tabNotice && <div className="listing-feedback" role="status">{t(...tabNotice)}</div>,
    nav.state.selectionLimited && alertNotice(t("선택 상태 한도에 도달했습니다. 기존 선택을 해제하거나 탭을 닫은 뒤 다시 시도하세요.", "The selection state limit has been reached. Clear an existing selection or close a tab, then try again."),
      () => nav.setState(value => ({ ...value, selectionLimited: false }))),
  ].filter(Boolean);
  const unwatched = !synthetic && location.path && (!watchablePath(location.path) || unavailableWatch === watchKey)
    ? t("이 폴더는 자동 갱신 없이 표시됩니다. F5 또는 앱으로 돌아와 목록을 갱신하세요.", "This folder does not refresh automatically. Press F5 or return to the app to refresh the list.") : null;
  const focusedRowPoint = () => {
    const list = content.current?.querySelector<HTMLElement>('[role="listbox"]');
    const bounds = (list?.querySelector('[data-focused="true"]') ?? list)?.getBoundingClientRect();
    return bounds ? { x: bounds.left + 16, y: bounds.top + 16 } : { x: 16, y: 16 };
  };
  const requestFileAction = (kind: FileActionKind) => {
    if (!filesReady || composition.current || (kind === 'recycle' && !recycleEligible)) return;
    try {
      if (kind !== 'copy' && kind !== 'move' && kind !== 'new_folder' && location.position.selected.size > 1024) { setTabNotice(["이 작업은 한 번에 최대 1,024개를 지원합니다. 선택을 줄여 다시 시도하세요.", "This action supports up to 1,024 items at a time. Select fewer items and try again."]); return; }
      if (kind === 'new_folder') listing.operationIdentity(tab.id, location.path);
      const selection = kind === 'new_folder' ? null : captureSelection();
      if (kind !== 'new_folder' && !selection) return;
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
        onFileAction?.({ kind, root: location.path, selection, renameEntry: { name: entry.name, kind: entry.kind as 'file' | 'folder' } });
      } else onFileAction?.({ kind, root: location.path, selection });
    } catch { /* A view transition disables file actions until its current snapshot is ready. */ }
  };
  return <section className="pane" data-pane={pane} hidden={!visible} aria-label={t('패널 {number}', 'Pane {number}', { number: pane + 1 })} onFocusCapture={activate} onPointerDownCapture={activate}
    onCompositionStartCapture={() => { composition.current = true; setComposing(true); }}
    onCompositionEndCapture={() => { composition.current = false; setComposing(false); }}>
    <div className="pane-header"><TabBar pane={pane} state={nav.state} composing={() => composition.current} select={id => nav.setState(value => ({ ...value, activeId: id }))}
      add={() => { nav.add(); requestAnimationFrame(focusAddress); }} close={id => { nav.close(id); if (id === tab.id) requestAnimationFrame(focusAddress); }}
      reopen={() => { nav.reopen(); requestAnimationFrame(focusAddress); }} protect={() => { setTabNotice(null); nav.protect(); }}
      move={direction => nav.setState(value => moveTab(value, value.activeId, direction))} />
      <form className="navigation-toolbar" onSubmit={event => {
        event.preventDefault();
        if (!composition.current) nav.navigate(tab.draft);
      }}>
        <button type="button" aria-label={t("뒤로", "Back")} title={t("뒤로 (Alt+← · Backspace) · 우클릭: 탐색 기록", "Back (Alt+← · Backspace) · Right-click: history")} aria-haspopup="menu" disabled={!canNavigate || tab.cursor === 0} onClick={() => nav.travel(-1)} onContextMenu={openHistory}><ArrowLeft size={15} aria-hidden="true" /></button>
        <button type="button" aria-label={t("앞으로", "Forward")} title={t("앞으로 (Alt+→) · 우클릭: 탐색 기록", "Forward (Alt+→) · Right-click: history")} aria-haspopup="menu" disabled={!canNavigate || tab.cursor === tab.history.length - 1} onClick={() => nav.travel(1)} onContextMenu={openHistory}><ArrowRight size={15} aria-hidden="true" /></button>
        <button type="button" aria-label={t("상위 폴더", "Up one level")} title={t("상위 폴더 (Alt+↑)", "Up one level (Alt+↑)")} disabled={!canNavigate || parentPath(location.path) === null} onClick={nav.up}><ArrowUp size={15} aria-hidden="true" /></button>
        <button type="button" aria-label={t("새로 고침", "Refresh")} title={t("새로 고침 (F5)", "Refresh (F5)")} disabled={!canNavigate || !location.path} onClick={nav.reload}><RotateCw size={14} aria-hidden="true" /></button>
        <input title={location.path || tab.draft} ref={address} aria-label={t('패널 {number} 주소', 'Pane {number} address', { number: pane + 1 })} placeholder={synthetic ? t("한글 IME 입력 시험", "Korean IME input test") : t("절대 경로 (예: C:\\Work)", "Absolute path (e.g. C:\\Work)")}
          value={tab.draft} onChange={event => nav.update(value => ({ ...value, draft: event.target.value }))}
          onKeyDown={event => {
            if (event.key === 'Enter' && (composition.current || event.nativeEvent.isComposing || event.keyCode === 229)) event.preventDefault();
          }} />
        <button type="submit" aria-label={t("열기", "Open")} title={t("입력한 폴더 열기 (Enter)", "Open the entered folder (Enter)")} disabled={!canNavigate || !tab.draft || composing}><CornerDownLeft size={15} aria-hidden="true" /></button>
        {!synthetic && listing.state.status === 'loading' && <button type="button" onClick={() => listing.stop()}>{t("취소", "Cancel")}</button>}
      {!synthetic && <FavoriteButtons path={location.path} canNewTab={nav.state.tabs.length < 32} disabled={!canNavigate || composing} open={(path, newTab) => { if (newTab) nav.add(path); else nav.navigate(path); }} />}
      </form></div>
    <div ref={content} className="pane-content" id={`pane-content-${pane}`} role="tabpanel" aria-labelledby={`tab-${tab.id}`}>
      <div className="pane-tools">
      <ViewToolbar ref={viewToolbar} key={`${nav.generation}/view/${tab.id}/${location.path}`} pane={pane} view={tab.view} disabled={!canNavigate} change={nav.changeView}
        returnToList={() => content.current?.querySelector<HTMLElement>('[role="listbox"]')?.focus({ preventScroll: true })} />
      {desktop && <PaneFileActions pane={pane} enabled={filesReady} selected={location.position.selected.size} recycleEligible={recycleEligible} request={requestFileAction}
        transferEnabled={Boolean(transfer) && !transfer?.busy} canPaste={Boolean(transfer?.clipboard)} transfer={transferAction} />}
      </div>
      {/* Notices are drawn over the list so they never move its rows. */}
      <div className="pane-list">
      {!synthetic && <ListingFeedback state={listing.state} retry={nav.reload} />}
      <FileList key={`${nav.generation}/${tab.id}/${location.path}`} pane={pane} path={location.path} tabId={tab.id} visible={visible} synthetic={synthetic} listing={listing} composing={() => composition.current}
        typeFilter={key => viewToolbar.current?.typeFilter(key) ?? false} eraseFilter={() => viewToolbar.current?.eraseFilter() ?? false} onBack={() => nav.travel(-1)} onNativeMenu={canNavigate ? openNativeMenu : undefined}
        menuActions={canNavigate ? [
          { label: t("열기", "Open"), opens: true, disabled: !filesSteady || location.position.selected.size !== 1, run: () => { if (location.position.focusedId) nav.activate(location.position.focusedId, { name: focusedEntry?.name, kind: focusedEntry?.kind }); } },
          { label: t("탐색기에서 선택 항목 보기", "Show selected items in Explorer"), disabled: !filesSteady || !location.position.selected.size || location.position.selected.size > 128, run: () => nativeAction('reveal') },
          { label: t("Windows 메뉴", "Windows menu"), description: t("Windows가 처리하는 메뉴입니다. 앱 작업 기록과 복구 기능은 적용되지 않습니다.", "Windows handles these actions. App operation history and recovery do not apply.") + t(" Shift+우클릭으로 바로 열 수 있습니다.", " Shift+right-click opens it directly."), disabled: !filesSteady || transfer?.busy || !location.position.selected.size || location.position.selected.size > 128, run: at => { openNativeMenu(at ?? focusedRowPoint()); } },
          { label: t("절대경로 복사", "Copy absolute path"), description: t("선택 항목의 전체 경로를 텍스트로 복사합니다. 여러 항목은 한 줄씩 복사합니다.", "Copy the full paths of selected items as text, one item per line."), disabled: !filesSteady || !transfer || transfer.busy || !location.position.selected.size || location.position.selected.size > 128, run: () => nativeAction('absolute_path') },
          { label: projectRoot ? t("상대경로 복사 (프로젝트 루트 기준)", "Copy relative path (project root)") : t("상대경로 복사 (현재 폴더 기준)", "Copy relative path (current folder)"), description: t('{base} 기준: {path} · 여러 항목은 한 줄씩 복사합니다.', 'Relative to {base}: {path} · One item per line.', { base: projectRoot ? t('프로젝트 루트', 'project root') : t('현재 패널 폴더', 'current pane folder'), path: projectRoot ?? location.path }), disabled: !filesSteady || !location.path || !transfer || transfer.busy || !location.position.selected.size || location.position.selected.size > 128, run: () => nativeAction('relative_path') },
          { label: t("Windows에 복사", "Copy to Windows clipboard"), disabled: !filesSteady || !location.position.selected.size, run: () => nativeAction('clipboard') },
          { label: t("Windows에서 붙여넣기", "Paste from Windows clipboard"), disabled: !filesSteady, run: () => nativeAction('system-paste') },
          { label: t("복사 담기", "Copy"), disabled: !filesSteady || !transfer || transfer.busy || !location.position.selected.size, run: () => transferAction('copy') },
          { label: t("잘라내기", "Cut"), disabled: !filesSteady || !transfer || transfer.busy || !location.position.selected.size, run: () => transferAction('move') },
          { label: t("앱에 붙여넣기", "Paste in app"), disabled: !filesSteady || !transfer?.clipboard || transfer.busy, run: () => transferAction('paste') },
          { label: t("압축하기…", "Compress…"), disabled: !filesSteady || !location.position.selected.size || location.position.selected.size > 1024, run: () => requestFileAction('compress') },
          ...(/\.(zip|7z|rar|tar|gz|bz2|xz|tgz|egg|alz)$/i.test(focusedEntry?.name ?? '') && location.position.selected.size === 1 ? [{ label: t("압축 해제…", "Extract…"), disabled: !filesSteady, run: () => requestFileAction('extract') }] : []),
          { label: t("이름 변경", "Rename"), shortcut: 'F2', disabled: !filesSteady || location.position.selected.size !== 1, run: () => requestFileAction('rename') },
          { label: t("휴지통으로 이동", "Move to Recycle Bin"), shortcut: 'Delete', disabled: !filesSteady || !recycleEligible || !location.position.selected.size, run: () => requestFileAction('recycle') },
          { label: t("Windows 속성", "Windows properties"), shortcut: 'Alt+Enter', disabled: !filesSteady || location.position.selected.size !== 1, run: () => nativeAction('properties') },
          { label: t("새 폴더", "New folder"), disabled: !filesSteady, run: () => requestFileAction('new_folder') },
          { label: t("새로 고침", "Refresh"), run: nav.reload },
        ] : undefined}
        onSelectionPending={changeSelectionPending} onMenuWait={wait => { setMenuWait(wait); if (wait) nav.dropKept(null); }} onMenuDropped={nav.dropKept}
        cancelTransfer={transfer?.clear}
        transfer={filesReady ? transferAction : undefined}
        nativeTransfer={filesReady ? nativeAction : undefined}
        beginPointerDrag={(event, id, started) => { const selection = captureSelection(id); if (selection) transfer?.beginPointerDrag(selection, event, started); }}
        beginDrag={() => { const selection = captureSelection(); return selection ? transfer?.beginDrag(selection) ?? null : null; }}
        canDrop={() => filesReady && !composition.current && (transfer?.canDrop() ?? false)} endDrag={() => transfer?.endDrag()}
        drop={(token, mode) => { if (filesReady && !composition.current) transfer?.drop(token, mode, location.path); }}
        position={location.position} onPosition={change => nav.setState(state => {
          if (!visible || state.activeId !== tab.id) return state;
          const target = state.tabs.find(value => value.id === tab.id);
          if (!target || currentLocation(target).path !== location.path) return state;
          const previous = currentLocation(target).position;
          const next = change(previous);
          return next === previous ? state : updateTab(state, rememberPosition(target, next));
        })} onActivate={nav.activate} />
      {notices.length > 0 && <div className="pane-notices">{notices.map((notice, index) => <Fragment key={index}>{notice}</Fragment>)}</div>}
      </div>
    </div>
    {historyMenu && <FileContextMenu x={historyMenu.x} y={historyMenu.y} label={t("탐색 기록", "History")} actions={historyActions} close={closeHistory} />}
    <footer><span role="status">{synthetic ? t("합성 데이터", "Synthetic data") : listingStatus(listing.state)} · {t('{count}개', '{count} items', { count: (synthetic ? 100_000 : listing.state.total).toLocaleString(locale()) })}</span>{nav.opening ? <span role="status">{t('여는 중: {name}', 'Opening: {name}', { name: nav.opening })}</span>
        : menuWait && <span role="status">{menuWait.name ? t('여는 중: {name}', 'Opening: {name}', { name: menuWait.name }) : t('실행 대기 중: {label}', 'Waiting to run: {label}', { label: menuWait.label })}</span>}<span className="selection-status" aria-live="polite">{t('{count}개 선택', '{count} selected', { count: location.position.selected.size.toLocaleString(locale()) })}</span>{changedWatch === watchKey && <span className="watch-changed" role="status">{t('변경 감지됨', 'Changes detected')}</span>}{unwatched && <span className="listing-feedback" aria-live="polite" title={unwatched}>{unwatched}</span>}<span className={diagnostics ? 'listing-first-batch shown' : 'listing-first-batch'}>{synthetic ? t("가상 목록", "Virtual list") : diagnostics ? diagnosticsText : t("읽기 전용", "Read only")}</span></footer>
  </section>;
}
