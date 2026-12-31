import { z } from 'zod';
import { invoke } from '../../shared/client-log';
import { t } from '../../shared/i18n';
import { isRemotePath } from '../../shared/remote-path';
import { formatSize } from '../explorer/metadata';

/**
 * "This PC" is the location above every drive. A tab shows it when it has no
 * folder: its path is the empty string, which project files already store as
 * an empty tab, so older versions read such a tab as before.
 */
export const HOME = '';
export const homeLabel = () => t("내 PC", "This PC");

const kinds = ['fixed', 'removable', 'optical', 'ram', 'network_drive', 'network_location', 'wsl', 'unknown'] as const;
const placeSchema = z.strictObject({ path: z.string().min(1).max(32_768), name: z.string().min(1).max(260), kind: z.enum(kinds), target: z.string().max(32_768).nullable() });
const detailsSchema = z.strictObject({ label: z.string().max(260).nullable(), freeBytes: z.number().int().nonnegative().nullable(), totalBytes: z.number().int().nonnegative().nullable() }).nullable();
export type Place = z.infer<typeof placeSchema>;
export type PlaceDetails = NonNullable<z.infer<typeof detailsSchema>>;
export type PlaceGroup = 'drives' | 'network' | 'wsl';

/** Drives, the network locations added in File Explorer and WSL distributions. Nothing is opened to list them. */
let listing: Promise<readonly Place[]> | null = null;
export function listPlaces(call: typeof invoke = invoke): Promise<readonly Place[]> {
  const read = () => call('list_places').then(value => z.array(placeSchema).max(256).parse(value));
  if (call !== invoke) return read();
  // Panes that ask together share one read.
  if (listing) return listing;
  const asked = listing = read(), done = () => { if (listing === asked) listing = null; };
  asked.then(done, done);
  return asked;
}
/** The volume name and space of a drive; null when the drive gives none in time. */
const asking = new Map<string, Promise<PlaceDetails | null>>();
/** Every pane showing "This PC" asks at once; they share one question per drive. */
export function placeDetails(path: string, call: typeof invoke = invoke): Promise<PlaceDetails | null> {
  const key = path.toLowerCase(), pending = call === invoke ? asking.get(key) : undefined;
  if (pending) return pending;
  const asked = call('place_details', { path }).then(value => detailsSchema.parse(value));
  if (call !== invoke) return asked;
  const done = () => { if (asking.get(key) === asked) asking.delete(key); };
  asking.set(key, asked);
  asked.then(done, done);
  return asked;
}

export const isDrive = (place: Place) => /^[a-z]:\\$/i.test(place.path);
export const placeGroup = (place: Place): PlaceGroup => place.kind === 'wsl' ? 'wsl' : place.kind === 'network_location' ? 'network' : 'drives';
export const groupLabel = (group: PlaceGroup) => group === 'drives' ? t("드라이브", "Drives") : group === 'network' ? t("네트워크 위치", "Network locations") : 'WSL';
/** The row id of a place, also what a move up from that place focuses. Names of servers can differ in case only. */
export const placeId = (path: string) => { const place = path.replace(/[\\/]+$/, ''); return `place:${isRemotePath(path) ? place : place.toLowerCase()}`; };

export function kindLabel(kind: Place['kind']): string {
  switch (kind) {
    case 'fixed': return t("로컬 디스크", "Local disk");
    case 'removable': return t("이동식 디스크", "Removable disk");
    case 'optical': return t("CD/DVD 드라이브", "CD/DVD drive");
    case 'ram': return t("RAM 디스크", "RAM disk");
    case 'network_drive': return t("네트워크 드라이브", "Network drive");
    case 'network_location': return t("네트워크 위치", "Network location");
    case 'wsl': return t("WSL 배포판", "WSL distribution");
    default: return t("드라이브", "Drive");
  }
}
/** `Data (D:)` for a named drive, `로컬 디스크 (C:)` for an unnamed one, the given name for anything else. */
export function placeTitle(place: Place, details: PlaceDetails | null | undefined): string {
  if (!isDrive(place)) return place.name;
  return `${details?.label || kindLabel(place.kind)} (${place.name})`;
}
/** `120 GiB 남음 / 465 GiB`, or nothing while unknown. */
export function spaceText(details: PlaceDetails | null | undefined): string {
  if (!details || details.freeBytes === null || details.totalBytes === null) return '';
  return t('{free} 남음 / {total}', '{free} free of {total}', { free: formatSize(details.freeBytes), total: formatSize(details.totalBytes) });
}
