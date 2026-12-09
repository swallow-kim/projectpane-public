import { describe, expect, it } from 'vitest';
import { EMPTY_JUMP, JUMP_BUFFER_MS, jumpOrigin, typeJump } from './jump-typing';

describe('jump-to-name typing', () => {
  it('collects characters typed within a second into one prefix searched from the top', () => {
    const first = typeJump(EMPTY_JUMP, 'b', 1000);
    expect(first).toMatchObject({ prefix: 'b', fromFocus: true });
    const second = typeJump(first.buffer, 'r', 1000 + JUMP_BUFFER_MS);
    expect(second).toMatchObject({ prefix: 'br', fromFocus: false });
    expect(typeJump(second.buffer, 'a', 1000 + JUMP_BUFFER_MS * 2 + 1)).toMatchObject({ prefix: 'a', fromFocus: true });
  });

  it('searches a single letter typed after a pause from the focused row', () => {
    expect(typeJump(EMPTY_JUMP, 'a', 0)).toMatchObject({ prefix: 'a', fromFocus: true });
    const typed = typeJump(typeJump(EMPTY_JUMP, 'b', 0).buffer, 'a', JUMP_BUFFER_MS + 1);
    expect(typed).toMatchObject({ prefix: 'a', fromFocus: true });
  });

  it('searches a single letter from the top when no row is focused', () => {
    expect(typeJump(EMPTY_JUMP, 'a', 0)).toMatchObject({ prefix: 'a', fromFocus: true });
    // A focused row: the search moves on from it (the worker wraps at the end).
    expect(jumpOrigin(null, { focusedId: 'entry-2', focusedIndex: 2 })).toBe(2);
    expect(jumpOrigin(null, { focusedId: 'entry-0', focusedIndex: 0 })).toBe(0);
    // The focused row vanished in a refresh, or a restored tab's focused row is gone: the
    // position keeps an index without a focused row, and a matching row 0 must not be skipped.
    expect(jumpOrigin(null, { focusedId: null, focusedIndex: 0 })).toBeNull();
    expect(jumpOrigin(null, { focusedId: null, focusedIndex: 5 })).toBeNull();
    // A row being selected by an earlier answer is where the next letter moves on from.
    expect(jumpOrigin(1, { focusedId: null, focusedIndex: 0 })).toBe(1);
    expect(jumpOrigin(1, { focusedId: 'entry-0', focusedIndex: 0 })).toBe(1);
  });

  it('moves on from the focused row when one character is repeated, in either case', () => {
    let state = typeJump(EMPTY_JUMP, 'a', 0);
    expect(state).toMatchObject({ prefix: 'a', fromFocus: true });
    state = typeJump(state.buffer, 'a', 100);
    expect(state).toMatchObject({ prefix: 'a', fromFocus: true });
    state = typeJump(state.buffer, 'A', 200);
    expect(state).toMatchObject({ prefix: 'A', fromFocus: true });
    expect(typeJump(state.buffer, 'b', 300)).toMatchObject({ prefix: 'aaAb', fromFocus: false });
    const korean = typeJump(typeJump(EMPTY_JUMP, '한', 0).buffer, '한', 10);
    expect(korean).toMatchObject({ prefix: '한', fromFocus: true });
  });

  it('never sends more than 64 characters', () => {
    let state = typeJump(EMPTY_JUMP, 'x', 0);
    for (let i = 1; i < 70; i++) state = typeJump(state.buffer, i % 2 ? 'y' : '가', i);
    expect(Array.from(state.prefix)).toHaveLength(64);
    expect(state.prefix.startsWith('xy가')).toBe(true);
  });
});
