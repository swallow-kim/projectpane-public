import { readHomeRoot, writeHomeRoot } from './home-root';
import { readRemoteRoot, writeRemoteRoot } from './remote-root';

// A root that the project file cannot name: "This PC", or a folder on a
// server. A project has one root, so the two are read and written together.

export type RootBeside = { readonly homeRoot?: boolean; readonly remoteRoot?: string };
type Project = { readonly id: string; readonly rootPath: string };

/** The one that counts. An older version can have given the project another root since it was kept. */
export function rootBeside({ id, rootPath }: Project): RootBeside {
  if (readHomeRoot(id)) return { homeRoot: true };
  const remoteRoot = readRemoteRoot(id, rootPath);
  return remoteRoot === null ? {} : { remoteRoot };
}

/** By the id of the project, for those that could not be stored. They count until the app ends. */
const unstored = new Map<string, () => void>();

export function writeRootBeside(project: Project, root: RootBeside): void {
  const { id, rootPath } = project, { homeRoot = false, remoteRoot } = root;
  const home = writeHomeRoot(id, homeRoot);
  const remote = writeRemoteRoot(id, !homeRoot && remoteRoot ? { root: remoteRoot, fileRoot: rootPath } : null);
  if (home && remote) unstored.delete(id);
  else unstored.set(id, () => writeRootBeside(project, root));
}
/** A copy of a project has the root that the original has now. */
export const copyRootBeside = (from: Project, to: Project): void => writeRootBeside(to, rootBeside(from));
export function forgetRootBeside(project: Project): void {
  writeRootBeside(project, {});
  // Nobody needs it, whether it is gone or not.
  unstored.delete(project.id);
}

export const areRootsStored = (): boolean => unstored.size === 0;
export function storeRootsAgain(): void { for (const again of [...unstored.values()]) again(); }
