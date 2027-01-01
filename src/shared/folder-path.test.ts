import { expect, it } from 'vitest';
import { namesBelow, pathBelow } from './folder-path';

it('tells the folders between two places of the same kind', () => {
  expect(namesBelow('C:\\Work', 'c:/work/src/app')).toEqual(['src', 'app']);
  expect(namesBelow('sftp://web/srv', 'sftp://web/srv/site/a\\b')).toEqual(['site', 'a\\b']);
  expect(namesBelow('sftp://web/', 'sftp://web/srv')).toEqual(['srv']);
  expect(namesBelow('sftp://web/srv', 'sftp://web/srv')).toEqual([]);
  for (const [root, path] of [['sftp://web/srv', 'sftp://web/srv-old'], ['sftp://web/srv', 'sftp://web/SRV/site'], ['sftp://web/srv', 'sftp://db/srv/site'], ['sftp://web/srv', 'sftp://web/'],
    ['sftp://web/srv', 'C:\\srv'], ['C:\\srv', 'sftp://web/srv'], ['C:\\Work', 'D:\\Work'], ['C:\\Work', 'nothing'], ['sftp://', 'sftp://web/']] as const) expect(namesBelow(root, path), `${root} ${path}`).toBeNull();
});

it('goes down from a folder by several names at once', () => {
  expect(pathBelow('C:\\Work', 'src\\app')).toBe('C:\\Work\\src\\app');
  expect(pathBelow('C:\\', 'src')).toBe('C:\\src');
  expect(pathBelow('sftp://web/srv', 'site/a\\b')).toBe('sftp://web/srv/site/a\\b');
  expect(pathBelow('sftp://web/', 'srv')).toBe('sftp://web/srv');
  for (const root of ['C:\\Work', 'C:\\', 'sftp://web/srv', 'sftp://web/']) expect(pathBelow(root, '')).toBe(root);
});
