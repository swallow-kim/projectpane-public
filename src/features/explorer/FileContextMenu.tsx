import { t, useLanguage } from '../../shared/i18n';
import { Fragment, useLayoutEffect, useRef, useState } from 'react';
import { CheckIcon, ChevronRightIcon } from '../../shared/icons';

/** Menu groups, drawn top to bottom with a separator between neighbours. */
export type FileMenuGroup = 'open' | 'clipboard' | 'organize' | 'create' | 'info';
export type FileMenuAction = {
  /** Stable within one menu; a child's id carries its parent's, as in `other/file|code`. */
  readonly id: string;
  readonly group: FileMenuGroup;
  readonly label: string;
  readonly opens?: boolean;
  readonly description?: string;
  readonly disabled?: boolean;
  /** Set on an item that is on or off; it is drawn with a check mark and announced as a checkbox item. */
  readonly checked?: boolean;
  /** Draws a dot on the item, as for an update that is ready. */
  readonly attention?: boolean;
  readonly shortcut?: 'F2' | 'Delete' | 'Shift+Delete' | 'Alt+Enter' | 'Ctrl+C' | 'Ctrl+X' | 'Ctrl+V' | 'Ctrl+Shift+C' | 'Ctrl+Shift+D' | 'Ctrl+Shift+E';
  /** Items of a submenu opened to the right of this item. */
  readonly children?: readonly FileMenuAction[];
  readonly run: (at?: { x: number; y: number }) => void;
};

/** The action with `id`, at the top level or inside a submenu. */
export function findMenuAction(actions: readonly FileMenuAction[] | undefined, id: string): FileMenuAction | undefined {
  for (const action of actions ?? []) {
    if (action.id === id) return action;
    const child = action.children?.find(item => item.id === id);
    if (child) return child;
  }
  return undefined;
}

export function FileContextMenu({ x, y, actions, close, run, label, flipX, back, alignEnd = false }: {
  readonly x: number; readonly y: number; readonly actions: readonly FileMenuAction[]; readonly close: () => void;
  // The menu's accessible name; file actions unless given.
  readonly label?: string;
  readonly run?: (action: FileMenuAction, at: { x: number; y: number }) => void;
  /** A submenu's left edge to flip to when it does not fit to the right of its item. */
  readonly flipX?: number;
  /** Closes this submenu only and returns focus to its item. */
  readonly back?: () => void;
  /** Puts the menu's right edge at `x`, for a menu button at the window's right side. */
  readonly alignEnd?: boolean;
}) {
  const language = useLanguage();
  const menu = useRef<HTMLDivElement>(null);
  const [submenu, setSubmenu] = useState<{ id: string; x: number; y: number; flipX: number; opener: HTMLButtonElement } | null>(null);
  const nested = back !== undefined;
  useLayoutEffect(() => {
    const element = menu.current;
    if (!element) return;
    const bounds = element.getBoundingClientRect();
    const left = alignEnd ? x - bounds.width : flipX !== undefined && x + bounds.width > window.innerWidth - 4 ? flipX - bounds.width : x;
    element.style.left = `${Math.max(4, Math.min(left, window.innerWidth - bounds.width - 4))}px`;
    element.style.top = `${Math.max(4, Math.min(y, window.innerHeight - bounds.height - 4))}px`;
    element.querySelector<HTMLButtonElement>(':scope > button:not(:disabled)')?.focus();
    // The top menu closes on an outside click or a window switch; a submenu
    // lies inside it and closes with it.
    if (nested) return;
    const outside = (event: PointerEvent) => { if (!element.contains(event.target as Node)) close(); };
    const blur = () => close();
    document.addEventListener('pointerdown', outside, true);
    window.addEventListener('blur', blur);
    return () => { document.removeEventListener('pointerdown', outside, true); window.removeEventListener('blur', blur); };
  }, [x, y, flipX, alignEnd, close, nested, language]);
  const open = (action: FileMenuAction, opener: HTMLButtonElement) => {
    const bounds = opener.getBoundingClientRect();
    setSubmenu({ id: action.id, x: bounds.right, y: bounds.top, flipX: bounds.left, opener });
  };
  const leave = () => {
    const opener = submenu?.opener;
    setSubmenu(null);
    opener?.focus();
  };
  const opened = submenu ? actions.find(action => action.id === submenu.id && action.children?.length) : undefined;
  const checks = actions.some(action => action.checked !== undefined);
  return <div ref={menu} className="file-context-menu" data-checks={checks || undefined} role="menu" aria-label={label ?? t("파일 작업 메뉴", "File actions")} style={{ left: x, top: y }}
    onContextMenu={event => event.preventDefault()} onKeyDown={event => {
      event.stopPropagation();
      // Only this menu's own items; an open submenu handles its own keys.
      const buttons = [...(menu.current?.querySelectorAll<HTMLButtonElement>(':scope > button:not(:disabled)') ?? [])];
      const current = buttons.indexOf(document.activeElement as HTMLButtonElement);
      if (event.key === 'Tab') { event.preventDefault(); close(); return; }
      if (event.key === 'Escape' || (event.key === 'ArrowLeft' && back)) { event.preventDefault(); if (back) back(); else close(); return; }
      if (event.key === 'ArrowRight') {
        const focused = buttons[current];
        const action = actions.find(item => item.id === focused?.dataset.menuId);
        if (focused && action?.children?.length) { event.preventDefault(); open(action, focused); }
        return;
      }
      const index = event.key === 'ArrowDown' ? (current + 1) % buttons.length
        : event.key === 'ArrowUp' ? (current - 1 + buttons.length) % buttons.length
        : event.key === 'Home' ? 0 : event.key === 'End' ? buttons.length - 1 : null;
      if (index !== null) { event.preventDefault(); buttons[index]?.focus(); }
    }}>
    {actions.map((action, index) => <Fragment key={action.id}>
      {index > 0 && actions[index - 1]?.group !== action.group && <div role="separator" className="file-context-menu-separator" />}
      <button role={action.checked === undefined ? 'menuitem' : 'menuitemcheckbox'} aria-checked={action.checked} type="button" data-menu-id={action.id} title={action.description} disabled={action.disabled} aria-keyshortcuts={action.shortcut}
        aria-haspopup={action.children ? 'menu' : undefined} aria-expanded={action.children ? opened?.id === action.id : undefined}
        onClick={event => {
          if (action.children) {
            if (opened?.id === action.id) setSubmenu(null); else open(action, event.currentTarget);
            return;
          }
          close();
          if (run) run(action, { x, y }); else action.run({ x, y });
        }}>{checks && <span className="file-context-menu-check" aria-hidden="true">{action.checked && <CheckIcon size={14} />}</span>}<span className="file-context-menu-label">{action.label}{action.attention && <span className="attention-dot" aria-hidden="true" />}</span>{action.shortcut && <kbd aria-hidden="true">{action.shortcut}</kbd>}{action.children && <span className="file-context-menu-arrow" aria-hidden="true"><ChevronRightIcon size={12} /></span>}</button>
    </Fragment>)}
    {opened?.children && submenu && <FileContextMenu x={submenu.x} y={submenu.y} flipX={submenu.flipX} label={opened.label} actions={opened.children} close={close} run={run} back={leave} />}
  </div>;
}
