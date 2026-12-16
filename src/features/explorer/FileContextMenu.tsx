import { t, useLanguage } from '../../shared/i18n';
import { Fragment, useLayoutEffect, useRef } from 'react';
import { CheckIcon } from '../../shared/icons';

/** Menu groups, drawn top to bottom with a separator between neighbours. */
export type FileMenuGroup = 'open' | 'commands' | 'clipboard' | 'organize' | 'create' | 'info';
export type FileMenuAction = {
  /** Stable within one menu. */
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
  readonly shortcut?: 'F2' | 'Delete' | 'Shift+Delete' | 'Alt+Enter' | 'Ctrl+C' | 'Ctrl+X' | 'Ctrl+V' | 'Ctrl+Shift+C' | 'Ctrl+Shift+D';
  readonly run: (at?: { x: number; y: number }) => void;
};

export function FileContextMenu({ x, y, actions, close, run, label, alignEnd = false }: {
  readonly x: number; readonly y: number; readonly actions: readonly FileMenuAction[]; readonly close: () => void;
  // The menu's accessible name; file actions unless given.
  readonly label?: string;
  readonly run?: (action: FileMenuAction, at: { x: number; y: number }) => void;
  /** Puts the menu's right edge at `x`, for a menu button at the window's right side. */
  readonly alignEnd?: boolean;
}) {
  const language = useLanguage();
  const menu = useRef<HTMLDivElement>(null);
  // Placed again when items join the open menu, so a longer menu stays inside the window.
  useLayoutEffect(() => {
    const element = menu.current;
    if (!element) return;
    const bounds = element.getBoundingClientRect();
    const left = alignEnd ? x - bounds.width : x;
    element.style.left = `${Math.max(4, Math.min(left, window.innerWidth - bounds.width - 4))}px`;
    element.style.top = `${Math.max(4, Math.min(y, window.innerHeight - bounds.height - 4))}px`;
  }, [x, y, alignEnd, language, actions.length]);
  useLayoutEffect(() => {
    const element = menu.current;
    if (!element) return;
    element.querySelector<HTMLButtonElement>(':scope > button:not(:disabled)')?.focus();
    const outside = (event: PointerEvent) => { if (!element.contains(event.target as Node)) close(); };
    const blur = () => close();
    document.addEventListener('pointerdown', outside, true);
    window.addEventListener('blur', blur);
    return () => { document.removeEventListener('pointerdown', outside, true); window.removeEventListener('blur', blur); };
  }, [x, y, close]);
  const checks = actions.some(action => action.checked !== undefined);
  return <div ref={menu} className="file-context-menu" data-checks={checks || undefined} role="menu" aria-label={label ?? t("파일 작업 메뉴", "File actions")} style={{ left: x, top: y }}
    onContextMenu={event => event.preventDefault()} onKeyDown={event => {
      event.stopPropagation();
      const buttons = [...(menu.current?.querySelectorAll<HTMLButtonElement>(':scope > button:not(:disabled)') ?? [])];
      const current = buttons.indexOf(document.activeElement as HTMLButtonElement);
      if (event.key === 'Tab') { event.preventDefault(); close(); return; }
      if (event.key === 'Escape') { event.preventDefault(); close(); return; }
      const index = event.key === 'ArrowDown' ? (current + 1) % buttons.length
        : event.key === 'ArrowUp' ? (current - 1 + buttons.length) % buttons.length
        : event.key === 'Home' ? 0 : event.key === 'End' ? buttons.length - 1 : null;
      if (index !== null) { event.preventDefault(); buttons[index]?.focus(); }
    }}>
    {actions.map((action, index) => <Fragment key={action.id}>
      {index > 0 && actions[index - 1]?.group !== action.group && <div role="separator" className="file-context-menu-separator" />}
      <button role={action.checked === undefined ? 'menuitem' : 'menuitemcheckbox'} aria-checked={action.checked} type="button" data-menu-id={action.id} title={action.description} disabled={action.disabled} aria-keyshortcuts={action.shortcut}
        onClick={() => {
          close();
          if (run) run(action, { x, y }); else action.run({ x, y });
        }}>{checks && <span className="file-context-menu-check" aria-hidden="true">{action.checked && <CheckIcon size={14} />}</span>}<span className="file-context-menu-label">{action.label}{action.attention && <span className="attention-dot" aria-hidden="true" />}</span>{action.shortcut && <kbd aria-hidden="true">{action.shortcut}</kbd>}</button>
    </Fragment>)}
  </div>;
}
