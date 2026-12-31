import type { Entry } from '../../shared/contracts';
import { joinRemote, parseRemotePath } from '../../shared/remote-path';
import { nameOfEntryId } from '../explorer/navigation';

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
