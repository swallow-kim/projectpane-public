import type { Workspace } from '../../shared/projects';

// Whether a project's root is "This PC". Kept here and not in the project file,
// so versions before 2.2 still read the file: they see the project rooted at
// the drive its file names, with the same tabs.
const storageKey = (projectId: string) => `projectpane.homeRoot.v1.${projectId}`;
const known = new Map<string, boolean>();
if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') window.addEventListener('storage', () => known.clear());

export function readHomeRoot(projectId: string): boolean {
  const cached = known.get(projectId);
  if (cached !== undefined) return cached;
  let value = false;
  try { value = globalThis.localStorage.getItem(storageKey(projectId)) === '1'; } catch { /* Read as a folder root when storage is unavailable. */ }
  known.set(projectId, value);
  return value;
}
export function writeHomeRoot(projectId: string, homeRoot: boolean): void {
  known.set(projectId, homeRoot);
  try {
    if (homeRoot) globalThis.localStorage.setItem(storageKey(projectId), '1');
    else globalThis.localStorage.removeItem(storageKey(projectId));
  } catch { /* The choice lasts for this run only. */ }
}
/** A copy of a project keeps the original's kind of root. */
export const copyHomeRoot = (from: string, to: string): void => writeHomeRoot(to, readHomeRoot(from));
export const forgetHomeRoot = (projectId: string): void => writeHomeRoot(projectId, false);

/**
 * The first workspace of a new project rooted at "This PC": the backend opens
 * every tab at the root folder of the project file, and those tabs show
 * "This PC" instead.
 */
export function homeWorkspace(workspace: Workspace): Workspace {
  type Pane = Workspace['panes'][number];
  const home = (pane: Pane): Pane => ({ ...pane,
    tabs: pane.tabs.map(tab => tab.path.kind === 'relative' && tab.path.value === '' ? { ...tab, path: { kind: 'empty' as const, value: '' as const } } : tab) });
  const [first, second, third, fourth] = workspace.panes;
  return { ...workspace, panes: [home(first), home(second), home(third), home(fourth)] };
}
