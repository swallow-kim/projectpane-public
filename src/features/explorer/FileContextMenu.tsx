import { t, useLanguage } from '../../shared/i18n';
import { Fragment, useLayoutEffect, useRef, useState } from 'react';
import { CheckIcon, ChevronRightIcon } from '../../shared/icons';

/** Menu groups, drawn top to bottom with a separator between neighbours. */
export type FileMenuGroup = 'open' | 'commands' | 'clipboard' | 'organize' | 'create' | 'info';
export type FileMenuAction = {
  /** Stable within one menu. */
  readonly id: string;
  readonly group: FileMenuGroup;
  /** Draws a separator above the item although its neighbour is of the same group. */
  readonly separated?: boolean;
  readonly label: string;
  readonly opens?: boolean;
  readonly description?: string;
  readonly disabled?: boolean;
  /** Set on an item that is on or off; it is drawn with a check mark and announced as a checkbox item. */
  readonly checked?: boolean;
  /** Draws a dot on the item, as for an update that is ready. */
  readonly attention?: boolean;
  /** Acts on the folder whatever is selected. */
  readonly onFolder?: boolean;
  readonly shortcut?: 'F2' | 'Delete' | 'Shift+Delete' | 'Alt+Enter' | 'Ctrl+C' | 'Ctrl+X' | 'Ctrl+V' | 'Ctrl+Shift+C' | 'Ctrl+Shift+D' | 'Ctrl+Shift+E';
  /** Items of a submenu, which opens beside this item; choosing the item itself runs nothing. */
  readonly children?: readonly FileMenuAction[];
  readonly run: (at?: { x: number; y: number }) => void;
};

/** The action with `id`, in the menu or in one of its submenus. */
export function findMenuAction(actions: readonly FileMenuAction[] | undefined, id: string): FileMenuAction | undefined {
  for (const action of actions ?? []) {
    const found = action.id === id ? action : findMenuAction(action.children, id);
    if (found) return found;
  }
  return undefined;
}

// Items that join a menu already on screen push others away. A click this soon
// after that was aimed at what was there before.
const MOVED_CLICK_MS = 400;
// Nobody has aimed at an item yet in a menu this new.
const JUST_OPENED_MS = 150;

