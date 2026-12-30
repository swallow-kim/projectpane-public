import { expect, it } from 'vitest';
import { copyName, joinRenameName, splitRenameName, validRenameName } from './rename-name';

it.each([
  ['report.txt', 'report', 'txt'], ['한글 파일.TXT', '한글 파일', 'TXT'],
  ['.env', '.env', ''], ['README', 'README', ''], ['.env.local', '.env', 'local'],
  ['backup.tar.gz', 'backup', 'tar.gz'], ['archive.TAR.XZ', 'archive', 'TAR.XZ'],
  ['meeting.v2.final.docx', 'meeting.v2.final', 'docx'],
])('keeps the intended name and extension for %s', (name, stem, extension) => {
  expect(splitRenameName(name)).toEqual({ stem, extension });
  expect(joinRenameName(stem, extension)).toBe(name);
});
it('treats folders as one name and removing an extension literally removes it', () => {
  expect(splitRenameName('folder.with.dots', true)).toEqual({ stem: 'folder.with.dots', extension: '' });
  expect(joinRenameName('report', '')).toBe('report');
  expect(joinRenameName('folder', 'ignored', true)).toBe('folder');
});
// The same names as the service gives: src-tauri/src/services/copy_jobs/names.rs.
it.each([
  ['보고서.txt', 1, '보고서 - 복사본.txt'], ['보고서.txt', 2, '보고서 - 복사본 (2).txt'],
  ['README', 1, 'README - 복사본'], ['a.b.c.docx', 1, 'a.b.c - 복사본.docx'],
  ['보고서 - 복사본.txt', 1, '보고서 - 복사본 - 복사본.txt'],
  ['archive.tar.gz', 1, 'archive - 복사본.tar.gz'], ['.env', 1, '.env - 복사본'], ['.env.local', 1, '.env - 복사본.local'],
])('names copy %s number %i as %s', (name, number, expected) => {
  expect(copyName(name, false, 'ko', number)).toBe(expected);
});
it('names copies in English and folders without an extension', () => {
  expect(copyName('report.txt', false, 'en', 1)).toBe('report - Copy.txt');
  expect(copyName('report.txt', false, 'en', 3)).toBe('report - Copy (3).txt');
  expect(copyName('folder.v1', true, 'ko', 2)).toBe('folder.v1 - 복사본 (2)');
});
it('cuts a long copy name to 255 units without splitting a character', () => {
  const long = copyName(`${'가'.repeat(251)}.txt`, false, 'ko', 12);
  expect(long).toHaveLength(255);
  expect(long.endsWith('가 - 복사본 (12).txt')).toBe(true);
  const pairs = copyName(`${'😀'.repeat(125)}.txt`, false, 'ko', 1);
  expect(pairs).toHaveLength(254);
  expect(pairs.endsWith('😀 - 복사본.txt')).toBe(true);
  const extension = copyName(`a.${'x'.repeat(253)}`, false, 'ko', 1);
  expect(extension).toHaveLength(255);
  expect(extension.startsWith('a.xx') && extension.endsWith('x - 복사본')).toBe(true);
});
it.each(['', '.', '..', 'CON', 'con.txt', 'CON .txt', 'LPT1', 'bad/name', 'bad\\name', 'file:stream', 'trailing.', 'trailing ', 'a?b', '\0', 'x'.repeat(256)])('rejects unsafe Windows filename %j', name => expect(validRenameName(name)).toBe(false));
it.each(['.env', 'archive.tar.gz', '대소문자.TXT', '😀.txt', 'x'.repeat(255)])('accepts a literal Windows leaf %j', name => expect(validRenameName(name)).toBe(true));
