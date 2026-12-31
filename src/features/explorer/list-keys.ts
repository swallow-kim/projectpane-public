import { t } from '../../shared/i18n';

export type KeyPress = Readonly<Record<'ctrlKey' | 'shiftKey' | 'altKey' | 'metaKey', boolean> & { key: string }>;
type Modifiers = Pick<KeyPress, 'ctrlKey' | 'shiftKey' | 'metaKey'>;
const MOVE_KEYS = ['Home', 'End', 'ArrowDown', 'ArrowUp', 'PageDown', 'PageUp', ' '] as const;
export type MoveKey = typeof MOVE_KEYS[number];
/** The items of the file menu that have a shortcut in the list, by their id there. */
export type ShortcutAction = 'copy' | 'cut' | 'paste' | 'absolute-path' | 'rename' | 'recycle' | 'delete' | 'properties';
/** How the id of the menu item begins that downloads to the pane beside. The folder shown there follows. */
export const DOWNLOAD_BESIDE = 'download-beside:';
/** What a key pressed in the file list asks for. */
export type HeldKey =
  | { readonly kind: 'action'; readonly id: ShortcutAction }
  | { readonly kind: 'paste-legacy' | 'select-all' | 'open' }
  | { readonly kind: 'menu'; readonly native: boolean }
  | { readonly kind: 'move'; readonly key: MoveKey; readonly modifiers: Modifiers }
  /** A character typed to go to a matching name, and when. */
  | { readonly kind: 'jump'; readonly key: string; readonly at: number };

// More keys than this are not pressed while a list is read; something holds one down.
const MAX_HELD_KEYS = 64;

const action = (id: ShortcutAction): HeldKey => ({ kind: 'action', id });

/** What `event` asks the list for, or null for a key that is not the list's. Characters typed to find a name are not looked at. On a server there is no Recycle Bin. */
export function listKey(event: KeyPress, onServer = false): HeldKey | null {
  const { ctrlKey, shiftKey, altKey, metaKey } = event;
  const key = event.key.length === 1 ? event.key.toLowerCase() : event.key;
  if (altKey) return key === 'Enter' && !ctrlKey && !shiftKey && !metaKey ? action('properties') : null;
  if (key === 'ContextMenu' || (key === 'F10' && shiftKey)) return { kind: 'menu', native: key === 'F10' && ctrlKey };
  if (key === 'a' && (ctrlKey || metaKey)) return { kind: 'select-all' };
  if (ctrlKey && !metaKey) {
    if (key === 'c') return action(shiftKey ? 'absolute-path' : 'copy');
    if (key === 'v') return shiftKey ? { kind: 'paste-legacy' } : action('paste');
    if (key === 'x' && !shiftKey) return action('cut');
  }
  if (!ctrlKey && !metaKey) {
    if (key === 'F2' && !shiftKey) return action('rename');
    if (key === 'Delete') return action(shiftKey || onServer ? 'delete' : 'recycle');
  }
  if (key === 'Enter') return { kind: 'open' };
  const move = MOVE_KEYS.find(value => value === key);
  return move === undefined ? null : { kind: 'move', key: move, modifiers: { ctrlKey, shiftKey, metaKey } };
}

/** The row `key` goes to from row `from`; it may lie outside the list. */
export function stepFrom(key: MoveKey, from: number, count: number, page: number): number {
  switch (key) {
    case 'Home': return 0;
    case 'End': return count - 1;
    case 'ArrowDown': return from + 1;
    case 'ArrowUp': return from - 1;
    case 'PageDown': return from + page;
    case 'PageUp': return from - page;
    case ' ': return from;
  }
}

/** The name of a menu item that has a shortcut. */
export function shortcutLabel(id: ShortcutAction): string {
  switch (id) {
    case 'copy': return t("복사", "Copy");
    case 'cut': return t("잘라내기", "Cut");
    case 'paste': return t("붙여넣기", "Paste");
    case 'absolute-path': return t("절대경로 복사", "Copy absolute path");
    case 'rename': return t("이름 변경", "Rename");
    case 'recycle': return t("휴지통으로 이동", "Move to Recycle Bin");
    case 'delete': return t("영구 삭제", "Delete permanently");
    case 'properties': return t("Windows 속성", "Windows properties");
  }
}

/** What to call a held key while it waits; null for one that only moves the focus or opens a menu. */
export function heldLabel(key: HeldKey): string | null {
  switch (key.kind) {
    case 'action': return shortcutLabel(key.id);
    case 'paste-legacy': return shortcutLabel('paste');
    case 'select-all': return t("모두 선택", "Select all");
    case 'open': return t("열기", "Open");
    default: return null;
  }
}

export const isPaste = (key: HeldKey) => key.kind === 'paste-legacy' || (key.kind === 'action' && key.id === 'paste');
const selects = (key: HeldKey) => key.kind === 'move' || key.kind === 'select-all' || key.kind === 'jump';
/** A copy or a cut, which a later paste depends on. */
export const collects = (key: HeldKey) => key.kind === 'action' && (key.id === 'copy' || key.id === 'cut');
/** The menu item with this id leaves the keyboard in the list. What the others open takes it, so keys pressed after them are not the list's any more. */
export const leavesKeyboard = (id: string) => ['copy', 'cut', 'paste', 'absolute-path', 'relative-path', 'refresh'].includes(id) || id.startsWith(DOWNLOAD_BESIDE);
export const takesKeyboard = (key: HeldKey) => key.kind === 'menu' || (key.kind === 'action' && !leavesKeyboard(key.id));
/** Does the same wherever the focused row went, or without one. */
export const needsNoFocus = (key: HeldKey) => key.kind === 'select-all' || isPaste(key);

/**
 * `held` with `key` added after it. A shortcut pressed again while it waits
 * counts once, and one for the selection is left out, as in a list that can
 * act, when nothing is selected (`selected`) and no earlier key selects.
 */
export function holdKey<Key extends HeldKey>(held: readonly Key[], key: Key, selected: boolean): readonly Key[] {
  if (held.length >= MAX_HELD_KEYS) return held;
  const last: HeldKey | undefined = held.at(-1);
  if (key.kind !== 'move' && key.kind !== 'jump' && last?.kind === key.kind && (key.kind !== 'action' || (last.kind === 'action' && last.id === key.id))) return held;
  if (key.kind === 'action' && !isPaste(key) && !selected && !held.some(selects)) return held;
  return [...held, key];
}
