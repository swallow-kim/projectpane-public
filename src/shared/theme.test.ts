import { expect, it } from 'vitest';
import { PROJECT_COLORS } from './projects';
import { accentName, resolveTheme } from './theme';

it('follows the system unless a theme is chosen', () => {
  expect(resolveTheme('system', true)).toBe('dark');
  expect(resolveTheme('system', false)).toBe('light');
  expect(resolveTheme('light', true)).toBe('light');
  expect(resolveTheme('dark', false)).toBe('dark');
});
it('names the accent after the project color, or the Windows accent without one', () => {
  for (const color of PROJECT_COLORS) expect(accentName(color)).toBe(color);
  expect(accentName(null)).toBe('windows');
  expect(accentName(undefined)).toBe('windows');
  expect(accentName('not-a-color')).toBe('windows');
});
