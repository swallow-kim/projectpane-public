import { MAX_FIND_PREFIX } from '../../shared/contracts';
import type { ListPosition } from './navigation';

// How long after the last character the next one still extends the same search.
export const JUMP_BUFFER_MS = 1000;

export type JumpBuffer = { readonly text: string; readonly at: number };
export const EMPTY_JUMP: JumpBuffer = { text: '', at: Number.NEGATIVE_INFINITY };

/**
 * Adds a character typed in the list. A single character, typed after a pause
 * or again and again, moves on from the focused row to the next name starting
 * with it; characters typed within a second form one name prefix searched from
 * the top of the list.
 */
export function typeJump(buffer: JumpBuffer, key: string, now: number): { readonly buffer: JumpBuffer; readonly prefix: string; readonly fromFocus: boolean } {
  const text = (now - buffer.at <= JUMP_BUFFER_MS ? buffer.text : '') + key;
  const characters = Array.from(text.toLowerCase());
  const fromFocus = characters.every(character => character === characters[0]);
  return { buffer: { text, at: now }, prefix: fromFocus ? key : Array.from(text).slice(0, MAX_FIND_PREFIX).join(''), fromFocus };
}

/**
 * The row a search from the focus moves on from: the row being selected, else
 * the focused row. With no row focused (`focusedId` is null, as after the
 * focused row vanished in a refresh) there is none, and the search starts at the top.
 */
export function jumpOrigin(requested: number | null, position: Pick<ListPosition, 'focusedId' | 'focusedIndex'>): number | null {
  return requested ?? (position.focusedId === null ? null : position.focusedIndex);
}
