import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setLanguage } from '../../shared/i18n';
import { draftOf, draftProblems, EMPTY_DRAFT, serverOf, suggestedName, type ServerDraft } from './server-draft';

const draft = (change: Partial<ServerDraft> = {}): ServerDraft => ({ ...EMPTY_DRAFT, host: 'web-01.example.com', user: 'deploy', ...change });

beforeEach(() => { vi.stubGlobal('localStorage', { setItem: vi.fn(), getItem: vi.fn(() => null) }); setLanguage('ko'); });
afterEach(() => { setLanguage('ko'); vi.unstubAllGlobals(); });

describe('the form for a server', () => {
  it('takes the name from the address until one is typed', () => {
    expect(suggestedName('web-01.example.com')).toBe('web-01');
    expect(suggestedName(' db ')).toBe('db');
    // An address is not cut at its first dot.
    expect(suggestedName('192.0.2.10')).toBe('192.0.2.10');
    expect(suggestedName('2001:db8::1')).toBe('2001-db8--1');
    expect(suggestedName('::1')).toBe('1');
    expect(suggestedName('a'.repeat(300))).toBe('a'.repeat(255));
    expect(suggestedName('')).toBe('');
    expect(serverOf(draft())?.name).toBe('web-01');
    expect(serverOf(draft({ name: 'shop' }))?.name).toBe('shop');
    // Emptied by the person, so it is missing.
    expect(serverOf(draft({ name: '' }))).toBeNull();
  });

  it('gives the server as it is saved', () => {
    expect(serverOf(draft({ host: ' web-01.example.com ', user: ' deploy ', startPath: ' /var/www/shop ' }))).toEqual(
      { name: 'web-01', host: 'web-01.example.com', port: 22, user: 'deploy', startPath: '/var/www/shop', auth: { kind: 'auto' } });
    expect(serverOf(draft({ port: '2222', login: 'password' }))).toMatchObject({ port: 2222, startPath: '', auth: { kind: 'password' } });
    // Windows puts a copied path in quotes.
    expect(serverOf(draft({ login: 'key_file', keyFile: ' "C:\\keys\\id_ed25519" ' }))).toMatchObject({ auth: { kind: 'key_file', path: 'C:\\keys\\id_ed25519' } });
  });

  it('shows a saved server again as it was', () => {
    for (const login of ['auto', 'password', 'key_file'] as const) {
      const server = serverOf(draft({ name: 'shop', port: '2222', startPath: '/srv', login, keyFile: login === 'key_file' ? 'C:\\keys\\id' : '' }));
      expect(server).not.toBeNull();
      expect(serverOf(draftOf(server!))).toEqual(server);
    }
  });

  it.each<[keyof ServerDraft, string[], string[]]>([
    ['host', ['web', '192.0.2.10', 'fe80::1%eth0', 'my_host'], ['-oProxyCommand=x', 'sftp://web', 'web/x', 'deploy@web', '[::1]', '서버', 'a b', 'web:2222', '192.0.2.10:22', 'a'.repeat(256)]],
    ['port', ['1', '65535', ' 22 '], ['0', '65536', '22a', '2.5', '-1', '1e3']],
    ['user', ['deploy', 'first last', 'DOMAIN\\user', 'user@example.com', '사용자'], ['-l', 'a;b', 'a|b', "o'x", 'a$(x)', 'a -x', 'x\\']],
    ['name', ['web', '_x', '.x', 'a'.repeat(255)], ['-x', 'a b', 'a/b', '웹', 'a'.repeat(256)]],
    ['startPath', ['', '/', '/var/www', '/한글 폴더'], ['var/www', '~/www', 'C:\\x']],
  ])('knows what can be a %s', (field, good, bad) => {
    for (const value of good) expect(draftProblems(draft({ [field]: value })), `${field} ${value}`).toEqual({});
    for (const value of bad) {
      expect(Object.keys(draftProblems(draft({ [field]: value }))), `${field} ${value}`).toEqual([field]);
      expect(serverOf(draft({ [field]: value })), `${field} ${value}`).toBeNull();
    }
  });

  it('wants a full path to a key file, and only when one is used', () => {
    for (const keyFile of ['C:\\keys\\id', '\\\\server\\share\\id', '"D:\\한글\\id"']) expect(draftProblems(draft({ login: 'key_file', keyFile })), keyFile).toEqual({});
    for (const keyFile of ['id', '~/.ssh/id', 'C:\\%h\\id', 'C:\\${x}\\id']) {
      expect(Object.keys(draftProblems(draft({ login: 'key_file', keyFile }))), keyFile).toEqual(['keyFile']);
      expect(draftProblems(draft({ login: 'auto', keyFile }))).toEqual({});
    }
  });

  it('says nothing about a field that is still empty, but does not save it', () => {
    for (const change of [{ host: '' }, { user: ' ' }, { port: '' }, { login: 'key_file', keyFile: '' }] as const) {
      expect(draftProblems(draft(change))).toEqual({});
      expect(serverOf(draft(change))).toBeNull();
    }
  });

  it('says what is wrong with a name, and where a port belongs', () => {
    const name = (name: string) => draftProblems(draft({ name })).name;
    expect(name('-web')).toBe('-로 시작하는 이름은 쓸 수 없습니다.');
    expect(name('웹')).toBe('영문, 숫자, . _ - 만 쓸 수 있습니다.');
    expect(name('a'.repeat(256))).toBe('이름이 너무 깁니다. 255자까지 쓸 수 있습니다.');
    expect(draftProblems(draft({ host: 'web-01.example.com:2222' })).host).toBe('포트는 옆의 포트 칸에 입력하세요.');
    expect(draftProblems(draft({ host: 'deploy@web' })).host).toContain('예: web-01.example.com');
  });

  it('explains a problem in both languages', () => {
    const problem = () => draftProblems(draft({ startPath: 'www' })).startPath;
    expect(problem()).toBe('/로 시작하는 전체 경로를 입력하세요.');
    setLanguage('en');
    expect(problem()).toBe('Enter a full path that starts with /.');
  });
});
