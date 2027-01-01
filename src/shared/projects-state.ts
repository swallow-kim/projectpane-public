import { currentLocation, emptyPosition, type PaneState, type ExplorerTab } from '../features/explorer/navigation';
import { ROW_HEIGHT } from '../features/explorer/fixed-list';
import { DEFAULT_VIEW } from './listing-view';
import { workspaceSchema, type TallSide, type Workspace } from './projects-schema';
import { normalizeAbsolutePath, toPathRef, resolvePathRef } from './projects-path';
import { isRemotePath } from './remote-path';
import { ProjectContractError, MAX_PROJECT_BYTES, utf8Bytes } from './projects-error';

export type WorkspaceInput = {
  readonly layout: 1 | 2 | 3 | 4; readonly columns: number; readonly rows: number;
  readonly activePane: number; readonly tallSide?: TallSide; readonly panes: readonly PaneState[];
};
export type SnapshotWarning = 'synthetic_tabs_omitted' | 'empty_pane_replaced' | 'active_tab_reset';
/** The row that is focused in "This PC" can be a server's, whose name has no place in the document either. */
const focusId = (id: string | null) => id && !isRemotePath(id.replace(/^place:/, '')) ? { focusId: id } : {};
/** The document has no place for a folder on a server: such a tab is empty in it, and `remoteTabs` holds the path by the tab's id. */
export function snapshotWorkspace(root: string, input: WorkspaceInput): {
  readonly workspace: Workspace; readonly warnings: readonly SnapshotWarning[]; readonly remoteTabs: Readonly<Record<string, string>>;
} {
  normalizeAbsolutePath(root);
  const remoteTabs: Record<string, string> = {};
  const warnings: SnapshotWarning[] = [];
  const ids = new Set(input.panes.flatMap(pane => pane.tabs.map(tab => tab.id)));
  const panes = input.panes.map((pane, index) => {
    const real = pane.tabs.filter(tab => tab.source === 'real');
    if (real.length !== pane.tabs.length) warnings.push('synthetic_tabs_omitted');
    const tabs = real.map(tab => {
      const location = currentLocation(tab);
      const remote = isRemotePath(location.path);
      if (remote) remoteTabs[tab.id] = location.path;
      return { id: tab.id, path: toPathRef(root, remote ? '' : location.path), view: { ...tab.view },
        scroll: { entryId: location.position.scrollId, index: location.position.scrollIndex,
          intraRowOffset: location.position.scrollTop % ROW_HEIGHT,
          // The focused row is kept (the selection is not), so coming back focuses it again without selecting it.
          ...focusId(location.position.focusedId) } };
    });
    if (!tabs.length) {
      let suffix = 0, id = `restored-${index}-${suffix}`;
      while (ids.has(id)) id = `restored-${index}-${++suffix}`;
      ids.add(id);
      tabs.push({ id, path: { kind: 'empty', value: '' }, view: { ...DEFAULT_VIEW },
        scroll: { entryId: null, index: 0, intraRowOffset: 0 } });
      warnings.push('empty_pane_replaced');
    }
    const activeTabId = tabs.some(tab => tab.id === pane.activeId) ? pane.activeId : tabs[0].id;
    if (activeTabId !== pane.activeId) warnings.push('active_tab_reset');
    return { id: `pane-${index}`, activeTabId, tabs };
  });
  const parsed = workspaceSchema.safeParse({ layout: input.layout, columns: input.columns,
    rows: input.rows, activePane: input.activePane, tallSide: input.tallSide ?? 'left', panes });
  if (!parsed.success) throw new ProjectContractError('invalid_document');
  if (utf8Bytes(JSON.stringify(parsed.data)) > MAX_PROJECT_BYTES) throw new ProjectContractError('payload_limit');
  return { workspace: parsed.data, warnings, remoteTabs };
}
export function restoreWorkspace(root: string, workspace: Workspace, remoteTabs: Readonly<Record<string, string>> = {}): WorkspaceInput & { readonly tallSide: TallSide } {
  normalizeAbsolutePath(root);
  const panes = workspace.panes.map(pane => ({
    activeId: pane.activeTabId,
    tabs: pane.tabs.map((tab): ExplorerTab => {
      // Only for a tab that is still empty in the document: an older version may have opened another folder in it.
      const path = resolvePathRef(root, tab.path) || remoteTabs[tab.id] || '';
      return { id: tab.id, source: 'real', cursor: 0, draft: path, view: { ...tab.view },
        history: [{ path, position: { ...emptyPosition(), scrollId: tab.scroll.entryId,
          ...(tab.scroll.focusId ? { focusedId: tab.scroll.focusId, anchorId: tab.scroll.focusId, focusedIndex: tab.scroll.index } : {}),
          scrollIndex: tab.scroll.index, scrollTop: tab.scroll.index * ROW_HEIGHT + Math.min(tab.scroll.intraRowOffset, ROW_HEIGHT - 1) } }] };
    }),
  }));
  return { layout: workspace.layout, columns: workspace.columns, rows: workspace.rows,
    activePane: workspace.activePane, tallSide: workspace.tallSide, panes };
}
