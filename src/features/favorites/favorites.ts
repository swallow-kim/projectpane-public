import { z } from 'zod';
import { REMOTE_SERVERS } from '../../shared/features';
import { absoluteProjectPathSchema, normalizeAbsolutePath } from '../../shared/projects-path';
import { IpcFault } from '../../shared/fault';
import { isRemotePath, parseRemotePath, showRemotePath, typedRemotePath } from '../../shared/remote-path';
import { folderName } from '../explorer/navigation';

/** At most so many folders of this PC, and as many on servers. */
export const MAX_FAVORITES = 128;
const nameSchema = z.string().min(1).refine(value => [...value].length <= 128 && value.trim().length > 0 && !/[\x00-\x1f\x7f-\x9f]/.test(value));
export const favoriteSchema = z.strictObject({ name: nameSchema, path: absoluteProjectPathSchema });
export const favoritesSchema = z.strictObject({ schemaVersion: z.literal(1), revision: z.number().int().min(0).max(Number.MAX_SAFE_INTEGER), folders: z.array(favoriteSchema).max(MAX_FAVORITES) });
export type Favorite = z.infer<typeof favoriteSchema>;
export type Favorites = z.infer<typeof favoritesSchema>;
/** The same for two spellings of one folder. Throws when it is no folder. */
export function favoriteKey(path: string): string {
  if (!isRemotePath(path)) return normalizeAbsolutePath(path).toLowerCase();
  const remote = parseRemotePath(path);
  if (!remote) throw new IpcFault('invalid_path');
  return showRemotePath(remote);
}
/** What a new favorite is called. */
export function favoriteName(path: string): string {
  const name = folderName(path);
  return [...(name.trim() ? name : path)].slice(0, 128).join('');
}
/** What was typed as a favorite, or null when it cannot be one. `old` is the path before, which stays as it is while nobody edits it. */
export function typedFavorite(typed: string, path: string, old?: string): Favorite | null {
  const name = nameSchema.safeParse(typed.trim());
  if (!name.success) return null;
  const remote = REMOTE_SERVERS ? (path === old ? parseRemotePath : typedRemotePath)(path) : null;
  if (remote) return { name: name.data, path: showRemotePath(remote) };
  return absoluteProjectPathSchema.safeParse(path).success ? { name: name.data, path: normalizeAbsolutePath(path) } : null;
}
export function parseFavorites(input: unknown): Favorites {
  const parsed = favoritesSchema.safeParse(input);
  if (!parsed.success || new TextEncoder().encode(JSON.stringify(parsed.data)).length > 256 * 1024
    || new Set(parsed.data.folders.map(folder => favoriteKey(folder.path))).size !== parsed.data.folders.length) throw new IpcFault('protocol_error');
  return { ...parsed.data, folders: parsed.data.folders.map(folder => ({ ...folder, path: normalizeAbsolutePath(folder.path) })) };
}
