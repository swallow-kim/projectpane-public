import { describe, expect, it } from 'vitest';
import { IpcFault } from './fault';
import { MAX_TREE_FOLDERS, parseReadTreeFolder, parseTreeFolders } from './tree-contracts';

const identity = { treeId: 'tree-window', generation: 3 };
const read = { identity, path: 'C:\\work' };
const code = (run: () => unknown) => { try { run(); } catch (error) { if (error instanceof IpcFault) return error.code; throw error; } return null; };

describe('folder tree contracts', () => {
  it('sends only an absolute folder for a named tree', () => {
    expect(parseReadTreeFolder(identity, 'C:\\work')).toEqual({ identity, path: 'C:\\work' });
    expect(code(() => parseReadTreeFolder({ ...identity, treeId: 'a b' }, 'C:\\work'))).toBe('invalid_request');
    expect(code(() => parseReadTreeFolder({ ...identity, generation: 0 }, 'C:\\work'))).toBe('invalid_request');
    expect(code(() => parseReadTreeFolder(identity, ''))).toBe('invalid_path');
  });
  it('takes the answer to its own read and nothing else', () => {
    const reply = { identity, folders: ['a', 'b'], capped: false };
    expect(parseTreeFolders(reply, read)).toEqual({ folders: ['a', 'b'], capped: false });
    expect(code(() => parseTreeFolders({ ...reply, identity: { ...identity, generation: 2 } }, read))).toBe('stale_request');
    expect(code(() => parseTreeFolders({ ...reply, identity: { ...identity, treeId: 'tree-pane-0' } }, read))).toBe('stale_request');
    for (const bad of [{ ...reply, folders: ['a\\b'] }, { ...reply, folders: [''] }, { ...reply, extra: 1 }, { ...reply, folders: Array(MAX_TREE_FOLDERS + 1).fill('a') }]) {
      expect(code(() => parseTreeFolders(bad, read))).toBe('protocol_error');
    }
  });
  it('takes a name with a backslash only from a server', () => {
    const reply = { identity, folders: ['a\\b'], capped: false }, onServer = parseReadTreeFolder(identity, 'sftp://web/srv');
    expect(onServer).toEqual({ identity, path: 'sftp://web/srv' });
    expect(parseTreeFolders(reply, onServer)).toEqual({ folders: ['a\\b'], capped: false });
    expect(code(() => parseTreeFolders(reply, read))).toBe('protocol_error');
    for (const name of ['a/b', 'a\0b', '']) expect(code(() => parseTreeFolders({ ...reply, folders: [name] }, onServer)), JSON.stringify(name)).toBe('protocol_error');
  });
});
