import { useEffect, useSyncExternalStore } from 'react';
import type { Entry } from '../../shared/contracts';
import { fetchFileIcons, type FileIcon } from '../../shared/icon-ipc';
import { createIconCache, iconKey, type IconCache } from './icon-cache';
import { FileIcon as DrawnFileIcon, FolderIcon, LinkIcon, UnknownFileIcon } from '../../shared/icons';
const icons = { folder: FolderIcon, file: DrawnFileIcon, link: LinkIcon, unknown: UnknownFileIcon };

/** Draws Windows' RGBA rows once, as a URL an `<img>` can show. */
function iconUrl(icon: FileIcon): string {
  const canvas = document.createElement('canvas');
  canvas.width = icon.width;
  canvas.height = icon.height;
  const context = canvas.getContext('2d');
  if (!context) throw new Error('canvas_unavailable');
  context.putImageData(new ImageData(Uint8ClampedArray.from(icon.rgba), icon.width, icon.height), 0, 0);
  return canvas.toDataURL();
}

// One cache for every pane: a type's icon is the same wherever it is listed.
const fileIcons = createIconCache(fetchFileIcons, iconUrl);
let arrivals = 0;
fileIcons.subscribe(() => { arrivals++; });

/** The shared icon cache; the caller renders again whenever icons arrive. */
export function useFileIcons(): IconCache {
  useSyncExternalStore(fileIcons.subscribe, () => arrivals);
  return fileIcons;
}

/** Windows' icon for the entry's type once it has arrived; until then, and for links, the drawn icon. */
export function EntryIcon({ kind, name }: { readonly kind: Entry['kind']; readonly name: string }) {
  const key = iconKey(kind, name);
  const icon = useSyncExternalStore(fileIcons.subscribe, () => key === null ? undefined : fileIcons.get(key));
  useEffect(() => { if (key !== null && !icon) fileIcons.request(key); }, [key, icon]);
  if (icon) return <img className="entry-icon" src={icon.url} width={16} height={16} alt="" />;
  const Icon = icons[kind];
  return <Icon className={kind === 'folder' ? 'entry-icon folder' : 'entry-icon file'} />;
}
