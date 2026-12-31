import { describe, expect, it } from 'vitest';
import { favoriteKey, favoriteName, parseFavorites } from './favorites';

describe('favorites on servers', () => {
  it('are two folders when only upper and lower case differ', () => {
    expect(favoriteKey('sftp://web/var//www/')).toBe('sftp://web/var/www');
    expect(favoriteKey('sftp://web/var/WWW')).not.toBe(favoriteKey('sftp://web/var/www'));
    expect(() => favoriteKey('sftp://not a name/var')).toThrow();
  });
  it('are never in the document with the folders of this PC, which older versions read', () => {
    expect(() => parseFavorites({ schemaVersion: 1, revision: 0, folders: [{ name: 'Web', path: 'sftp://web/var/www' }] })).toThrow();
  });
});

describe('the name of a new favorite', () => {
  it('is the name of the folder', () => {
    const paths = ['C:\\Work\\Docs', 'C:\\', 'sftp://web/var/www', 'sftp://web/a\\b', 'sftp://web/'];
    expect(paths.map(favoriteName)).toEqual(['Docs', 'C:', 'www', 'a\\b', 'web']);
  });
  it('is one that can be saved', () => {
    expect(favoriteName('sftp://web/ ')).toBe('sftp://web/ ');
    expect([...favoriteName(`sftp://web/${'가'.repeat(200)}`)]).toHaveLength(128);
  });
});

describe('global favorites contract', () => {
  it('normalizes lexical Windows aliases without requiring a live folder', () => {
    expect(favoriteKey('c:/Work/../Docs/')).toBe(favoriteKey('C:\\docs'));
    expect(parseFavorites({ schemaVersion: 1, revision: 2, folders: [{ name: 'Offline', path: '\\\\offline\\share\\folder' }] }).folders).toHaveLength(1);
  });
  it('rejects duplicate paths, unsafe paths, unknown schema and oversized lists', () => {
    const make = (folders: unknown[]) => ({ schemaVersion: 1, revision: 0, folders });
    expect(() => parseFavorites(make([{ name: 'A', path: 'C:/Work' }, { name: 'B', path: 'c:\\work\\.' }]))).toThrow();
    expect(() => parseFavorites(make([{ name: 'A', path: 'C:relative' }]))).toThrow();
    expect(() => parseFavorites({ ...make([]), schemaVersion: 2 })).toThrow();
    expect(() => parseFavorites(make(Array.from({ length: 129 }, (_, i) => ({ name: 'A', path: `C:/Work${i}` }))))).toThrow();
  });
});
