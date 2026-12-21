import { afterEach, expect, it } from 'vitest';
import { setLanguage } from '../../shared/i18n';
import { isVolumeRoot } from '../explorer/navigation';
import { groupLabel, isDrive, kindLabel, listPlaces, placeDetails, placeGroup, placeId, placeTitle, spaceText, type Place } from './places';

afterEach(() => { setLanguage('ko'); });
const drive = (letter: string, kind: Place['kind'] = 'fixed'): Place => ({ path: `${letter}:\\`, name: `${letter}:`, kind, target: null });
const share: Place = { path: '\\\\nas\\media', name: '미디어 서버', kind: 'network_location', target: null };
const wsl: Place = { path: '\\\\wsl$\\Ubuntu', name: 'Ubuntu', kind: 'wsl', target: null };

it('names a drive by its volume name or its kind, and other places by the name they were given', () => {
  expect(placeTitle(drive('D'), { label: 'Data', freeBytes: 1, totalBytes: 2 })).toBe('Data (D:)');
  expect(placeTitle(drive('C'), { label: null, freeBytes: 1, totalBytes: 2 })).toBe('로컬 디스크 (C:)');
  // Before the drive answers, and when it never does.
  expect(placeTitle(drive('Z', 'network_drive'), undefined)).toBe('네트워크 드라이브 (Z:)');
  expect(placeTitle(drive('E', 'removable'), null)).toBe('이동식 디스크 (E:)');
  expect(placeTitle(share, undefined)).toBe('미디어 서버');
  setLanguage('en');
  expect(placeTitle(drive('C'), null)).toBe('Local disk (C:)');
  expect(kindLabel('wsl')).toBe('WSL distribution');
});

it('shows free space only when the drive gave both numbers', () => {
  expect(spaceText({ label: null, freeBytes: 64 * 2 ** 30, totalBytes: 256 * 2 ** 30 })).toBe('64 GiB 남음 / 256 GiB');
  expect(spaceText({ label: 'Disc', freeBytes: null, totalBytes: null })).toBe('');
  expect(spaceText(null)).toBe('');
  expect(spaceText(undefined)).toBe('');
});

it('groups drives, network locations and WSL, and tells drives from shares', () => {
  expect([drive('C'), drive('Z', 'network_drive'), share, wsl].map(placeGroup)).toEqual(['drives', 'drives', 'network', 'wsl']);
  expect([drive('C'), share, wsl].map(isDrive)).toEqual([true, false, false]);
  expect(groupLabel('network')).toBe('네트워크 위치');
});

it('a move up from a drive or share root focuses that place', () => {
  expect(placeId('D:\\')).toBe(placeId('d:'));
  expect(placeId('\\\\NAS\\Media\\')).toBe(placeId(share.path));
  expect(placeId('C:\\')).not.toBe(placeId('D:\\'));
  // Roots have This PC above them; folders and This PC itself do not.
  expect(['C:\\', '\\\\nas\\media', '\\\\wsl$\\Ubuntu\\'].map(isVolumeRoot)).toEqual([true, true, true]);
  expect(['C:\\Work', '\\\\nas\\media\\films', ''].map(isVolumeRoot)).toEqual([false, false, false]);
});

it('reads the list and the details through the two commands and refuses malformed replies', async () => {
  const calls: unknown[] = [];
  const call = (async (command: string, args?: unknown) => {
    calls.push([command, args]);
    return command === 'list_places' ? [drive('C'), share] : { label: 'OS', freeBytes: 5, totalBytes: 9 };
  }) as Parameters<typeof listPlaces>[0];
  expect(await listPlaces(call)).toEqual([drive('C'), share]);
  expect(await placeDetails('C:\\', call)).toEqual({ label: 'OS', freeBytes: 5, totalBytes: 9 });
  expect(calls).toEqual([['list_places', undefined], ['place_details', { path: 'C:\\' }]]);
  const none = (async () => null) as Parameters<typeof listPlaces>[0];
  expect(await placeDetails('Z:\\', none)).toBeNull();
  await expect(listPlaces((async () => [{ path: 'C:\\', name: 'C:', kind: 'floppy', target: null }]) as Parameters<typeof listPlaces>[0])).rejects.toThrow();
  await expect(listPlaces((async () => [{ ...drive('C'), extra: 1 }]) as Parameters<typeof listPlaces>[0])).rejects.toThrow();
});
