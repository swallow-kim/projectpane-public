import { describe, expect, it } from 'vitest';
import { parseRemotePath } from '../../shared/remote-path';
import { resolveNavigationPath } from './navigation-path';

describe('project relative navigation', () => {
  it.each([
    ['src/assets', 'C:\\Project', 'C:\\Project\\src\\assets'],
    ['.', 'C:\\Project', 'C:\\Project'],
    ['..\\sibling', 'C:\\Project', 'C:\\sibling'],
    ['src', '\\\\server\\share\\project', '\\\\server\\share\\project\\src'],
    ['../Other', '\\\\wsl.localhost\\Ubuntu\\home\\Project', '\\\\wsl.localhost\\Ubuntu\\home\\Other'],
    ['src', 'C:\\', 'C:\\src'],
  ])('resolves %s from %s', (input, root, expected) => expect(resolveNavigationPath(input, root)).toBe(expected));
  it.each(['D:\\Elsewhere', '\\\\server\\share\\other', '\\\\wsl$\\Ubuntu\\home\\Me'])('preserves explicit absolute path %s', input => {
    expect(resolveNavigationPath(input, 'C:\\Project')).toBe(input);
  });
  it.each(['C:relative', '\\ambiguous', '..\\..\\escape'])('rejects ambiguous or above-volume input %s', input => {
    expect(() => resolveNavigationPath(input, 'C:\\Project')).toThrow();
  });
  it('does not change navigation without a selected project', () => expect(resolveNavigationPath('relative')).toBe('relative'));
  it('takes the address of a folder on a server, with or without a project', () => {
    for (const root of ['C:\\Project', undefined]) {
      expect(resolveNavigationPath('sftp://web/tmp', root, root === undefined)).toBe('sftp://web/tmp');
      expect(resolveNavigationPath('sftp://web/var/../tmp/', root)).toBe('sftp://web/tmp');
      expect(resolveNavigationPath('sftp://web', root)).toBe('sftp://web/');
      for (const input of ['sftp://', 'sftp://user@web/tmp', 'sftp://web:22/tmp']) expect(() => resolveNavigationPath(input, root)).toThrow('invalid_path');
    }
  });
  it('a path from the top belongs to the server that is shown', () => {
    expect(resolveNavigationPath('/etc/nginx', 'C:\\Project', false, 'sftp://web/var/www')).toBe('sftp://web/etc/nginx');
    expect(resolveNavigationPath('/', undefined, true, 'sftp://web/var/www')).toBe('sftp://web/');
    // Everything else means the same as in a folder on this PC.
    expect(resolveNavigationPath('src', 'C:\\Project', false, 'sftp://web/var')).toBe('C:\\Project\\src');
    expect(resolveNavigationPath('//nas/share', 'C:\\Project', false, 'sftp://web/var')).toBe('//nas/share');
    expect(() => resolveNavigationPath('/etc', 'C:\\Project', false, 'C:\\Project')).toThrow();
  });
  it('takes a path of Windows for a server as it is typed, and a folder that is known as it is', () => {
    for (const root of ['C:\\Project', undefined]) {
      expect(resolveNavigationPath('sftp://web/C:\\Users\\..\\Work', root)).toBe('sftp://web/C:/Work');
      expect(resolveNavigationPath('/C:\\Users', root, false, 'sftp://web/C:/Work')).toBe('sftp://web/C:/Users');
      // A folder on Linux can have this name.
      expect(resolveNavigationPath('sftp://web/C:\\Users', root, false, 'sftp://web/', parseRemotePath)).toBe('sftp://web/C:\\Users');
    }
  });
  it('takes only full paths in a project rooted at This PC', () => {
    expect(resolveNavigationPath('D:\\Work', undefined, true)).toBe('D:\\Work');
    expect(resolveNavigationPath('\\\\nas\\share', undefined, true)).toBe('\\\\nas\\share');
    for (const input of ['relative', 'C:', '\\Users']) expect(() => resolveNavigationPath(input, undefined, true)).toThrow();
  });
});