export function FileContextMenu({ x, y, actions, close, run, label, flipX, leftward = false, back, alignEnd = false }: {
  readonly x: number; readonly y: number; readonly actions: readonly FileMenuAction[]; readonly close: () => void;
  // The menu's accessible name; file actions unless given.
  readonly label?: string;
  readonly run?: (action: FileMenuAction, at: { x: number; y: number }) => void;
  /** A submenu's right edge when it does not fit to the right of its item. */
  readonly flipX?: number;
  /** A submenu of one that opened to the left goes on to the left while there is room. */
  readonly leftward?: boolean;
  /** Closes this submenu only, and focuses its item. */
  readonly back?: () => void;
  /** Puts the menu's right edge at `x`, for a menu button at the window's right side. */
  readonly alignEnd?: boolean;
}) {
  const language = useLanguage();
  const menu = useRef<HTMLDivElement>(null);
  const drawn = useRef<{ x: number; y: number; openedAt: number; tops: ReadonlyMap<string, number> } | null>(null);
  const moved = useRef<{ until: number; ids: ReadonlySet<string> }>({ until: 0, ids: new Set() });
  const [submenu, setSubmenu] = useState<{ readonly id: string; readonly x: number; readonly y: number; readonly flipX: number; readonly leftward: boolean } | null>(null);
  const nested = back !== undefined;
  const shown = actions.map(action => action.id).join('\n');
  // Placed again when items join the open menu, so a longer menu stays inside the window.
  useLayoutEffect(() => {
    const element = menu.current;
    if (!element) return;
    const bounds = element.getBoundingClientRect();
    const fits = flipX === undefined || (!(leftward && flipX - bounds.width >= 4) && x + bounds.width <= window.innerWidth - 4);
    const left = alignEnd ? x - bounds.width : fits ? x : flipX - bounds.width;
    element.style.left = `${Math.max(4, Math.min(left, window.innerWidth - bounds.width - 4))}px`;
    element.style.top = `${Math.max(4, Math.min(y, window.innerHeight - bounds.height - 4))}px`;
    const tops = new Map([...element.querySelectorAll<HTMLButtonElement>(':scope > button')].map(button => [button.dataset.menuId ?? '', button.getBoundingClientRect().top]));
    const last = drawn.current;
    const now = performance.now();
    const before = last && last.x === x && last.y === y ? last : null;
    if (before && now - before.openedAt > JUST_OPENED_MS) {
      moved.current = { until: now + MOVED_CLICK_MS, ids: new Set([...tops].filter(([id, top]) => before.tops.get(id) !== top).map(([id]) => id)) };
    }
    drawn.current = { x, y, openedAt: before?.openedAt ?? now, tops };
  }, [x, y, flipX, leftward, alignEnd, language, shown]);
  useLayoutEffect(() => {
    const element = menu.current;
    if (!element) return;
    // Without an item to choose yet the menu itself takes the keyboard.
    (element.querySelector<HTMLButtonElement>(':scope > button:not(:disabled)') ?? element).focus();
    // A submenu lies inside the top menu and closes with it.
    if (nested) return;
    const outside = (event: PointerEvent) => { if (!element.contains(event.target as Node)) close(); };
    const blur = () => close();
    document.addEventListener('pointerdown', outside, true);
    window.addEventListener('blur', blur);
    return () => { document.removeEventListener('pointerdown', outside, true); window.removeEventListener('blur', blur); };
  }, [x, y, close, nested]);
  // The focused item can leave the open menu, as when its file is deleted. The
  // keyboard then stays with the menu, or Escape would no longer close it. A
  // submenu that waited for its items gives it to the first of them, and one
  // that lost them all takes it itself.
  useLayoutEffect(() => {
    if (document.activeElement === document.body || document.activeElement === menu.current) (menu.current?.querySelector<HTMLButtonElement>(':scope > button:not(:disabled)') ?? menu.current)?.focus();
  }, [actions]);
  const open = (action: FileMenuAction, opener: HTMLButtonElement) => {
    const bounds = opener.getBoundingClientRect();
    const wentLeft = flipX !== undefined && bounds.left < flipX;
    setSubmenu({ id: action.id, x: bounds.right, y: bounds.top, flipX: bounds.left, leftward: wentLeft });
  };
  const leaveSubmenu = () => {
    // Looked up, because an item that left the menu and came back is another button.
    [...(menu.current?.querySelectorAll<HTMLButtonElement>(':scope > button') ?? [])].find(button => button.dataset.menuId === submenu?.id)?.focus();
    setSubmenu(null);
  };
  const opened = submenu ? actions.find(action => action.id === submenu.id && action.children) : undefined;
  const checks = actions.some(action => action.checked !== undefined);
  return <div ref={menu} className="file-context-menu" data-checks={checks || undefined} role="menu" tabIndex={-1} aria-label={label ?? t("파일 작업 메뉴", "File actions")} style={{ left: x, top: y }}
    onContextMenu={event => event.preventDefault()} onKeyDown={event => {
      event.stopPropagation();
      // Only this menu's own items: an open submenu handles its own keys.
      const buttons = [...(menu.current?.querySelectorAll<HTMLButtonElement>(':scope > button:not(:disabled)') ?? [])];
      const current = buttons.indexOf(document.activeElement as HTMLButtonElement);
      if (event.key === 'Tab') { event.preventDefault(); close(); return; }
      if (event.key === 'Escape' || (event.key === 'ArrowLeft' && back)) { event.preventDefault(); if (back) back(); else close(); return; }
      if (event.key === 'ArrowRight') {
        const focused = buttons[current];
        const action = actions.find(item => item.id === focused?.dataset.menuId);
        if (focused && action?.children) { event.preventDefault(); open(action, focused); }
        return;
      }
      const index = event.key === 'ArrowDown' ? (current + 1) % buttons.length
        : event.key === 'ArrowUp' ? (current - 1 + buttons.length) % buttons.length
        : event.key === 'Home' ? 0 : event.key === 'End' ? buttons.length - 1 : null;
      if (index !== null) { event.preventDefault(); buttons[index]?.focus(); }
    }}>
    {actions.map((action, index) => <Fragment key={action.id}>
      {index > 0 && (action.separated || actions[index - 1]?.group !== action.group) && <div role="separator" className="file-context-menu-separator" />}
      <button role={action.checked === undefined ? 'menuitem' : 'menuitemcheckbox'} aria-checked={action.checked} type="button" data-menu-id={action.id} title={action.description} disabled={action.disabled} aria-keyshortcuts={action.shortcut}
        aria-haspopup={action.children ? 'menu' : undefined} aria-expanded={action.children ? opened?.id === action.id : undefined}
        onClick={event => {
          // `detail` is 0 for the keyboard, which follows the focused item wherever it goes.
          if (event.detail > 0 && performance.now() < moved.current.until && moved.current.ids.has(action.id)) return;
          if (action.children) {
            if (opened?.id === action.id) setSubmenu(null); else open(action, event.currentTarget);
            return;
          }
          close();
          if (run) run(action, { x, y }); else action.run({ x, y });
        }}>{checks && <span className="file-context-menu-check" aria-hidden="true">{action.checked && <CheckIcon size={14} />}</span>}<span className="file-context-menu-label">{action.label}{action.attention && <span className="attention-dot" aria-hidden="true" />}</span>{action.shortcut && <kbd aria-hidden="true">{action.shortcut}</kbd>}{action.children && <span className="file-context-menu-arrow" aria-hidden="true"><ChevronRightIcon size={12} /></span>}</button>
    </Fragment>)}
    {opened?.children && submenu && <FileContextMenu key={opened.id} x={submenu.x} y={submenu.y} flipX={submenu.flipX} leftward={submenu.leftward} label={opened.label} actions={opened.children} close={close} run={run} back={leaveSubmenu} />}
  </div>;
}
