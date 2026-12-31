import { afterEach, describe, expect, it, vi } from 'vitest';
import { setLanguage } from '../../shared/i18n';
import { extensionOf, formatModifiedAt, formatSize, permissionsText, typeLabel } from './metadata';

afterEach(() => { vi.unstubAllGlobals(); setLanguage('ko'); });

describe('Windows type names', () => {
  it('typeLabel prefers the Windows name when languages match', () => {
    vi.stubGlobal('navigator', { language: 'ko-KR' });
    expect(typeLabel('file', 'notes.txt', '텍스트 문서')).toBe('텍스트 문서');
    expect(typeLabel('file', 'custom.xyz', 'XYZ 파일')).toBe('XYZ 파일');
    expect(typeLabel('file', 'custom.md', '메모 문서')).toBe('메모 문서');
    expect(typeLabel('folder', '자료', '파일 폴더')).toBe('파일 폴더');
    setLanguage('en');
    expect(typeLabel('file', 'notes.txt', '텍스트 문서')).toBe('Text document');
    expect(typeLabel('folder', '자료', '파일 폴더')).toBe('Folder');
    vi.stubGlobal('navigator', { language: 'en-US' });
    expect(typeLabel('file', 'notes.txt', 'Text Document')).toBe('Text Document');
    setLanguage('ko');
    expect(typeLabel('file', 'notes.txt', 'Text Document')).toBe('텍스트 문서');
  });
  it('keeps the current label without a usable Windows name', () => {
    vi.stubGlobal('navigator', { language: 'ko-KR' });
    expect(typeLabel('file', 'notes.txt')).toBe('텍스트 문서');
    expect(typeLabel('file', 'notes.txt', '')).toBe('텍스트 문서');
    expect(typeLabel('link', 'x.txt', '메모 문서')).toBe('링크');
    expect(typeLabel('unknown', 'x.txt', '메모 문서')).toBe('확인 불가');
    vi.stubGlobal('navigator', undefined);
    expect(typeLabel('file', 'notes.txt', '메모 문서')).toBe('텍스트 문서');
  });
  it('reads the extension the same way for labels and icon keys', () => {
    expect(extensionOf('보고서.PDF')).toBe('pdf');
    expect(extensionOf('archive.tar.gz')).toBe('gz');
    expect(extensionOf('.gitignore')).toBeNull();
    expect(extensionOf('no-extension.')).toBeNull();
    expect(extensionOf('README')).toBeNull();
  });
});

describe('file detail columns', () => {
  it('uses the native kind before the filename extension', () => {
    expect(typeLabel('folder', 'archive.zip')).toBe('폴더');
    expect(typeLabel('link', 'report.pdf')).toBe('링크');
    expect(typeLabel('unknown', 'report.pdf')).toBe('확인 불가');
    expect(typeLabel('file', '보고서.PDF')).toBe('PDF 문서');
    expect(typeLabel('file', 'notes.txt')).toBe('텍스트 문서');
    expect(typeLabel('file', 'custom.xyz')).toBe('XYZ 파일');
    expect(typeLabel('file', 'custom.constructor')).toBe('CONSTRUCTOR 파일');
    expect(typeLabel('file', 'custom.__proto__')).toBe('__PROTO__ 파일');
    expect(typeLabel('file', '.gitignore')).toBe('파일');
    expect(typeLabel('file', 'no-extension.')).toBe('파일');
  });
  it('formats local calendar fields without treating epoch zero as missing', () => {
    expect(formatModifiedAt(new Date(2026, 9, 4, 13, 7).getTime())).toBe('2026-10-04 13:07');
    expect(formatModifiedAt(0)).not.toBe('—');
    expect(formatModifiedAt(new Date(1969, 0, 2, 3, 4).getTime())).toBe('1969-01-02 03:04');
  });
  it('does not invent a date for missing or unusable metadata', () => {
    for (const value of [null, NaN, Infinity, 8_640_000_000_000_001]) expect(formatModifiedAt(value)).toBe('—');
  });
});
it('writes permissions as ls does', () => {
  const written = { 0o644: 'rw-r--r--', 0o755: 'rwxr-xr-x', 0o600: 'rw-------', 0: '---------', 0o777: 'rwxrwxrwx',
    // Set user, set group and sticky, with and without the right to run.
    0o4755: 'rwsr-xr-x', 0o4644: 'rwSr--r--', 0o2755: 'rwxr-sr-x', 0o2745: 'rwxr-Sr-x', 0o1777: 'rwxrwxrwt', 0o1776: 'rwxrwxrwT', 0o7777: 'rwsrwsrwt' };
  for (const [mode, text] of Object.entries(written)) expect(permissionsText(Number(mode))).toBe(text);
});
it('formats only file metadata sizes and preserves zero bytes', () => {
  expect(formatSize(null)).toBe('—');
  expect(formatSize(0)).toBe('0 B');
  expect(formatSize(1024)).toBe('1 KiB');
  expect(formatSize(1024 * 1024)).toBe('1 MiB');
});
