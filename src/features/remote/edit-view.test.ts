import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setLanguage } from '../../shared/i18n';
import type { EditView } from '../../shared/remote-edit-ipc';
import { editFolder, editName, editsOn, problemOf, stripText } from './edit-view';

const now = new Date(2027, 0, 2, 18, 0).getTime();
const edit = (state: EditView['state'], more: Partial<EditView> = {}): EditView => ({
  id: 'e1', path: 'sftp://test-server/etc/nginx/nginx.conf', state, uploadedAtMs: null,
  opened: { size: 3, mtime: 1_798_000_000 }, mine: { size: 3, modifiedMs: 1_798_000_000_000 }, unsent: false, broken: false, ...more,
});

beforeEach(() => { vi.stubGlobal('localStorage', { setItem: vi.fn(), getItem: vi.fn(() => null) }); setLanguage('ko'); });
afterEach(() => { setLanguage('ko'); vi.unstubAllGlobals(); });

describe('what the strip of a pane says about a file that is edited', () => {
  const uploadedAtMs = new Date(2027, 0, 2, 17, 34).getTime();
  const table: readonly (readonly [string, EditView, string, string])[] = [
    ['opened', edit({ kind: 'watching' }), '저장하면 올림', 'uploads when saved'],
    ['on its way here', edit({ kind: 'opening' }), '여는 중…', 'opening…'],
    ['uploading', edit({ kind: 'uploading' }, { uploadedAtMs }), '올리는 중…', 'uploading…'],
    ['uploaded today', edit({ kind: 'watching' }, { uploadedAtMs }), '17:34 올림', 'uploaded 17:34'],
    ['not uploaded', edit({ kind: 'failed', code: 'remote_disconnected' }), '못 올림: 연결이 끊겼습니다. 저장한 내용은 PC에 있습니다.', 'not uploaded: The connection was lost. What you saved is on this PC.'],
    ['stopped halfway', edit({ kind: 'failed', code: 'partly_written' }, { broken: true }), '못 올림: 원래 파일에 직접 쓰다가 멈춰 서버의 파일이 덜 써진 상태입니다. 다시 올리면 온전해집니다. 저장한 내용은 PC에 있습니다.',
      'not uploaded: Writing into the original file stopped halfway, so the file on the server is incomplete. Uploading it again makes it whole. What you saved is on this PC.'],
    ['stopped halfway, and then something else went wrong', edit({ kind: 'failed', code: 'remote_disconnected' }, { broken: true }), '못 올림: 연결이 끊겼습니다. 서버의 파일은 덜 써진 상태입니다. 저장한 내용은 PC에 있습니다.',
      'not uploaded: The connection was lost. The file on the server is incomplete. What you saved is on this PC.'],
    ['another one on the server', edit({ kind: 'conflict', server: { size: 9, mtime: 1_798_000_100 } }), '안 올림: 서버 파일이 그사이 바뀌었습니다.', 'not uploaded: The file on the server has changed meanwhile.'],
    ['gone from the server', edit({ kind: 'conflict', server: null }), '안 올림: 서버에 이 파일이 없습니다.', 'not uploaded: The file is not on the server any more.'],
    ['saved while the app was closed', edit({ kind: 'leftover' }), '안 올림: 저장한 내용이 PC에만 있습니다.', 'not uploaded: What you saved is only on this PC.'],
    ['stopped halfway when the app was closed', edit({ kind: 'leftover' }, { broken: true }), '안 올림: 서버의 파일은 덜 써진 상태입니다. 저장한 내용은 PC에만 있습니다.', 'not uploaded: The file on the server is incomplete. What you saved is only on this PC.'],
  ];

  it.each(table)('%s', (_, view, korean, english) => {
    expect(stripText(view, now)).toBe(korean);
    setLanguage('en');
    expect(stripText(view, now)).toBe(english);
  });

  it('tells the day of an upload that was not today', () => {
    const yesterday = edit({ kind: 'watching' }, { uploadedAtMs: new Date(2027, 0, 1, 9, 5).getTime() });
    expect(stripText(yesterday, now)).toBe('1월 1일 09:05 올림');
    setLanguage('en');
    expect(stripText(yesterday, now)).toBe('uploaded Jan 1, 09:05');
  });
});

describe('what the person can do about an edit', () => {
  it('needs nobody while everything goes by itself', () => {
    for (const kind of ['opening', 'watching', 'uploading'] as const) expect(problemOf(edit({ kind })), kind).toBeNull();
  });

  it('connects again, uploads again or answers', () => {
    expect(problemOf(edit({ kind: 'failed', code: 'remote_disconnected' }))).toBe('connect');
    expect(problemOf(edit({ kind: 'failed', code: 'login_needed' }))).toBe('connect');
    expect(problemOf(edit({ kind: 'failed', code: 'access_denied' }))).toBe('upload');
    expect(problemOf(edit({ kind: 'leftover' }))).toBe('upload');
    expect(problemOf(edit({ kind: 'conflict', server: null }))).toBe('ask');
  });
});

describe('where a file is', () => {
  it('has a name and a folder on its server', () => {
    const one = edit({ kind: 'watching' });
    expect(editName(one)).toBe('nginx.conf');
    expect(editFolder(one)).toBe('sftp://test-server/etc/nginx');
  });

  it('belongs to the server of its path', () => {
    const here = edit({ kind: 'watching' }), there = edit({ kind: 'watching' }, { id: 'e2', path: 'sftp://test-server-2/a.txt' });
    expect(editsOn([here, there], 'test-server')).toEqual([here]);
    expect(editsOn([here, there], 'test-server-2')).toEqual([there]);
  });
});
