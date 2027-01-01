import { REMOTE_SERVERS } from '../../shared/features';
import { samePath } from '../../shared/folder-path';
import { keepText, keptText } from '../../shared/kept-text';
import type { Workspace } from '../../shared/projects';
import { parseRemotePath } from '../../shared/remote-path';
import type { RemoteTabs } from '../remote/remote-tabs';
import { readHomeRoot, writeHomeRoot } from './home-root';

// The folder on a server that is the root of a project. Kept here and not in
// the project file, so versions before 2.4 still read the file: they see the
// project rooted at the drive its file names.

/** `fileRoot` is the root that the project file names. When an older version has changed that one since, it counts. */
type RemoteRoot = { readonly root: string; readonly fileRoot: string };

const storageKey = (projectId: string) => `projectpane.remoteRoot.v1.${projectId}`;

export function readRemoteRoot(projectId: string, fileRoot: string): string | null {
  if (!REMOTE_SERVERS || readHomeRoot(projectId)) return null;
  const kept = load(projectId);
  return kept && samePath(kept.fileRoot, fileRoot) ? kept.root : null;
}

function load(projectId: string): RemoteRoot | null {
  try {
    const { root, fileRoot } = JSON.parse(keptText(storageKey(projectId)) || '{}') as Partial<Record<keyof RemoteRoot, unknown>>;
    return typeof root === 'string' && typeof fileRoot === 'string' && parseRemotePath(root) ? { root, fileRoot } : null;
  } catch { return null; }
}

/** A project has one root: with a folder on a server it is no longer "This PC". */
export function writeRemoteRoot(projectId: string, root: RemoteRoot | null): void {
  if (!REMOTE_SERVERS) return;
  if (root) writeHomeRoot(projectId, false);
  keepText(storageKey(projectId), root ? JSON.stringify(root) : '');
}
/** A copy of a project keeps the original's root. */
export const copyRemoteRoot = (from: string, to: string): void => writeRemoteRoot(to, load(from));
export const forgetRemoteRoot = (projectId: string): void => writeRemoteRoot(projectId, null);

/**
 * The tabs of a new project that open at its folder on a server: the backend
 * opens them at the root folder of the project file.
 */
export function tabsAtRoot(workspace: Workspace, root: string): RemoteTabs {
  const tabs = workspace.panes.flatMap(pane => pane.tabs).filter(({ path }) => path.kind === 'relative' && path.value === '');
  return Object.fromEntries(tabs.map(tab => [tab.id, root]));
}
