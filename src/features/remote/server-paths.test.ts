import { describe, expect, it } from 'vitest';
import { entryIdForName } from '../explorer/navigation';
import { resolveNavigationPath } from '../explorer/navigation-path';
import { relativeServerPaths, serverPaths } from './server-paths';

const id = (name: string) => entryIdForName(name, 'sftp://test-server/');
// `a`, a byte that is not UTF-8, `b`.
const LOCKED = 'r-61ff62';

describe('the text for the paths of entries on a server', () => {
  it('has the path on the server itself, one to a line', () => {
    expect(serverPaths('sftp://test-server/srv', [id('site')])).toEqual({ paths: '/srv/site' });
    expect(serverPaths('sftp://test-server/', [id('srv'), id('사진 1.jpg')])).toEqual({ paths: '/srv\r\n/사진 1.jpg' });
    expect(serverPaths('sftp://test-server/a\\b', [id('c\\d')])).toEqual({ paths: '/a\\b/c\\d' });
  });
  it('is only the name as it is shown for one entry that no path can name', () => {
    expect(serverPaths('sftp://test-server/srv', [LOCKED], { id: LOCKED, name: 'a\\xFFb' })).toEqual({ name: 'a\\xFFb' });
    // Another entry is the focused one, so nobody knows how it is shown.
    expect(serverPaths('sftp://test-server/srv', [LOCKED], { id: id('site'), name: 'site' })).toBeNull();
    expect(serverPaths('sftp://test-server/srv', [LOCKED])).toBeNull();
  });
  it('is nothing at all when one of several has no path', () => {
    expect(serverPaths('sftp://test-server/srv', [id('site'), LOCKED], { id: LOCKED, name: 'a\\xFFb' })).toBeNull();
  });
  it('is nothing without entries or for a folder of this PC', () => {
    expect(serverPaths('sftp://test-server/srv', [])).toBeNull();
    expect(serverPaths('C:\\work', [id('site')])).toBeNull();
  });
});

describe('the text for the paths of entries from another folder on', () => {
  const ROOT = 'sftp://test-server/srv/site';
  it('has the folders between them, and begins with no slash', () => {
    expect(relativeServerPaths(ROOT, `${ROOT}/css/print`, [id('main.css'), id('a\\b.css')])).toBe('css/print/main.css\r\ncss/print/a\\b.css');
    expect(relativeServerPaths(ROOT, ROOT, [id('css')])).toBe('css');
    expect(relativeServerPaths('sftp://test-server/', 'sftp://test-server/srv', [id('site')])).toBe('srv/site');
  });
  it('is the whole address where the address bar would read something else', () => {
    // A drive of a server with Windows, and names on Linux.
    const TOP = 'sftp://test-server/';
    expect(relativeServerPaths(TOP, `${TOP}C:`, [id('Work')])).toBe(`${TOP}C:/Work`);
    expect(relativeServerPaths(TOP, TOP, [id('C:'), id('srv')])).toBe(`${TOP}C:\r\nsrv`);
    expect(relativeServerPaths(ROOT, ROOT, [id('D:notes'), id('\\old'), id('a\\b'), id('12:30')])).toBe(`${ROOT}/D:notes\r\n${ROOT}/\\old\r\na\\b\r\n12:30`);
    expect(relativeServerPaths(`${TOP}C:`, `${TOP}C:/Work`, [id('docs')])).toBe('Work/docs');
    // Whatever is copied leads back to where it is from. No name on Windows has a backslash.
    for (const root of [TOP, ROOT, `${TOP}C:/Work`, `${TOP}old C:\\x`]) for (const name of ['css', 'C:', 'D:notes', '한글 1', '12:30', '...', '%41', ...root.includes('C:/') ? [] : ['\\old', 'a\\b']])
      expect(resolveNavigationPath(relativeServerPaths(root, root, [id(name)])!, root), `${root} ${name}`).toBe(`${root.replace(/\/$/, '')}/${name}`);
  });
  it('is nothing for what is not below that folder, or has no path', () => {
    expect(relativeServerPaths(ROOT, 'sftp://test-server/srv', [id('site')])).toBeNull();
    expect(relativeServerPaths(ROOT, 'sftp://test-server/srv', [id('site2')])).toBeNull();
    expect(relativeServerPaths(ROOT, 'sftp://nas/srv/site', [id('css')])).toBeNull();
    expect(relativeServerPaths('C:\\srv', ROOT, [id('css')])).toBeNull();
    expect(relativeServerPaths(ROOT, ROOT, [id('css'), LOCKED])).toBeNull();
    expect(relativeServerPaths(ROOT, ROOT, [])).toBeNull();
  });
});
