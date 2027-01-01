import { expect, it } from 'vitest';
import type { SearchItem } from '../../shared/search-contracts';
import { entryIdForName } from '../explorer/navigation';
import { findAction } from './FindFiles';
import { searchRoot } from './name-search';

const item = (path: string, name: string, kind: SearchItem['kind'] = 'file', entryId?: string): SearchItem => ({ id: 'r-0', name, path, kind, modifiedAtMs: null, sizeBytes: null, ...(entryId === undefined ? {} : { entryId }) });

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
  // Without a project there is only the server that is shown.
  expect(searchRoot(undefined, 'sftp://db/var', undefined)).toEqual({ path: 'sftp://db/var', isProject: false });
  for (const shown of ['D:\\Other', '']) expect(searchRoot(undefined, shown, undefined)).toBeNull();
});

it('opens the folder of what was found with it selected, or a found folder itself', () => {
  const entryId = entryIdForName('main.ts', 'C:\\Work');
  expect(findAction('C:\\Work', item('src\\app\\main.ts', 'main.ts'), false)).toEqual({ kind: 'reveal', path: 'C:\\Work\\src\\app', entryId });
  expect(findAction('C:\\Work', item('main.ts', 'main.ts'), true)).toEqual({ kind: 'reveal', path: 'C:\\Work', entryId });
  expect(findAction('C:\\Work', item('src\\app', 'app', 'folder'), true)).toEqual({ kind: 'folder', path: 'C:\\Work\\src\\app' });
  expect(findAction('sftp://web/srv', item('site/a\\b/main.ts', 'main.ts', 'file', 'r-6d'), false)).toEqual({ kind: 'reveal', path: 'sftp://web/srv/site/a\\b', entryId: 'r-6d' });
  expect(findAction('sftp://web/srv', item('a\\b', 'a\\b', 'file', 'r-615c62'), false)).toEqual({ kind: 'reveal', path: 'sftp://web/srv', entryId: 'r-615c62' });
  // The names of a server may end as a folder does on this PC.
  expect(findAction('sftp://web/', item('odd\\/main.ts', 'main.ts', 'file', 'r-6d'), false)).toEqual({ kind: 'reveal', path: 'sftp://web/odd\\', entryId: 'r-6d' });
  expect(findAction('sftp://web/', item('srv/app', 'app', 'folder', 'r-61'), true)).toEqual({ kind: 'folder', path: 'sftp://web/srv/app' });
});

it('selects nothing on a server when it was not told which entry it is', () => {
  // `a\x0Ab` is shown for a name with a line break too, so the name alone could lead to another file.
  expect(findAction('sftp://web/srv', item('in/a\\x0Ab', 'a\\x0Ab', 'unknown', 'r-610a62'), false)).toEqual({ kind: 'reveal', path: 'sftp://web/srv/in', entryId: 'r-610a62' });
  expect(findAction('sftp://web/srv', item('in/a\\x0Ab', 'a\\x0Ab', 'unknown'), false)).toEqual({ kind: 'reveal', path: 'sftp://web/srv/in', entryId: null });
});
