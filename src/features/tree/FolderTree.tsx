import { useEffect, useId, useLayoutEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent, type RefObject } from 'react';
import { t, useLanguage } from '../../shared/i18n';
import { faultMessage } from '../../shared/fault';
import { REMOTE_SERVERS } from '../../shared/features';
import { volumeRoot } from '../../shared/folder-path';
import { ChevronRightIcon, CloseIcon, FolderIcon, ServerIcon } from '../../shared/icons';
import { isRemotePath } from '../../shared/remote-path';
import { treeTransport } from '../../shared/tree-ipc';
import { MAX_TREE_FOLDERS } from '../../shared/tree-contracts';
import { ROW_HEIGHT } from '../explorer/fixed-list';
import { isVolumeRoot } from '../explorer/navigation';
import { useFixedList } from '../explorer/use-fixed-list';
import { onServerChange } from '../remote/server-changes';
import { useServers } from '../remote/server-list';
import { useConnect } from '../remote/use-connect';
import { waitingFor } from '../remote/waiting';
import { FolderTreeModel, isLeaf, type TreeNode } from './tree-model';
import type { TreeTarget } from './tree-targets';

const INDENT = 14;
// Deeper folders are drawn at this depth, so their names keep some room.
const MAX_INDENTS = 24;

/**
 * One folder tree. It knows the place it follows only through `target` and
 * `open`, so it can stand beside the panes or inside one; every instance has
 * its own state and its own reads, named by `id`.
 */
export function FolderTree({ id, width, projectRoot, projectName, target, open, close, notStored, paused = false, takeFocus }: {
  readonly id: string;
  readonly width: number;
  readonly projectRoot?: string;
  /** Shown as the name of the project's folder. */
  readonly projectName?: string;
  readonly target: TreeTarget;
  /** Shows `path` in the followed place. */
  readonly open: (path: string) => void;
  readonly close: () => void;
  /** Windows did not keep the password of a server that was connected from here. */
  readonly notStored: () => void;
  /** A project is being switched: what is shown belongs to the one being left. */
  readonly paused?: boolean;
  /** Set to true by the owner to have the rows take the keyboard focus when they are first drawn. */
  readonly takeFocus?: RefObject<boolean>;
}) {
  useLanguage();
  const [model, setModel] = useState<FolderTreeModel | null>(null);
  useEffect(() => {
    const next = new FolderTreeModel(id, treeTransport);
    setModel(next);
    return () => next.dispose();
  }, [id]);
  return <section className="folder-tree" style={{ width }} aria-label={t("폴더 트리", "Folder tree")}>
    <div className="folder-tree-head"><span>{t("폴더 트리", "Folder tree")}</span>
      <button type="button" className="folder-tree-close" aria-label={t("폴더 트리 숨기기", "Hide folder tree")} title={t("폴더 트리 숨기기 (Ctrl+Shift+E)", "Hide folder tree (Ctrl+Shift+E)")} onClick={close}><CloseIcon /></button></div>
    {model && <TreeRows model={model} projectRoot={projectRoot} projectName={projectName} target={target} open={open} notStored={notStored} paused={paused} takeFocus={takeFocus} />}
  </section>;
}

