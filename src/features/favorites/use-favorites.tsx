import { t, useLanguage } from '../../shared/i18n';
import { createContext, useCallback, useContext, useEffect, useRef, useState } from 'react';
import { invoke } from '../../shared/client-log';
import { REMOTE_SERVERS } from '../../shared/features';
import { desktop } from '../../shared/ipc';
import { removeServerFavorite, saveServerFavorite } from '../../shared/remote-ipc';
import { isRemotePath } from '../../shared/remote-path';
import { servers, useServers } from '../remote/server-list';
import { favoriteKey, MAX_FAVORITES, parseFavorites, type Favorite, type Favorites } from './favorites';

const saveFailed = () => t('즐겨찾기 저장을 확인하지 못했습니다. 다시 불러와 저장 상태를 확인하세요. 기존 목록은 보존됩니다.', 'Could not confirm that favorites were saved. Reload to check the saved state. The existing list is preserved.');
const loadFailed = () => t('즐겨찾기를 불러오지 못했습니다. 저장 파일은 변경하지 않았습니다. 다시 불러오거나 저장 경로의 권한을 확인하세요.', 'Could not load favorites. The saved file was not changed. Reload or check permissions for the save location.');

/**
 * The favorite folders of this PC, and the changes of all favorites. Those on
 * servers are kept with the servers, as older versions would refuse the whole
 * list for an address they do not know; `useFavorites` puts both together.
 */
export function useFavoritesStore() {
  useLanguage();
  const [value, setValue] = useState<Favorites | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<'save' | 'load' | null>(null);
  const pending = useRef<Promise<void> | null>(null);
  const failedSave = useRef(false);
  const mounted = useRef(true);
  const current = useRef(value); current.current = value;
  /** One change or reading at a time. Resolves to whether it has worked. */
  const run = useCallback((what: 'save' | 'load', act: () => Promise<void>) => {
    if (!desktop || pending.current) return Promise.resolve(false);
    setBusy(true); setError(null);
    let success = false;
    const work = (async () => {
      try {
        await act();
        failedSave.current = false; success = true;
      } catch {
        if (what === 'save') failedSave.current = true;
        if (mounted.current) setError(what);
      } finally { pending.current = null; if (mounted.current) setBusy(false); }
    })();
    pending.current = work;
    return work.then(() => success);
  }, []);
  const take = async (reply: Promise<unknown>) => {
    const result = parseFavorites(await reply);
    if (mounted.current) { current.current = result; setValue(result); }
  };
  const reload = useCallback(() => run('load', async () => {
    await take(invoke('list_favorites'));
    // Only if they have been asked for already: this also runs when the app starts.
    if (servers.asked()) await servers.refresh();
  }), [run]);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const saveHere = (change: (folders: readonly Favorite[]) => readonly Favorite[]) => {
    const now = current.current!;
    return take(invoke('save_favorites', { request: { expectedRevision: now.revision, folders: change(now.folders) } }));
  };
  const drop = async (folder: Favorite) => {
    if (!isRemotePath(folder.path)) return saveHere(folders => folders.filter(item => item.path !== folder.path));
    await removeServerFavorite(folder.path);
    await servers.refresh();
  };
  /** Adds a folder, or puts it in the place of `old`. */
  const save = (folder: Favorite, old?: Favorite) => {
    const onServer = isRemotePath(folder.path), moves = old !== undefined && isRemotePath(old.path) !== onServer;
    const replaced = moves ? undefined : old;
    // Not before those of this PC are there.
    if (!current.current && (moves || !onServer)) return Promise.resolve(false);
    return run('save', async () => {
      if (onServer) {
        await saveServerFavorite(folder, replaced?.path ?? null);
        await servers.refresh();
      } else await saveHere(folders => replaced ? folders.map(item => item.path === replaced.path ? folder : item) : [...folders, folder]);
      // Only now, so that it is never in neither place.
      if (moves) await drop(old);
    });
  };
  const remove = (folder: Favorite) => run('save', () => drop(folder));
  const flush = useCallback(async (milliseconds: number) => {
    const work = pending.current;
    if (!work) return !failedSave.current;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const done = await Promise.race([work.then(() => true), new Promise<boolean>(resolve => { timer = setTimeout(() => resolve(false), milliseconds); })]);
    clearTimeout(timer);
    return done && !failedSave.current;
  }, []);
  return { here: value?.folders ?? [], ready: value !== null, busy, error: error === null ? null : error === 'save' ? saveFailed() : loadFailed(), reload, save, remove, flush };
}
export type FavoritesStore = ReturnType<typeof useFavoritesStore>;
export const FavoritesContext = createContext<FavoritesStore | null>(null);
/** The favorite folders of this PC. */
export const useFavoritesHere = () => useContext(FavoritesContext);

/** All favorite folders. Those on servers are read once a component has `wanted` them. */
export function useFavorites(wanted: boolean) {
  const store = useContext(FavoritesContext);
  const known = useServers(REMOTE_SERVERS && wanted);
  if (!store) return null;
  const { here, ready, error } = store;
  const onServers = known.list?.favorites ?? [], folders: readonly Favorite[] = [...here, ...onServers];
  const missing = known.failed || Boolean(known.list?.fault);
  return { ...store, folders, error: error ?? (missing ? loadFailed() : null), loading: !ready || (REMOTE_SERVERS && !known.list && !known.failed),
    /** Whether the favorites like this one, on servers or of this PC, are there. */
    knows: (path: string) => isRemotePath(path) ? known.list !== null : ready,
    /** Whether there can be no more like this one. */
    isFull: (path: string) => (isRemotePath(path) ? onServers : here).length >= MAX_FAVORITES,
    find: (path: string) => { try { const key = favoriteKey(path); return folders.find(folder => favoriteKey(folder.path) === key); } catch { return undefined; } } };
}
