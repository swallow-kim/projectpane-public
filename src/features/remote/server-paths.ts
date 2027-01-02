import type { Entry } from '../../shared/contracts';
import { namesBelow } from '../../shared/folder-path';
import { joinRemote, parseRemotePath } from '../../shared/remote-path';
import { nameOfEntryId } from '../explorer/navigation';
import { resolveNavigationPath } from '../explorer/navigation-path';

/**
 * What "copy server path" puts on the clipboard for these entries of `folder`:
 * their paths on the server itself, one to a line. For a single entry that no
 * path can name it is the name as `shown`. Null when there is nothing right to
 * copy, as for several entries with such a one among them.
 */
export function serverPaths(folder: string, entryIds: readonly string[], shown?: Pick<Entry, 'id' | 'name'>): { readonly paths: string } | { readonly name: string } | null {
  if (!parseRemotePath(folder) || !entryIds.length) return null;
  const names = entryIds.map(id => nameOfEntryId(id));
  if (names.every(name => name !== null)) return { paths: names.map(name => parseRemotePath(joinRemote(folder, name))!.path).join('\r\n') };
  return entryIds.length === 1 && shown?.id === entryIds[0] ? { name: shown.name } : null;
}

/**
 * The same from the folder `root` on. Where the address bar would take that for
 * something else, such as `C:/Work` for a folder of this PC, it is the whole
 * address. Null when one of them is not below `root` or no path can name it.
 */
export function relativeServerPaths(root: string, folder: string, entryIds: readonly string[]): string | null {
  const lines = entryIds.map(id => {
    const name = nameOfEntryId(id);
    if (name === null) return '';
    const address = joinRemote(folder, name), line = namesBelow(root, address)?.join('/');
    return !line || leadsTo(address, line, root) ? line ?? '' : address;
  });
  return lines.length && lines.every(Boolean) ? lines.join('\r\n') : null;
}

function leadsTo(address: string, line: string, root: string): boolean {
  try { return resolveNavigationPath(line, root) === address; } catch { return false; }
}
