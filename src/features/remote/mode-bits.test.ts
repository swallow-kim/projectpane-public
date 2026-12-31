import { describe, expect, it } from 'vitest';
import { modeChange, modeDigits, modeState, nextBox, stateOfDigits, typedDigits, type Box } from './mode-bits';

const boxes = (text: string): Box[] => [...text].map(char => char === '?' ? 'mixed' : char !== '-');

describe('the nine boxes for permissions', () => {
  it('show what all of the files have', () => {
    expect(modeState([0o755])).toEqual(boxes('rwxr-xr-x'));
    expect(modeState([0o640, 0o640])).toEqual(boxes('rw-r-----'));
    // Whatever is above the nine is not shown.
    expect(modeState([0o4755])).toEqual(boxes('rwxr-xr-x'));
  });
  it('are in between where the files differ', () => {
    expect(modeState([0o755, 0o644])).toEqual(boxes('rw?r-?r-?'));
    expect(modeState([0o000, 0o777])).toEqual(boxes('?????????'));
  });
  it('are all in between as soon as nobody knows the permissions of one, as of a link', () => {
    expect(modeState([0o755, null])).toEqual(boxes('?????????'));
    expect(modeState([])).toEqual(boxes('?????????'));
  });
});

describe('the change that the boxes stand for', () => {
  it('has only the boxes that are another way now', () => {
    expect(modeChange(boxes('rwxr-xr-x'), boxes('rwxrwxr--'))).toEqual({ set: 0o020, clear: 0o001 });
    expect(modeChange(boxes('rwxr-xr-x'), boxes('rwxr-xr-x'))).toEqual({ set: 0, clear: 0 });
  });
  it('leaves alone what is still in between', () => {
    expect(modeChange(boxes('rw?r-?r-?'), boxes('rwxr-?r-?'))).toEqual({ set: 0o100, clear: 0 });
    expect(modeChange(boxes('?????????'), boxes('rw-r--r--'))).toEqual({ set: 0o644, clear: 0o133 });
  });
});

describe('a click on a box', () => {
  it('turns it on or off', () => {
    expect(nextBox(true, true)).toBe(false);
    expect(nextBox(false, true)).toBe(true);
  });
  it('comes back to where the files differ, if they do', () => {
    expect(nextBox('mixed', 'mixed')).toBe(true);
    expect(nextBox(true, 'mixed')).toBe(false);
    expect(nextBox(false, 'mixed')).toBe('mixed');
  });
});

describe('the same as a number', () => {
  it('has three digits, and none while a box is in between', () => {
    expect(modeDigits(boxes('rwxr-x--x'))).toBe('751');
    expect(modeDigits(boxes('---------'))).toBe('000');
    expect(modeDigits(boxes('rw?r-xr-x'))).toBe('');
  });
  it('fills the boxes once there are three', () => {
    expect(stateOfDigits('640')).toEqual(boxes('rw-r-----'));
    for (const text of ['', '6', '64', '6400', '648', '-64', '0x1']) expect(stateOfDigits(text), text).toBeNull();
  });
  it('takes only digits from 0 to 7, and four of them', () => {
    expect(typedDigits('755')).toBe('755');
    expect(typedDigits('7 5-5')).toBe('755');
    expect(typedDigits('75512')).toBe('7551');
    expect(typedDigits('rwx89')).toBe('');
  });
  it('is the usual one also when it is written with a 0 before it', () => {
    expect(typedDigits('0755')).toBe('755');
    expect(typedDigits('075')).toBe('075');
  });
  it('is not taken for another number when it has a fourth digit', () => {
    // The first digit is about more than who may do what.
    expect(typedDigits('2775')).toBe('2775');
    expect(stateOfDigits(typedDigits('2775'))).toBeNull();
  });
});
