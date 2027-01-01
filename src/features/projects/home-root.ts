import { keepText, keptText } from '../../shared/kept-text';
import type { Workspace } from '../../shared/projects';

// Whether a project's root is "This PC". Kept here and not in the project file,
// so versions before 2.2 still read the file: they see the project rooted at
// the drive its file names, with the same tabs.
const storageKey = (projectId: string) => `projectpane.homeRoot.v1.${projectId}`;

export const readHomeRoot = (projectId: string): boolean => keptText(storageKey(projectId)) === '1';
/** False when it could not be stored: the choice lasts for this run only then. */
export const writeHomeRoot = (projectId: string, homeRoot: boolean): boolean => keepText(storageKey(projectId), homeRoot ? '1' : '');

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
