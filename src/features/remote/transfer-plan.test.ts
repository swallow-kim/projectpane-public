import { describe, expect, it } from 'vitest';
import type { Entry } from '../../shared/contracts';
import { entryIdForName } from '../explorer/navigation';
import { choicesFor, kindShown, serverItems, transferKind } from './transfer-plan';

const PC = 'C:\\work', WSL = '\\\\wsl.localhost\\Ubuntu\\home', A = 'sftp://web/srv', B = 'sftp://db/srv';
const id = (name: string) => entryIdForName(name, A);

describe('what a copy or a cut from one folder to another takes', () => {
  it.each([
    ['from this PC to a server', PC, A, 'upload', { refused: 'cut_across' }],
    ['from WSL to a server', WSL, A, 'upload', { refused: 'cut_across' }],
    ['from a server to this PC', A, PC, 'download', { refused: 'cut_across' }],
    ['from a server to WSL', A, WSL, 'download', { refused: 'cut_across' }],
    ['on one server', A, 'sftp://web/', 'server_copy', 'server_move'],
    ['from one server to another', A, B, 'server_copy', { refused: 'cut_across' }],
    ['on this PC', PC, 'D:\\', 'local', 'local'],
  ] as const)('%s', (_, from, to, copied, cut) => {
    expect(transferKind(from, to, 'copy')).toEqual(copied);
    expect(transferKind(from, to, 'cut')).toEqual(cut);
  });

  it('takes the names of servers as they are, so another case is another server', () => {
    expect(transferKind('sftp://web/srv', 'sftp://WEB/srv', 'cut')).toEqual({ refused: 'cut_across' });
  });
});

describe('what can be done with names that are taken', () => {
  it('replaces files on servers, but none on this PC', () => {
    expect(choicesFor('upload')).toEqual(['skip', 'new_name', 'overwrite']);
    expect(choicesFor('server_copy')).toEqual(['skip', 'new_name', 'overwrite']);
    expect(choicesFor('download')).toEqual(['skip', 'new_name']);
  });
});

describe('the items of a folder on a server', () => {
  it('are told by their names', () => {
    expect(serverItems(A, [id('사진 1'), id('notes.txt')])).toEqual({ folder: A, names: ['사진 1', 'notes.txt'] });
  });
  it('are what their rows show, so that something else in their place is noticed', () => {
    const shown = (kind: Entry['kind'], link = false) => kindShown({ id: id('a'), name: 'a', kind, sizeBytes: null, modifiedAtMs: null, remote: { mode: 0o755, link, locked: false } });
    expect([shown('file'), shown('folder'), shown('unknown')]).toEqual(['file', 'folder', 'unknown']);
    // A link that leads to a folder opens like one, but it is the link that is deleted.
    expect([shown('folder', true), shown('file', true), shown('link', true)]).toEqual(['link', 'link', 'link']);
  });
  it('are none when a path cannot hold one of the names, or without any', () => {
    // `a`, a byte that is not UTF-8, `b`.
    expect(serverItems(A, [id('notes.txt'), 'r-61ff62'])).toBeNull();
    expect(serverItems(A, [])).toBeNull();
  });
});
