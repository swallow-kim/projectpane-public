// The nine boxes of the dialog for permissions: read, write and execute for the
// owner, the group and everybody else, in the order of `rwxrwxrwx`.

/** `mixed` where the files differ, or where nobody knows. */
export type Box = boolean | 'mixed';
export interface ModeChange { readonly set: number; readonly clear: number }

const BITS = Array.from({ length: 9 }, (_, place) => 0o400 >> place);

/** What the files have in common. The permissions of a link are not known: it stands for what it leads to. */
export function modeState(modes: readonly (number | null)[]): readonly Box[] {
  return BITS.map(bit => {
    const on = modes.map(mode => mode === null ? null : (mode & bit) !== 0);
    const [first = null] = on;
    return first !== null && on.every(value => value === first) ? first : 'mixed';
  });
}

/** What has to change at each file, so that the boxes which are not as before are as they are now. */
export function modeChange(before: readonly Box[], after: readonly Box[]): ModeChange {
  const changed = (to: boolean) => BITS.reduce((sum, bit, place) => after[place] === to && before[place] !== to ? sum | bit : sum, 0);
  return { set: changed(true), clear: changed(false) };
}

/** What a click makes of a box. Where the files differed at first, every third click leaves them as they are. */
export function nextBox(box: Box, first: Box): Box {
  if (box === 'mixed') return true;
  return !box && first === 'mixed' ? 'mixed' : !box;
}

/** The boxes as a number such as `755`; empty while one of them is in between. */
export function modeDigits(boxes: readonly Box[]): string {
  if (boxes.includes('mixed')) return '';
  return BITS.reduce((sum, bit, place) => boxes[place] ? sum | bit : sum, 0).toString(8).padStart(3, '0');
}

export function stateOfDigits(digits: string): readonly Box[] | null {
  return /^[0-7]{3}$/.test(digits) ? modeState([Number.parseInt(digits, 8)]) : null;
}

/** What stays of a typed text. `0755` means the same as `755`. Another fourth digit stays too, as `2775` is not `277`. */
export function typedDigits(text: string): string {
  const digits = text.replace(/[^0-7]/g, '').slice(0, 4);
  return digits.length === 4 && digits.startsWith('0') ? digits.slice(1) : digits;
}
