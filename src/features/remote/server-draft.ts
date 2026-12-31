import { t } from '../../shared/i18n';
import type { SavedServer } from '../../shared/remote-ipc';

/** The form of `ServerDialog` as it is typed. */
export interface ServerDraft {
  readonly host: string;
  readonly port: string;
  readonly user: string;
  /** `null` until one is typed: then the address gives the name. */
  readonly name: string | null;
  readonly startPath: string;
  readonly login: SavedServer['auth']['kind'];
  readonly keyFile: string;
}
export type DraftProblems = Partial<Record<'host' | 'port' | 'user' | 'name' | 'startPath' | 'keyFile', string>>;

export const EMPTY_DRAFT: ServerDraft = { host: '', port: '22', user: '', name: null, startPath: '', login: 'auto', keyFile: '' };
const MAX_BYTES = 255;
const bytes = (text: string) => new TextEncoder().encode(text).length;

export function draftOf(server: SavedServer): ServerDraft {
  return { host: server.host, port: String(server.port), user: server.user, name: server.name, startPath: server.startPath,
    login: server.auth.kind, keyFile: server.auth.kind === 'key_file' ? server.auth.path : '' };
}

/** `web-01` for `web-01.example.com`; an address of numbers stays whole. */
export function suggestedName(host: string): string {
  const typed = host.trim();
  const short = /^[\d.]+$/.test(typed) || typed.includes(':') ? typed : typed.split('.')[0];
  return short.replace(/[^A-Za-z0-9._-]/g, '-').replace(/^-+/, '').slice(0, MAX_BYTES);
}

const nameOf = (draft: ServerDraft) => draft.name === null ? suggestedName(draft.host) : draft.name.trim();
/** Without the quotes of "Copy as path". */
export const keyFileOf = (draft: ServerDraft) => draft.keyFile.trim().replace(/^"(.*)"$/, '$1');

/** The rules of `SavedServer::validate`, each with its own words. An empty field is no problem yet. */
export function draftProblems(draft: ServerDraft): DraftProblems {
  const problems: DraftProblems = {};
  const host = draft.host.trim(), port = draft.port.trim(), user = draft.user.trim(), name = nameOf(draft), start = draft.startPath.trim(), keyFile = keyFileOf(draft);
  if (host && (!/^[A-Za-z0-9._:%][A-Za-z0-9._:%-]*$/.test(host) || host.length > MAX_BYTES)) {
    problems.host = t('서버 이름이나 IP 주소만 입력하세요. 예: web-01.example.com', 'Enter only the server’s name or IP address, for example web-01.example.com.');
  } else if (host.split(':').length === 2) {
    // An IPv6 address has more than one colon.
    problems.host = t('포트는 옆의 포트 칸에 입력하세요.', 'Enter the port in the field next to it.');
  }
  if (port && (!/^\d{1,5}$/.test(port) || Number(port) < 1 || Number(port) > 65_535)) problems.port = t('1~65535', '1 to 65535');
  // eslint-disable-next-line no-control-regex
  if (user && (/[\u0000-\u001f\u007f'`";&<>|(){}]/.test(user) || user.endsWith('\\') || user.split(/\s+/).some(part => part.startsWith('-')) || bytes(user) > MAX_BYTES)) {
    problems.user = t('사용자 이름에 쓸 수 없는 글자가 있습니다.', 'The user name has a character that cannot be used.');
  }
  if (/[^A-Za-z0-9._-]/.test(name)) problems.name = t('영문, 숫자, . _ - 만 쓸 수 있습니다.', 'Use only letters, digits, dots, underscores and hyphens.');
  else if (name.startsWith('-')) problems.name = t('-로 시작하는 이름은 쓸 수 없습니다.', 'The name cannot start with a hyphen.');
  else if (name.length > MAX_BYTES) problems.name = t('이름이 너무 깁니다. 255자까지 쓸 수 있습니다.', 'The name is too long. Use up to 255 characters.');
  if (start && !start.startsWith('/')) {
    problems.startPath = t('/로 시작하는 전체 경로를 입력하세요.', 'Enter a full path that starts with /.');
  }
  if (draft.login === 'key_file' && keyFile && (!/^([A-Za-z]:[\\/]|\\\\[^\\])/.test(keyFile) || keyFile.includes('%') || keyFile.includes('${'))) {
    problems.keyFile = t('드라이브부터 전체 경로를 입력하세요. %와 ${ 는 쓸 수 없습니다.', 'Enter the full path from the drive on. % and ${ cannot be used.');
  }
  return problems;
}

/** The server to save, or `null` while something is missing or wrong. */
export function serverOf(draft: ServerDraft): SavedServer | null {
  const host = draft.host.trim(), user = draft.user.trim(), name = nameOf(draft), keyFile = keyFileOf(draft);
  if (!host || !user || !name || !draft.port.trim() || (draft.login === 'key_file' && !keyFile) || Object.keys(draftProblems(draft)).length > 0) return null;
  return { name, host, port: Number(draft.port.trim()), user, startPath: draft.startPath.trim(),
    auth: draft.login === 'key_file' ? { kind: 'key_file', path: keyFile } : { kind: draft.login } };
}
