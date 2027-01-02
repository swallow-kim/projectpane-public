import { normalizeAbsolutePath, toPathRef } from './projects-path';
import { isRemotePath, parseRemotePath, showRemotePath } from './remote-path';

// Folders of this PC and of servers, compared with each other. On this PC case
// makes no difference (but in a WSL distribution), on a server it does.

/** `path` as the names below `root`; null when it is not in `root` or not a path the app can compare. */
export function namesBelow(root: string, path: string): readonly string[] | null {
  if (isRemotePath(root) || isRemotePath(path)) return remoteNamesBelow(root, path);
  try {
    const ref = toPathRef(root, path);
    return ref.kind === 'relative' ? ref.value.split('\\').filter(Boolean) : null;
  } catch { return null; }
}
function remoteNamesBelow(root: string, path: string): readonly string[] | null {
  const from = parseRemotePath(root), to = parseRemotePath(path);
  if (!from || !to || from.server !== to.server) return null;
  const above = from.path.split('/').filter(Boolean), all = to.path.split('/').filter(Boolean);
  return above.every((name, index) => name === all[index]) ? all.slice(above.length) : null;
}

export function samePath(a: string, b: string): boolean { return namesBelow(a, b)?.length === 0; }

/** The place that `names` lead to from the folder `root`; they are separated as they are in paths of its kind. */
export function pathBelow(root: string, names: string): string {
  const separator = isRemotePath(root) ? '/' : '\\';
  return names === '' ? root : root + (root.endsWith(separator) ? '' : separator) + names;
}

/** The drive, the share or the top of the server that holds `path`. */
export function volumeRoot(path: string): string | null {
  const place = parseRemotePath(path);
  if (place) return showRemotePath({ server: place.server, path: '/' });
  try {
    const full = normalizeAbsolutePath(path);
    return /^[A-Z]:\\/.exec(full)?.[0] ?? /^\\\\[^\\]+\\[^\\]+/.exec(full)?.[0] ?? null;
  } catch { return null; }
}
