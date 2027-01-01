import type { Entry } from '../../shared/contracts';
import { isRemotePath, parseRemotePath } from '../../shared/remote-path';
import type { ServerItems, TransferChoice } from '../../shared/remote-files-ipc';
import { nameOfEntryId } from '../explorer/navigation';

/** Why something is not done. Items are cut only on this PC or on one server. */
export type RefusalReason = 'cut_across';
/** `local` is for the rest of the app, the others are the kinds of jobs with servers. */
export type TransferKind = 'local' | 'upload' | 'download' | 'server_copy' | 'server_move';

/** The name of the server a folder is on, or null for one of this PC. */
const serverOf = (folder: string) => isRemotePath(folder) ? parseRemotePath(folder)?.server ?? '' : null;

/** What it takes to copy or cut items from the folder `from` to the folder `to`. */
export function transferKind(from: string, to: string, action: 'copy' | 'cut'): TransferKind | { readonly refused: RefusalReason } {
  const source = serverOf(from), target = serverOf(to);
  if (source === null && target === null) return 'local';
  if (action === 'cut') return source === target ? 'server_move' : { refused: 'cut_across' };
  return source === null ? 'upload' : target === null ? 'download' : 'server_copy';
}

/** What the person can choose for names that are taken. The app replaces no file of this PC. */
export const choicesFor = (kind: TransferKind): readonly TransferChoice[] => kind === 'download' ? ['skip', 'new_name'] : ['skip', 'new_name', 'overwrite'];

/** What the row of an entry shows. One that is not kept any more could be anything. */
const kindShown = (entry: Entry | undefined): Entry['kind'] => entry?.remote?.link ? 'link' : entry?.kind ?? 'unknown';

/** These entries of `folder`, a folder on a server; null when a path cannot hold one of their names, or without any. */
export function serverItems(folder: string, entryIds: readonly string[], shown: (id: string) => Entry | undefined): ServerItems | null {
  const names = entryIds.map(nameOfEntryId).filter(name => name !== null);
  return names.length > 0 && names.length === entryIds.length ? { folder, names, kinds: entryIds.map(id => kindShown(shown(id))) } : null;
}
