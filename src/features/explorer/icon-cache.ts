import type { Entry } from '../../shared/contracts';
import { isIconKey, MAX_ICON_KEYS, type FileIcon } from '../../shared/icon-ipc';
import { extensionOf } from './metadata';

/** Requests made within this window go out together. */
export const ICON_BATCH_MS = 30;
const DEFAULT_LIMIT = 512;

export type CachedIcon = { readonly url: string; readonly typeName: string };
export type IconCache = {
  get(key: string): CachedIcon | undefined;
  request(key: string): void;
  subscribe(listener: () => void): () => void;
};

/**
 * The key of an entry's Windows icon: `folder`, or the file's lower-case
 * `.ext`. Links, names without an extension and extensions the body would
 * reject have none, so one odd name cannot fail a whole request.
 */
export function iconKey(kind: Entry['kind'], name: string): string | null {
  if (kind === 'folder') return 'folder';
  if (kind !== 'file') return null;
  const extension = extensionOf(name);
  const key = extension === null ? null : `.${extension}`;
  return key !== null && isIconKey(key) ? key : null;
}

/**
 * Icons by key, fetched in batches of up to 64 keys gathered for 30 ms. The
 * RGBA rows are turned into URLs by `toUrl` when they arrive. A key that
 * fails, or that the reply leaves out, is not asked for again. Beyond `limit`
 * icons the oldest is dropped.
 */
export function createIconCache(
  fetch: (keys: readonly string[]) => Promise<readonly FileIcon[]>,
  toUrl: (icon: FileIcon) => string,
  limit = DEFAULT_LIMIT,
): IconCache {
  const icons = new Map<string, CachedIcon>();
  const failed = new Set<string>();
  // Queued or in flight.
  const waiting = new Set<string>();
  const listeners = new Set<() => void>();
  let queue: string[] = [];
  let timer: ReturnType<typeof setTimeout> | undefined;

  const store = (key: string, icon: CachedIcon) => {
    icons.set(key, icon);
    for (const oldest of icons.keys()) {
      if (icons.size <= limit) break;
      icons.delete(oldest);
    }
  };
  const send = async (keys: readonly string[]) => {
    let reply: readonly FileIcon[] = [];
    try { reply = await fetch(keys); } catch { /* the lucide icons stay */ }
    const arrived = new Map(reply.map(icon => [icon.key, icon]));
    let stored = false;
    for (const key of keys) {
      waiting.delete(key);
      const icon = arrived.get(key);
      let url: string | undefined;
      try { url = icon && toUrl(icon); } catch { url = undefined; }
      if (icon && url) { store(key, { url, typeName: icon.typeName }); stored = true; }
      else failed.add(key);
    }
    if (stored) listeners.forEach(listener => listener());
  };
  const flush = () => {
    timer = undefined;
    const keys = queue;
    queue = [];
    for (let start = 0; start < keys.length; start += MAX_ICON_KEYS) void send(keys.slice(start, start + MAX_ICON_KEYS));
  };
  return {
    get: key => icons.get(key),
    request(key) {
      if (!isIconKey(key) || icons.has(key) || failed.has(key) || waiting.has(key)) return;
      waiting.add(key);
      queue.push(key);
      timer ??= setTimeout(flush, ICON_BATCH_MS);
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
  };
}
