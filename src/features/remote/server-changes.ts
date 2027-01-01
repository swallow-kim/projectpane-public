import type { SavedServer } from '../../shared/remote-ipc';
import { parseRemotePath } from '../../shared/remote-path';

// An entry of the list can lead to another computer or user once its login was
// changed, and to none once it was removed. What the window keeps of a server
// goes by its name alone: the rows of its folders, and what was copied there.

type Listener = (server: string) => void;
const listeners = new Set<Listener>();

/** `listener` is called with the name of a server from which on nothing kept of it counts any more. Returns what ends that. */
export function onServerChange(listener: Listener): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

/** How often each name has come to lead somewhere else. */
const changes = new Map<string, number>();
export function tellServerChange(server: string): void {
  changes.set(server, (changes.get(server) ?? 0) + 1);
  for (const listener of [...listeners]) listener(server);
}

/** For what takes a while before the servers of `folders` are asked. What it answers tells whether one of them is another one by then; a folder of this PC never is. */
export function noteServers(...folders: readonly string[]): () => boolean {
  const noted = folders.flatMap(folder => parseRemotePath(folder)?.server ?? []).map(server => [server, changes.get(server)] as const);
  return () => noted.some(([server, count]) => changes.get(server) !== count);
}

const keyFile = ({ auth }: SavedServer) => auth.kind === 'key_file' ? auth.path : null;
/** Whether both log in to the same place in the same way, whatever they are called and wherever they start. The core has the same rule. */
export const isSameLogin = (one: SavedServer, other: SavedServer): boolean => one.host === other.host && one.port === other.port
  && one.user === other.user && one.auth.kind === other.auth.kind && keyFile(one) === keyFile(other);
