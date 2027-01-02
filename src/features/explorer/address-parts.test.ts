import { expect, it } from 'vitest';
import { addressParts } from './address-parts';

const root = String.raw`C:\Work\app`;

it('shows a folder inside the project root as the root and the folders below it', () => {
  const parts = addressParts(String.raw`C:\Work\app\src\features`, root, 'App');
  expect(parts.root).toEqual({ label: 'App', path: root });
  expect(parts.segments).toEqual([{ label: 'src', path: String.raw`C:\Work\app\src` }, { label: 'features', path: String.raw`C:\Work\app\src\features` }]);
});
it('shows the root itself as the root alone, whatever the case or a trailing separator', () => {
  const parts = addressParts(`${String.raw`c:\work\APP`}\\`, root, 'App');
  expect(parts.root?.label).toBe('App');
  expect(parts.segments).toEqual([]);
});
it('falls back to the folder name when the project has no name', () => {
  expect(addressParts(String.raw`C:\Work\app\src`, root, undefined).root?.label).toBe('app');
});
it('shows a folder outside the root, or without a project, as the whole path', () => {
  for (const projectRoot of [root, undefined]) {
    const parts = addressParts(String.raw`C:\Other\notes`, projectRoot, 'App');
    expect(parts.root).toBe(null);
    expect(parts.segments.map(segment => segment.path)).toEqual([`C:${'\\'}`, String.raw`C:\Other`, String.raw`C:\Other\notes`]);
    expect(parts.segments.at(-1)?.label).toBe('notes');
  }
  // A sibling whose name only starts like the root is outside it.
  expect(addressParts(String.raw`C:\Work\app-old\src`, root, 'App').root).toBe(null);
});

it('shows a folder on a server from the server on, in every project', () => {
  const segments = [{ label: 'web', path: 'sftp://web/', server: true }, { label: 'var', path: 'sftp://web/var' }, { label: 'www', path: 'sftp://web/var/www' }];
  expect(addressParts('sftp://web/var/www', root, 'App')).toEqual({ root: null, segments });
  expect(addressParts('sftp://web/', undefined, undefined)).toEqual({ root: null, segments: segments.slice(0, 1) });
  expect(addressParts('sftp://web/var/www', undefined, '모든 드라이브', true)).toEqual({ root: { label: '모든 드라이브', path: '' }, segments });
  // Names that differ only in case are two folders there.
  expect(addressParts('sftp://web/a/A/a', undefined, undefined).segments.map(segment => segment.label)).toEqual(['web', 'a', 'A', 'a']);
});

it('a project rooted at a server shows its folders from the project name', () => {
  const shop = { label: '쇼핑몰', path: 'sftp://web/srv/site', server: true };
  expect(addressParts('sftp://web/srv/site/config', 'sftp://web/srv/site', '쇼핑몰')).toEqual({ root: shop, segments: [{ label: 'config', path: 'sftp://web/srv/site/config' }] });
  expect(addressParts('sftp://web/srv/site', 'sftp://web/srv/site', '쇼핑몰')).toEqual({ root: shop, segments: [] });
  // Another folder there, another server and this PC are outside of it.
  for (const path of ['sftp://web/srv/Site', 'sftp://web/srv/site-old', 'sftp://db/srv/site', 'C:\\srv\\site']) expect(addressParts(path, 'sftp://web/srv/site', '쇼핑몰').root, path).toBe(null);
});

it('a project rooted at This PC shows every folder from the project name, the drive or share first', () => {
  expect(addressParts('D:\\Work\\docs', undefined, '모든 드라이브', true)).toEqual({
    root: { label: '모든 드라이브', path: '' },
    segments: [{ label: 'D:', path: 'D:\\' }, { label: 'Work', path: 'D:\\Work' }, { label: 'docs', path: 'D:\\Work\\docs' }] });
  expect(addressParts('\\\\nas\\media', undefined, '모든 드라이브', true)).toEqual({ root: { label: '모든 드라이브', path: '' }, segments: [{ label: '\\\\nas\\media', path: '\\\\nas\\media' }] });
  // At This PC itself the root stands alone; without such a project nothing is drawn from a root.
  expect(addressParts('', undefined, '모든 드라이브', true)).toEqual({ root: { label: '모든 드라이브', path: '' }, segments: [] });
  expect(addressParts('', undefined, undefined)).toEqual({ root: null, segments: [] });
});
