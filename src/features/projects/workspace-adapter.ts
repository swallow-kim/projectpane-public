import { restoreWorkspace, snapshotWorkspace, type Workspace, type WorkspaceInput } from '../../shared/projects';
import type { PaneHandle } from '../explorer/ExplorerPane';
import { loadRemoteTabs, type RemoteTabs } from '../remote/remote-tabs';
import { homeWorkspace } from './home-root';
import type { LoadedProject } from './project-client';
import { tabsAtRoot } from './remote-root';
import { rootBeside } from './root-beside';
export { restoreWorkspace };

/** What is on the screen: `workspace` goes into the project's document, `remoteTabs` is kept beside it. */
export type CapturedWorkspace = { readonly workspace: Workspace; readonly remoteTabs: RemoteTabs };
/** What the panes of a project show when it opens. */
export function restoreProject({ project, workspace, source }: LoadedProject): ReturnType<typeof restoreWorkspace> {
  const { homeRoot, remoteRoot } = rootBeside(project);
  // Nothing was saved yet. The backend opens its tabs at the folder that the file names, and that is not its root.
  if (source === 'preset' && !project.hasPreset && (homeRoot || remoteRoot)) {
    return restoreWorkspace(project.rootPath, homeWorkspace(workspace), remoteRoot ? tabsAtRoot(workspace, remoteRoot) : {});
  }
  return restoreWorkspace(project.rootPath, workspace, loadRemoteTabs(project.id, source));
}

export function captureWorkspace(root: string, layout: Omit<WorkspaceInput, 'panes'>,
  handles: readonly (PaneHandle | null)[]): CapturedWorkspace | null {
  const panes = handles.map(handle => handle?.snapshot());
  if (panes.length !== 4 || panes.some(pane => !pane)) return null;
  return snapshotWorkspace(root, { ...layout, panes: panes.filter(pane => pane !== undefined) });
}
