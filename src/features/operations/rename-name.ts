import type { Language } from '../../shared/i18n';
import { normalizeRelativePath } from '../../shared/projects-path';

// Preserve common compound archive extensions as one editable suffix. Unknown
// formats use the last dot; a leading dot alone is part of a dotfile's name.
const compounds = ['tar.gz', 'tar.bz2', 'tar.xz', 'tar.zst', 'tar.lz', 'tar.lzma', 'tar.Z'];
export function splitRenameName(name: string, folder = false) {
  if (folder) return { stem: name, extension: '' };
  const compound = compounds.find(suffix => name.length > suffix.length + 1 && name.toLowerCase().endsWith(`.${suffix.toLowerCase()}`));
  const dot = compound ? name.length - compound.length - 1 : name.lastIndexOf('.');
  return dot > 0 ? { stem: name.slice(0, dot), extension: name.slice(dot + 1) } : { stem: name, extension: '' };
}

export function joinRenameName(stem: string, extension: string, folder = false) {
  return !folder && extension ? `${stem}.${extension}` : stem;
}

/** Whether a file gets another extension with its new name; letter case does not count. */
export function changesExtension(from: string, to: string, folder: boolean): boolean {
  return !folder && splitRenameName(to).extension.toLowerCase() !== splitRenameName(from).extension.toLowerCase();
}
/** The start of `text` that fits in `limit` UTF-16 units, cut between characters. */
function cut(text: string, limit: number): string {
  let end = 0;
  for (const char of text) { if (end + char.length > limit) break; end += char.length; }
  return text.slice(0, end);
}
/**
 * The `number`th name, from 1, for a copy of `name`, as Explorer names one: `report - Copy.txt`, then
 * `report - Copy (2).txt`. The service names copies the same way (src-tauri/src/services/copy_jobs/names.rs).
 */
export function copyName(name: string, folder: boolean, language: Language, number: number): string {
  const suffix = ` - ${language === 'ko' ? '복사본' : 'Copy'}${number > 1 ? ` (${number})` : ''}`;
  const room = 255 - suffix.length;
  let { stem, extension } = splitRenameName(name, folder);
  // An extension with no room beside the suffix is cut like the rest of the name.
  if (extension.length + 1 >= room) { stem = name; extension = ''; }
  return joinRenameName(cut(stem, room - (extension ? extension.length + 1 : 0)) + suffix, extension);
}

export function validRenameName(name: string): boolean {
  try {
    if (!name || name.length > 255 || /[/\\]/.test(name) || normalizeRelativePath(name) !== name) return false;
    const stem = name.split('.')[0]?.replace(/ +$/, '') ?? '';
    return !stem || normalizeRelativePath(stem) === stem;
  } catch { return false; }
}
