import { t, locale, getLanguage } from '../../shared/i18n';
const knownTypes: Readonly<Record<string, readonly [string, string]>> = {
  txt: ['텍스트 문서', 'Text document'], md: ['Markdown 문서', 'Markdown document'], pdf: ['PDF 문서', 'PDF document'],
  doc: ['Word 문서', 'Word document'], docx: ['Word 문서', 'Word document'], xls: ['Excel 문서', 'Excel workbook'], xlsx: ['Excel 문서', 'Excel workbook'],
  ppt: ['PowerPoint 문서', 'PowerPoint presentation'], pptx: ['PowerPoint 문서', 'PowerPoint presentation'],
  png: ['PNG 이미지', 'PNG image'], jpg: ['JPEG 이미지', 'JPEG image'], jpeg: ['JPEG 이미지', 'JPEG image'], gif: ['GIF 이미지', 'GIF image'],
  zip: ['ZIP 압축 파일', 'ZIP archive'], exe: ['응용 프로그램', 'Application'], lnk: ['바로 가기', 'Shortcut'],
};

/** The lower-cased text after a name's last dot; `null` for `README`, `.gitignore` and `name.`. */
export function extensionOf(name: string): string | null {
  const dot = name.lastIndexOf('.');
  return dot <= 0 || dot === name.length - 1 ? null : name.slice(dot + 1).toLowerCase();
}

/** Windows' type names follow the Windows display language, which the webview reports. */
function windowsLanguageShown(): boolean {
  const reported: unknown = globalThis.navigator?.language;
  return typeof reported === 'string' && reported.slice(0, 2).toLowerCase() === getLanguage();
}

/** `windowsName` is Windows' own name for the type, used while the app shows Windows' language. */
export function typeLabel(kind: string, name: string, windowsName?: string): string {
  if (windowsName && (kind === 'file' || kind === 'folder') && windowsLanguageShown()) return windowsName;
  if (kind === 'folder') return t('폴더', 'Folder');
  if (kind === 'link') return t('링크', 'Link');
  if (kind !== 'file') return t('확인 불가', 'Unknown');
  const extension = extensionOf(name);
  if (extension === null) return t('파일', 'File');
  const label = Object.hasOwn(knownTypes, extension) ? knownTypes[extension] : undefined;
  return label ? t(...label) : t('{extension} 파일', '{extension} file', { extension: extension.toUpperCase() });
}

/** The permissions of an entry on a server as `ls` writes them: `rwxr-xr-x`. */
export function permissionsText(mode: number): string {
  // Set user, set group and sticky take the place of the right to run, with a capital letter where that right is missing.
  return [[0o4000, 's'], [0o2000, 's'], [0o1000, 't']].map(([bit, letter], index) => {
    const rights = mode >> (6 - 3 * index) & 0o7, special = (mode & Number(bit)) !== 0, runs = (rights & 0o1) !== 0;
    const last = special ? runs ? String(letter) : String(letter).toUpperCase() : runs ? 'x' : '-';
    return `${rights & 0o4 ? 'r' : '-'}${rights & 0o2 ? 'w' : '-'}${last}`;
  }).join('');
}

export function formatModifiedAt(value: number | null): string {
  if (value === null || !Number.isFinite(value)) return '—';
  const date = new Date(value);
  if (!Number.isFinite(date.getTime())) return '—';
  const pad = (part: number) => String(part).padStart(2, '0');
  return `${String(date.getFullYear()).padStart(4, '0')}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}
export function formatSize(bytes: number | null): string {
  if (bytes === null) return '—';
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KiB', 'MiB', 'GiB', 'TiB', 'PiB'];
  let value = bytes / 1024, unit = 0;
  while (value >= 1024 && unit < units.length - 1) { value /= 1024; unit++; }
  return `${value.toLocaleString(locale(), { maximumFractionDigits: 1 })} ${units[unit]}`;
}
