import { IpcFault } from './fault';

// Paths on a server look like `sftp://web/var/www`: the server's name in the
// list of servers, then an absolute path taken as it is, without % codes.
// `domain::remote` in Rust follows the same rules and the same test table.
const PREFIX = 'sftp://';
const SERVER = /^[A-Za-z0-9._][A-Za-z0-9._-]{0,254}$/;
const MAX_PATH_BYTES = 32_768;
const bytes = new TextEncoder();

export interface RemotePath { readonly server: string; readonly path: string }

/** Whether the text names a place on a server; it may still be wrong, see `parseRemotePath`. */
export const isRemotePath = (text: string): boolean => text.startsWith(PREFIX);

export function parseRemotePath(text: string): RemotePath | null {
  if (!isRemotePath(text)) return null;
  const rest = text.slice(PREFIX.length);
  const slash = rest.indexOf('/');
  const server = slash < 0 ? rest : rest.slice(0, slash);
  const typed = slash < 0 ? '/' : rest.slice(slash);
  if (!SERVER.test(server) || typed.includes('\0') || bytes.encode(typed).length > MAX_PATH_BYTES) return null;
  const parts: string[] = [];
  // After a drive a backslash stands between two folders too, as Windows writes it.
  for (const part of typed.split(/^\/[A-Za-z]:([/\\]|$)/.test(typed) ? /[/\\]/ : '/')) {
    if (part === '..') parts.pop();
    else if (part !== '' && part !== '.') parts.push(part);
  }
  return { server, path: `/${parts.join('/')}` };
}

export const showRemotePath = ({ server, path }: RemotePath): string => `${PREFIX}${server}${path}`;

/** Whether the path begins with a drive such as `/C:`, as OpenSSH for Windows writes it. */
export const hasDrive = (path: string): boolean => /^\/[A-Za-z]:(\/|$)/.test(parseRemotePath(path)?.path ?? '');

/** The place of `name` directly inside `folder`. */
export function joinRemote(folder: string, name: string): string {
  const parsed = parseRemotePath(folder);
  if (!parsed || name === '' || name === '.' || name === '..' || /[/\0]/.test(name)) throw new IpcFault('invalid_path');
  return showRemotePath({ server: parsed.server, path: `${parsed.path === '/' ? '' : parsed.path}/${name}` });
}

/** The folder above, or null at the top of the server. */
export function remoteParent(path: string): string | null {
  const parsed = parseRemotePath(path);
  if (!parsed || parsed.path === '/') return null;
  return showRemotePath({ server: parsed.server, path: parsed.path.slice(0, parsed.path.lastIndexOf('/')) || '/' });
}
