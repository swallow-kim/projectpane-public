import { describe, expect, it } from 'vitest';
import type { Entry } from '../../shared/contracts';
import { entryIdForName } from '../explorer/navigation';
import { choicesFor, serverItems, transferKind } from './transfer-plan';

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
  const entry = (name: string, kind: Entry['kind'], link = false): Entry => ({ id: id(name), name, kind, sizeBytes: null, modifiedAtMs: null, remote: { mode: 0o755, link, locked: false } });
  const rows = [entry('notes.txt', 'file'), entry('사진 1', 'folder'), entry('current', 'folder', true), entry('latest', 'file', true), entry('nowhere', 'link', true), entry('socket', 'unknown')];
  const shown = (entryId: string) => rows.find(row => row.id === entryId);

  it('are told by their names', () => {
    expect(serverItems(A, [id('사진 1'), id('notes.txt')], shown)).toMatchObject({ folder: A, names: ['사진 1', 'notes.txt'] });
  });
  it('are told with what their rows show, so that something else in their place is noticed', () => {
    // A link that leads to a folder opens like one, but it is the link that is deleted.
    expect(serverItems(A, rows.map(row => row.id), shown)?.kinds).toEqual(['file', 'folder', 'link', 'link', 'link', 'unknown']);
  });
  it('are not taken for anything when their rows are not kept any more', () => {
    expect(serverItems(A, [id('far.txt'), id('notes.txt')], shown)).toEqual({ folder: A, names: ['far.txt', 'notes.txt'], kinds: ['unknown', 'file'] });
  });
  it('are none when a path cannot hold one of the names, or without any', () => {
    // `a`, a byte that is not UTF-8, `b`.
    expect(serverItems(A, [id('notes.txt'), 'r-61ff62'], shown)).toBeNull();
    expect(serverItems(A, [], shown)).toBeNull();
  });
});
