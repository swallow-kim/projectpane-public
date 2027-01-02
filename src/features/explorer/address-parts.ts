import { t } from '../../shared/i18n';
import { isRemotePath } from '../../shared/remote-path';
import { folderName, isVolumeRoot, parentPath } from './navigation';

export type AddressSegment = {
  readonly label: string;
  readonly path: string;
  /** The top of a server, or a project root on one, which is drawn with the sign of a server. */
  readonly server?: true;
};
export type AddressParts = {
  /** The project root when the folder is the root or inside it. */
  readonly root: AddressSegment | null;
  /** Folders from the root (or, outside it, from the drive, share or server) down to the current one. */
  readonly segments: readonly AddressSegment[];
};

const trimmed = (path: string) => path.length > 1 ? path.replace(/[\\/]+$/, '') : path;
const comparable = (path: string) => isRemotePath(path) ? path : trimmed(path).replaceAll('/', '\\').toLowerCase();

/** The folder and its ancestors, outermost first. */
function ancestors(path: string): string[] {
  const chain = [path];
  for (let parent = parentPath(path); parent !== null && comparable(parent) !== comparable(chain[0]!) && chain.length < 256; parent = parentPath(parent)) chain.unshift(parent);
  return chain;
}

/**
 * How the address shows a folder: inside the project root as the root followed
 * by the relative folders, elsewhere as the whole path.
 * With `homeRoot` the root is "This PC", above every drive and server. Windows
 * paths compare without case; a root with or without its last separator is the
 * same folder.
 */
export function addressParts(path: string, projectRoot: string | undefined, projectName: string | undefined, homeRoot = false): AddressParts {
  // A project rooted at "This PC" holds every folder: the drive or share follows the project's name.
  const home: AddressSegment | null = homeRoot ? { label: projectName || t("내 PC", "This PC"), path: '' } : null;
  if (!path) return { root: home, segments: [] };
  const chain = ancestors(path);
  const segment = (item: string): AddressSegment => {
    if (isRemotePath(item)) return { label: folderName(item), path: item, ...(isVolumeRoot(item) ? { server: true } : {}) };
    return { label: parentPath(item) === null ? trimmed(item) || item : folderName(item), path: item };
  };
  const rootIndex = projectRoot ? chain.findIndex(item => comparable(item) === comparable(projectRoot)) : -1;
  if (rootIndex < 0) return { root: home, segments: chain.map(segment) };
  const root = chain[rootIndex]!;
  return { root: { label: projectName || folderName(root), path: root, ...(isRemotePath(root) ? { server: true } : {}) }, segments: chain.slice(rootIndex + 1).map(segment) };
}
