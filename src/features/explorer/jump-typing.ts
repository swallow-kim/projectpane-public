import { MAX_FIND_PREFIX } from '../../shared/contracts';

// How long after the last character the next one still extends the same search.
export const JUMP_BUFFER_MS = 1000;

export type JumpBuffer = { readonly text: string; readonly at: number };
export const EMPTY_JUMP: JumpBuffer = { text: '', at: Number.NEGATIVE_INFINITY };

/**
 * Adds a character typed in the list. Characters typed within a second form
 * one name prefix searched from the top of the list; one character typed
 * again and again moves on from the focused row instead.
 */
export function typeJump(buffer: JumpBuffer, key: string, now: number): { readonly buffer: JumpBuffer; readonly prefix: string; readonly fromFocus: boolean } {
  const text = (now - buffer.at <= JUMP_BUFFER_MS ? buffer.text : '') + key;
  const characters = Array.from(text.toLowerCase());
  const fromFocus = characters.length > 1 && characters.every(character => character === characters[0]);
  return { buffer: { text, at: now }, prefix: fromFocus ? key : Array.from(text).slice(0, MAX_FIND_PREFIX).join(''), fromFocus };
}
