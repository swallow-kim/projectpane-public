import { describe, expect, it } from 'vitest';
import table from '../../src-tauri/tests/fixtures/remote-paths.json';
import { parsePath } from './contracts';
import { IpcFault } from './fault';
import { hasDrive, isRemotePath, joinRemote, parseRemotePath, remoteParent, typedRemotePath } from './remote-path';

const code = (run: () => unknown) => { try { run(); } catch (error) { if (error instanceof IpcFault) return error.code; throw error; } return null; };
const text = (parsed: ReturnType<typeof parseRemotePath>) => parsed && `sftp://${parsed.server}${parsed.path}`;

describe('paths on a server', () => {
  // The same table as `domain::remote` in Rust.
  it.each(table)('reads $in as $out', ({ in: input, out }) => {
    expect(isRemotePath(input)).toBe(out !== 'local');
    expect(text(parseRemotePath(input))).toBe(out === 'local' ? null : out);
  });
  // `typed` is there where it is another place than `out`.
  it.each(table)('takes $in for a place that somebody has typed', ({ in: input, out, typed = out }) => {
    expect(text(typedRemotePath(input))).toBe(typed === 'local' ? null : typed);
  });

  // Names on Linux can look like paths of Windows.
  it('reads a path that was told as the same one', () => {
    for (const name of ['C:\\..\\report', 'C:\\', 'C:', 'a\\..\\b']) {
      const path = joinRemote('sftp://web/', name);
      expect(text(parseRemotePath(path))).toBe(path);
      expect(remoteParent(joinRemote(path, 'x'))).toBe(path);
    }
  });

  it('takes a server name of 255 characters and 32768 bytes with the name of the server, and no more', () => {
    expect(parseRemotePath(`sftp://${'a'.repeat(255)}/`)?.server).toHaveLength(255);
    expect(parseRemotePath(`sftp://${'a'.repeat(256)}/`)).toBeNull();
    const long = `sftp://web/${'한'.repeat(10_918)}/ab`;
    expect(text(parseRemotePath(long))).toBe(long);
    // What is taken here can also be read.
    expect(parsePath(long)).toBe(long);
    for (const longer of [`${long}c`, long.replace('web', 'web2')]) expect(parseRemotePath(longer)).toBeNull();
  });

  it('joins one name and refuses what would leave the folder', () => {
    expect(joinRemote('sftp://web', 'a')).toBe('sftp://web/a');
    expect(joinRemote('sftp://web/var/', '-n 한글;$(x)')).toBe('sftp://web/var/-n 한글;$(x)');
    expect(joinRemote('sftp://web/var', '...')).toBe('sftp://web/var/...');
    for (const name of ['', '.', '..', 'a/b', '/', 'a\0b']) expect(code(() => joinRemote('sftp://web/var', name))).toBe('invalid_path');
    expect(code(() => joinRemote('C:\\work', 'a'))).toBe('invalid_path');
  });

  it('goes up to the top folder of the server and stops there', () => {
    expect(remoteParent('sftp://web/var/www')).toBe('sftp://web/var');
    expect(remoteParent('sftp://web/var')).toBe('sftp://web/');
    expect(remoteParent('sftp://web/')).toBeNull();
    expect(remoteParent('sftp://web')).toBeNull();
    expect(remoteParent('C:\\work')).toBeNull();
  });

  it('knows a server with Windows by the drive in its paths', () => {
    for (const path of ['sftp://web/C:', 'sftp://web/C:/', 'sftp://web/d:/Users/deploy']) expect(hasDrive(path), path).toBe(true);
    for (const path of ['sftp://web/', 'sftp://web/C', 'sftp://web/C:x/y', 'sftp://web/C:\\x', 'sftp://web/1:/x', 'sftp://web/srv/C:/x', 'sftp://web', 'C:/Users', 'C:\\Users']) expect(hasDrive(path), path).toBe(false);
  });
});
