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

it('a project rooted at This PC shows every folder from the project name, the drive or share first', () => {
  expect(addressParts('D:\\Work\\docs', undefined, '모든 드라이브', true)).toEqual({
    root: { label: '모든 드라이브', path: '' },
    segments: [{ label: 'D:', path: 'D:\\' }, { label: 'Work', path: 'D:\\Work' }, { label: 'docs', path: 'D:\\Work\\docs' }] });
  expect(addressParts('\\\\nas\\media', undefined, '모든 드라이브', true)).toEqual({ root: { label: '모든 드라이브', path: '' }, segments: [{ label: '\\\\nas\\media', path: '\\\\nas\\media' }] });
  // At This PC itself the root stands alone; without such a project nothing is drawn from a root.
  expect(addressParts('', undefined, '모든 드라이브', true)).toEqual({ root: { label: '모든 드라이브', path: '' }, segments: [] });
  expect(addressParts('', undefined, undefined)).toEqual({ root: null, segments: [] });
});