function TreeRows({ model, projectRoot, projectName, target, open, notStored, paused, takeFocus }: {
  readonly model: FolderTreeModel; readonly projectRoot?: string; readonly projectName?: string;
  readonly target: TreeTarget; readonly open: (path: string) => void; readonly notStored: () => void; readonly paused: boolean; readonly takeFocus?: RefObject<boolean>;
}) {
  useSyncExternalStore(model.subscribe, model.snapshot);
  const scroller = useRef<HTMLDivElement>(null);
  const prefix = useId();
  useEffect(() => {
    if (!takeFocus?.current) return;
    takeFocus.current = false;
    scroller.current?.focus({ preventScroll: true });
  }, [takeFocus]);
  // Without a project the tree starts at the drive or share of the followed folder.
  const root = projectRoot ?? (target.path ? volumeRoot(target.path) : null);
  // The root and the followed folder change together when a project is opened, but arrive one after the other.
  useEffect(() => {
    if (paused) return;
    const timer = setTimeout(() => { model.setRoot(root); model.follow(target.path); }, 0);
    return () => clearTimeout(timer);
  }, [model, root, target.path, paused]);
  useEffect(() => {
    if (paused || !target.path || !target.listed) return;
    const { path, listed } = target, timer = setTimeout(() => model.listed(path, listed), 0);
    return () => clearTimeout(timer);
  }, [model, target.path, target.listed, paused]);

  useEffect(() => onServerChange(name => model.forgetServer(name)), [model]);
  // Another tab, or the search, can connect a server that the tree waits for.
  const known = useServers(REMOTE_SERVERS && (isRemotePath(root ?? '') || isRemotePath(target.path ?? '')));
  const connected = known.list?.servers.filter(row => row.state === 'connected').map(row => row.name).join() ?? '';
  useEffect(() => { for (const name of connected.split(',')) if (name) model.reachable(`sftp://${name}/`); }, [model, connected]);
  /** The folder for which the person has connected a server last. */
  const asked = useRef<TreeNode>(undefined);
  const login = useConnect(name => model.reachable(`sftp://${name}/`, asked.current), notStored);
  const connect = (node: TreeNode, server: string) => { asked.current = node; login.connect(server); };

  const rows = model.rows(), cursor = model.cursor;
  const list = useFixedList(rows.length, scroller);
  const at = cursor ? rows.findIndex(row => row.node === cursor) : -1;
  const reveal = useRef(() => {});
  reveal.current = () => { if (at >= 0) list.scrollToIndex(at); };
  useLayoutEffect(() => { reveal.current(); }, [model.reveal]);

  const choose = (node: TreeNode) => { model.moveTo(node); if (!model.isTarget(node)) open(node.path); };
  const waitingOf = (node: TreeNode) => node.error && !model.isReading(node) ? waitingFor(node.path, node.error, known, login.isAsking) : null;
  const keyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229 || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    // F5 goes on to the followed pane, which lists its folder again too.
    if (event.key === 'F5') { model.refresh(); return; }
    // With no read to end here it goes on too, and ends the pane's.
    if (event.key === 'Escape') { if (model.cancel()) event.preventDefault(); return; }
    const row = rows[at];
    if (!row) return;
    const page = Math.max(1, Math.floor((scroller.current?.clientHeight ?? 0) / ROW_HEIGHT) - 1);
    const go = (index: number) => { const next = rows[Math.max(0, Math.min(rows.length - 1, index))]; if (next) model.moveTo(next.node); };
    switch (event.key) {
      case 'ArrowUp': go(at - 1); break;
      case 'ArrowDown': go(at + 1); break;
      case 'PageUp': go(at - page); break;
      case 'PageDown': go(at + page); break;
      case 'Home': go(0); break;
      case 'End': go(rows.length - 1); break;
      case 'ArrowLeft': if (row.node.expanded) model.collapse(row.node); else if (row.node.parent) model.moveTo(row.node.parent); break;
      case 'ArrowRight': if (row.node.expanded) { if (row.node.children?.length) go(at + 1); } else if (!isLeaf(row.node)) model.expand(row.node); break;
      case 'Enter': {
        const waiting = waitingOf(row.node);
        if (event.repeat || waiting?.connecting) break;
        if (waiting?.canConnect) connect(row.node, waiting.server); else choose(row.node);
        break;
      }
      default: return;
    }
    event.preventDefault();
  };
  const rowId = (index: number) => `${prefix}-${index}`;
  // The keyboard row may be scrolled out of the rows that are drawn.
  const drawn = list.rows.some(row => row.index === at);
  // At "This PC" there is no folder to follow yet.
  if (!root) return <div ref={scroller} className="folder-tree-rows" tabIndex={0} aria-label={t("폴더 트리", "Folder tree")}>
    <p className="tree-empty">{t("드라이브나 폴더를 열면 여기에 폴더 트리가 표시됩니다.", "Open a drive or a folder to see its folders here.")}</p></div>;
  return <div ref={scroller} className="folder-tree-rows" role="tree" tabIndex={0} aria-label={t("폴더 트리", "Folder tree")} aria-busy={model.busy}
    aria-activedescendant={drawn ? rowId(at) : undefined} onKeyDown={keyDown}>
    <div role="presentation" style={{ position: 'relative', height: list.totalSize }}>
      {list.rows.map(({ index, start }) => {
        const row = rows[index];
        if (!row) return null;
        const { node } = row, current = model.isTarget(node), leaf = isLeaf(node), reading = model.isReading(node);
        const label = node.parent === null && node.path === projectRoot && projectName ? projectName : node.name;
        const waiting = waitingOf(node), isServer = isRemotePath(node.path) && isVolumeRoot(node.path);
        const error = waiting ? waiting.connecting ? t("연결하는 중…", "Connecting…") : waiting.reason : !isRemotePath(node.path) && node.error && faultMessage(node.error);
        // The number is not the only limit: a server may not tell in time where the links lead.
        const cut = (node.children?.length ?? 0) < MAX_TREE_FOLDERS ? t("일부만 표시", "Not all shown") : t("처음 {count}개만 표시", "First {count} only", { count: MAX_TREE_FOLDERS.toLocaleString() });
        const note = error || (node.capped && node.expanded ? cut : null);
        return <div key={node.key} id={rowId(index)} className="tree-row" role="treeitem" aria-level={node.depth + 1} aria-posinset={row.position} aria-setsize={row.siblings}
          aria-expanded={leaf ? undefined : node.expanded} aria-selected={current} aria-current={current ? 'true' : undefined} data-cursor={index === at || undefined}
          title={note ? `${node.path}\n${note}` : node.path} style={{ top: start, paddingInlineStart: Math.min(node.depth, MAX_INDENTS) * INDENT }}
          onClick={() => choose(node)} onDoubleClick={() => model.toggle(node)}>
          {/* The arrow opens and closes the folder here; the name shows it in the pane. The keyboard uses the arrow keys. */}
          <span className="tree-arrow" aria-hidden="true" data-open={node.expanded || undefined} onClick={event => { event.stopPropagation(); model.toggle(node); }} onDoubleClick={event => event.stopPropagation()}>
            {!leaf && <ChevronRightIcon size={12} />}</span>
          {isServer ? <ServerIcon className="entry-icon" /> : <FolderIcon className="entry-icon folder" />}
          <span className="tree-name">{label}</span>
          {note ? <span className="tree-note" data-error={error && !waiting?.connecting ? true : undefined}>{note}</span>
            : reading && node.children === null && <span className="tree-note tree-reading">{t("읽는 중…", "Reading…")}</span>}
          {/* The keyboard connects with Enter on the row. */}
          {waiting?.canConnect && !waiting.connecting && <button type="button" className="tree-connect" tabIndex={-1} onDoubleClick={event => event.stopPropagation()}
            onClick={event => { event.stopPropagation(); if (node !== cursor) model.moveTo(node); connect(node, waiting.server); scroller.current?.focus({ preventScroll: true }); }}>
            {waiting.connected ? t("다시 시도", "Retry") : t("연결", "Connect")}</button>}
        </div>;
      })}
    </div>
  </div>;
}
