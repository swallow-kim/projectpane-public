import { describe, expect, it } from 'vitest';
import { holdKey, listKey, stepFrom, type HeldKey, type KeyPress } from './list-keys';

const press = (key: string, modifiers: Partial<KeyPress> = {}): KeyPress => ({ key, ctrlKey: false, shiftKey: false, altKey: false, metaKey: false, ...modifiers });
const ctrl = { ctrlKey: true };
const shift = { shiftKey: true };
const none = { ctrlKey: false, shiftKey: false, metaKey: false };

describe('keys of the file list', () => {
  it('names the menu item a shortcut stands for', () => {
    expect(listKey(press('c', ctrl))).toEqual({ kind: 'action', id: 'copy' });
    expect(listKey(press('X', ctrl))).toEqual({ kind: 'action', id: 'cut' });
    expect(listKey(press('v', ctrl))).toEqual({ kind: 'action', id: 'paste' });
    expect(listKey(press('C', { ...ctrl, ...shift }))).toEqual({ kind: 'action', id: 'absolute-path' });
    expect(listKey(press('F2'))).toEqual({ kind: 'action', id: 'rename' });
    expect(listKey(press('Delete'))).toEqual({ kind: 'action', id: 'recycle' });
    expect(listKey(press('Delete', shift))).toEqual({ kind: 'action', id: 'delete' });
    // A server has no Recycle Bin.
    for (const how of [{}, shift]) expect(listKey(press('Delete', how), true)).toEqual({ kind: 'action', id: 'delete' });
    expect(listKey(press('Delete', ctrl), true)).toBeNull();
    expect(listKey(press('Enter', { altKey: true }))).toEqual({ kind: 'action', id: 'properties' });
  });

  it('knows the other keys of the list', () => {
    expect(listKey(press('V', { ...ctrl, ...shift }))).toEqual({ kind: 'paste-legacy' });
    expect(listKey(press('a', ctrl))).toEqual({ kind: 'select-all' });
    expect(listKey(press('a', { metaKey: true }))).toEqual({ kind: 'select-all' });
    expect(listKey(press('Enter'))).toEqual({ kind: 'open' });
    expect(listKey(press('ContextMenu'))).toEqual({ kind: 'menu', native: false });
    expect(listKey(press('F10', shift))).toEqual({ kind: 'menu', native: false });
    expect(listKey(press('F10', { ...ctrl, ...shift }))).toEqual({ kind: 'menu', native: true });
    expect(listKey(press('ArrowDown'))).toEqual({ kind: 'move', key: 'ArrowDown', modifiers: none });
    expect(listKey(press('End', shift))).toEqual({ kind: 'move', key: 'End', modifiers: { ...none, shiftKey: true } });
    expect(listKey(press(' ', ctrl))).toEqual({ kind: 'move', key: ' ', modifiers: { ...none, ctrlKey: true } });
  });

  it('leaves other keys alone', () => {
    for (const key of [press('F5'), press('Escape'), press('l', ctrl), press('n'), press('Tab'), press('ArrowUp', { altKey: true }), press('F2', ctrl), press('Delete', ctrl), press('F10')]) expect(listKey(key)).toBeNull();
  });

  it('finds the row a movement key goes to', () => {
    expect(stepFrom('Home', 5, 100, 10)).toBe(0);
    expect(stepFrom('End', 5, 100, 10)).toBe(99);
    expect(stepFrom('ArrowDown', 5, 100, 10)).toBe(6);
    expect(stepFrom('ArrowUp', 5, 100, 10)).toBe(4);
    expect(stepFrom('PageDown', 5, 100, 10)).toBe(15);
    expect(stepFrom('PageUp', 5, 100, 10)).toBe(-5);
    expect(stepFrom(' ', 5, 100, 10)).toBe(5);
  });
});

describe('keys held until the list can act', () => {
  const holdAll = (selected: boolean, keys: readonly KeyPress[]) => keys.reduce<readonly HeldKey[]>((held, key) => holdKey(held, listKey(key)!, selected), []);
  const hold = (...keys: readonly KeyPress[]) => holdAll(false, keys);

  it('keeps them in the order they were pressed', () => {
    expect(hold(press('a', ctrl), press('x', ctrl)).map(key => key.kind === 'action' ? key.id : key.kind)).toEqual(['select-all', 'cut']);
  });

  it('counts a shortcut pressed again while it waits once, but every movement', () => {
    expect(hold(press('v', ctrl), press('v', ctrl), press('v', ctrl))).toHaveLength(1);
    expect(hold(press('ArrowDown'), press('ArrowDown'))).toHaveLength(2);
    expect(holdAll(true, [press('v', ctrl), press('c', ctrl), press('v', ctrl)])).toHaveLength(3);
  });

  it('ignores a shortcut for the selection when nothing is or will be selected', () => {
    expect(hold(press('x', ctrl))).toEqual([]);
    expect(hold(press('Delete'))).toEqual([]);
    expect(hold(press('v', ctrl))).toHaveLength(1);
    expect(hold(press('ArrowDown'), press('x', ctrl))).toHaveLength(2);
    expect(holdKey([], { kind: 'action', id: 'cut' }, true)).toHaveLength(1);
  });

  it('stops at a sane number of keys', () => {
    const held = hold(...Array.from({ length: 500 }, () => press('ArrowDown')));
    expect(held.length).toBe(64);
  });
});
