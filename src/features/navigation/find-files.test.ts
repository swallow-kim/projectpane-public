import { expect, it } from 'vitest';
import type { SearchItem } from '../../shared/search-contracts';
import { findAction } from './FindFiles';
import { searchRoot } from './name-search';

const item = (path: string, name: string, kind: SearchItem['kind'] = 'file'): SearchItem => ({ id: 'r-0', name, path, kind, modifiedAtMs: null, sizeBytes: null });

it('searches the project, but the folder that is shown when that one is on a server', () => {
  // The project is on a server.
  expect(searchRoot('sftp://web/srv', 'C:\\Work', 'C:\\')).toEqual({ path: 'sftp://web/srv', isProject: true });
  expect(searchRoot('sftp://web/srv', 'sftp://db/var', 'C:\\')).toEqual({ path: 'sftp://web/srv', isProject: true });
  // A tab on a server in a project of this PC, also one that has This PC as its root.
  expect(searchRoot('C:\\Work', 'sftp://db/var', 'C:\\Work')).toEqual({ path: 'sftp://db/var', isProject: false });
  expect(searchRoot(undefined, 'sftp://db/var', 'C:\\')).toEqual({ path: 'sftp://db/var', isProject: false });
  // As ever.
  expect(searchRoot('C:\\Work', 'D:\\Other', 'C:\\Work')).toEqual({ path: 'C:\\Work', isProject: true });
  expect(searchRoot(undefined, 'D:\\Other\\docs', 'C:\\')).toEqual({ path: 'D:\\', isProject: true });
  expect(searchRoot(undefined, '', 'C:\\')).toEqual({ path: 'C:\\', isProject: true });
});

it('opens the folder of what was found with it selected, or a found folder itself', () => {
  expect(findAction('C:\\Work', item('src\\app\\main.ts', 'main.ts'), false)).toEqual({ kind: 'reveal', path: 'C:\\Work\\src\\app', name: 'main.ts' });
  expect(findAction('C:\\Work', item('main.ts', 'main.ts'), true)).toEqual({ kind: 'reveal', path: 'C:\\Work', name: 'main.ts' });
  expect(findAction('C:\\Work', item('src\\app', 'app', 'folder'), true)).toEqual({ kind: 'folder', path: 'C:\\Work\\src\\app' });
  expect(findAction('sftp://web/srv', item('site/a\\b/main.ts', 'main.ts'), false)).toEqual({ kind: 'reveal', path: 'sftp://web/srv/site/a\\b', name: 'main.ts' });
  expect(findAction('sftp://web/srv', item('a\\b', 'a\\b'), false)).toEqual({ kind: 'reveal', path: 'sftp://web/srv', name: 'a\\b' });
  // The names of a server may end as a folder does on this PC.
  expect(findAction('sftp://web/', item('odd\\/main.ts', 'main.ts'), false)).toEqual({ kind: 'reveal', path: 'sftp://web/odd\\', name: 'main.ts' });
  expect(findAction('sftp://web/', item('srv/app', 'app', 'folder'), true)).toEqual({ kind: 'folder', path: 'sftp://web/srv/app' });
});
