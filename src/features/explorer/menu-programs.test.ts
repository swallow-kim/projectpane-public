import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { MenuProgram } from '../../shared/contracts';
import { installedMenuPrograms } from '../../shared/ipc';
import { cachedMenuPrograms, chooseProgram, forgetMenuPrograms, programEnabled, refreshMenuPrograms, subscribeMenuPrograms, menuProgramList } from './menu-programs';

vi.mock('../../shared/ipc', () => ({ installedMenuPrograms: vi.fn() }));

const program = (id: string, items = true, space = true): MenuProgram => ({ id, name: id, items, space });
const powershell7 = program('powershell7', false);
const powershell = program('powershell', false);
const everything = program('verb:search everything...', true, false);
const installed = [powershell7, powershell, program('vscode'), program('visual_studio'), everything, program('verb:git_shell'), program('verb:git_gui'), program('verb:tailscale', true, false), program('verb-type', true, false)];
const enabled = (programs: readonly MenuProgram[], choices = {}) => programs.flatMap(program => (['space', 'items'] as const).filter(place => programEnabled(program, place, choices, programs)).map(place => `${program.id} ${place}`));

describe('programs in the right-click menu', () => {
  it('shows the terminal, the editors and Everything until the user chooses', () => {
    expect(enabled(installed)).toEqual(['powershell7 space', 'vscode space', 'vscode items', 'visual_studio space', 'visual_studio items', 'verb:search everything... items']);
  });
  it('shows Windows PowerShell only without PowerShell 7', () => {
    expect(enabled([powershell, program('verb:git_shell')])).toEqual(['powershell space']);
  });
  // Everything names its registry key in its own language.
  it.each(['verb:everything 검색...', 'verb:suche mit everything...', 'verb:用 everything 搜尋...'])('shows Everything registered as %s', id => {
    expect(enabled([program(id)])).toEqual([`${id} space`, `${id} items`]);
    expect(enabled([program(id)], { [id]: { items: false } })).toEqual([`${id} space`]);
  });
  it('keeps a choice for its own place only', () => {
    const off = chooseProgram({}, 'vscode', 'items', false);
    expect(off).toEqual({ vscode: { items: false } });
    expect(enabled([program('vscode')], off)).toEqual(['vscode space']);
    const both = chooseProgram(chooseProgram(off, 'verb:git_shell', 'space', true), 'vscode', 'space', false);
    expect(both).toEqual({ vscode: { items: false, space: false }, 'verb:git_shell': { space: true } });
    expect(enabled([program('vscode'), program('verb:git_shell')], both)).toEqual(['verb:git_shell space']);
  });
  it('never shows a program in a place it does not offer', () => {
    expect(enabled([powershell7], { powershell7: { items: true, space: true } })).toEqual(['powershell7 space']);
  });
  it('drops the oldest choices before there are too many to read back', () => {
    let choices = {};
    for (let index = 0; index < 257; index += 1) choices = chooseProgram(choices, `verb:${index}x`, 'items', true);
    expect(Object.keys(choices)).toHaveLength(256);
    expect(Object.keys(choices).at(0)).toBe('verb:1x');
    expect(Object.keys(choices).at(-1)).toBe('verb:256x');
  });
});

describe('the installed program list', () => {
  beforeEach(() => { vi.mocked(installedMenuPrograms).mockReset(); forgetMenuPrograms(); });

  it('asks once for requests made together and tells its readers', async () => {
    vi.mocked(installedMenuPrograms).mockResolvedValue(installed);
    const listener = vi.fn();
    const unsubscribe = subscribeMenuPrograms(listener);
    expect(cachedMenuPrograms()).toBeNull();
    await Promise.all([refreshMenuPrograms(), refreshMenuPrograms()]);
    expect(installedMenuPrograms).toHaveBeenCalledTimes(1);
    expect(cachedMenuPrograms()).toBe(installed);
    expect(listener).toHaveBeenCalled();
    unsubscribe();
  });
  it('reports a failure, keeps the last list and recovers on the next request', async () => {
    vi.mocked(installedMenuPrograms).mockResolvedValueOnce(installed).mockRejectedValueOnce(new Error('unavailable')).mockResolvedValueOnce([]);
    await refreshMenuPrograms();
    await expect(refreshMenuPrograms()).rejects.toThrow('unavailable');
    expect(menuProgramList()).toEqual({ programs: installed, failed: true });
    await refreshMenuPrograms();
    expect(menuProgramList()).toEqual({ programs: [], failed: false });
  });
});
