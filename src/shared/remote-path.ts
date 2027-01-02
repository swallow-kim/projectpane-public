import { IpcFault } from './fault';

// Paths on a server look like `sftp://web/var/www`: the server's name in the
// list of servers, then an absolute path taken as it is, without % codes.
// `domain::remote` in Rust follows the same rules and the same test table.
const PREFIX = 'sftp://';
const SERVER = /^[A-Za-z0-9._][A-Za-z0-9._-]{0,254}$/;
/** With the name of the server: no request takes more. */
const MAX_ADDRESS_BYTES = 32_768;
const bytes = new TextEncoder();

export interface RemotePath { readonly server: string; readonly path: string }

/** Whether the text names a place on a server; it may still be wrong, see `parseRemotePath`. */
export const isRemotePath = (text: string): boolean => text.startsWith(PREFIX);

/** Reads a path that was told or made here. A backslash is a letter like any other: Linux has names with it. */
export const parseRemotePath = (text: string): RemotePath | null => parse(text, () => '/');

/** Reads what a person has typed. After a drive a backslash stands between two folders too, as Windows writes it. */
export const typedRemotePath = (text: string): RemotePath | null => parse(text, path => /^\/[A-Za-z]:([/\\]|$)/.test(path) ? /[/\\]/ : '/');

function parse(text: string, between: (path: string) => string | RegExp): RemotePath | null {
  if (!isRemotePath(text)) return null;
  const rest = text.slice(PREFIX.length);
  const slash = rest.indexOf('/');
  const server = slash < 0 ? rest : rest.slice(0, slash);
  const path = slash < 0 ? '/' : rest.slice(slash);
  if (!SERVER.test(server) || path.includes('\0') || bytes.encode(text).length > MAX_ADDRESS_BYTES) return null;
  const parts: string[] = [];
  for (const part of path.split(between(path))) {
    if (part === '..') parts.pop();
    else if (part !== '' && part !== '.') parts.push(part);
  }
  return { server, path: `/${parts.join('/')}` };
}

export const showRemotePath = ({ server, path }: RemotePath): string => `${PREFIX}${server}${path}`;

/** Whether the path begins with a drive such as `/C:`, as OpenSSH for Windows writes it. */
export const hasDrive = (path: string): boolean => /^\/[A-Za-z]:(\/|$)/.test(parseRemotePath(path)?.path ?? '');

/** Reads what a person has typed to go on from `folder`, which is known and stays as it is: a name on Linux can look like a path of Windows. */
export const typedBelow = (folder: string, text: string): RemotePath | null => parseRemotePath(`${folder}/${hasDrive(folder) ? text.replaceAll('\\', '/') : text}`);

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
