import { snapshotWorkspace, type Workspace, type WorkspaceInput } from '../../shared/projects';
import type { PaneHandle } from '../explorer/ExplorerPane';
import type { RemoteTabs } from '../remote/remote-tabs';
export { restoreWorkspace } from '../../shared/projects';

/** What is on the screen: `workspace` goes into the project's document, `remoteTabs` is kept beside it. */
export type CapturedWorkspace = { readonly workspace: Workspace; readonly remoteTabs: RemoteTabs };
export function captureWorkspace(root: string, layout: Omit<WorkspaceInput, 'panes'>,
  handles: readonly (PaneHandle | null)[]): CapturedWorkspace | null {
  const panes = handles.map(handle => handle?.snapshot());
  if (panes.length !== 4 || panes.some(pane => !pane)) return null;
  return snapshotWorkspace(root, { ...layout, panes: panes.filter(pane => pane !== undefined) });
}
