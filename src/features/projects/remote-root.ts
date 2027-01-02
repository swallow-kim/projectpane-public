import { REMOTE_SERVERS } from '../../shared/features';
import { samePath } from '../../shared/folder-path';
import { keepText, keptText } from '../../shared/kept-text';
import type { Workspace } from '../../shared/projects';
import { parseRemotePath } from '../../shared/remote-path';
import type { RemoteTabs } from '../remote/remote-tabs';

// The folder on a server that is the root of a project. Kept here and not in
// the project file, so versions before 2.4 still read the file: they see the
// project rooted at the drive its file names.

/** `fileRoot` is the root that the project file names. When an older version has changed that one since, it counts. */
type RemoteRoot = { readonly root: string; readonly fileRoot: string };

const storageKey = (projectId: string) => `projectpane.remoteRoot.v1.${projectId}`;

export function readRemoteRoot(projectId: string, fileRoot: string): string | null {
  const kept = REMOTE_SERVERS ? load(projectId) : null;
  return kept && samePath(kept.fileRoot, fileRoot) ? kept.root : null;
}

function load(projectId: string): RemoteRoot | null {
  const text = keptText(storageKey(projectId));
  if (!text) return null;
  try {
    const { root, fileRoot } = JSON.parse(text) as Partial<Record<keyof RemoteRoot, unknown>>;
    return typeof root === 'string' && typeof fileRoot === 'string' && parseRemotePath(root) ? { root, fileRoot } : null;
  } catch { return null; }
}

/** False when it could not be stored: it counts for this run only then. */
export const writeRemoteRoot = (projectId: string, root: RemoteRoot | null): boolean => !REMOTE_SERVERS || keepText(storageKey(projectId), root ? JSON.stringify(root) : '');

/**
 * The tabs of a new project that open at its folder on a server: the backend
 * opens them at the root folder of the project file.
 */
export function tabsAtRoot(workspace: Workspace, root: string): RemoteTabs {
  const tabs = workspace.panes.flatMap(pane => pane.tabs).filter(({ path }) => path.kind === 'relative' && path.value === '');
  return Object.fromEntries(tabs.map(tab => [tab.id, root]));
}
