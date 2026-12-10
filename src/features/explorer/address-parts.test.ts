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
