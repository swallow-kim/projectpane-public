import { useCallback, useRef, useState, type ReactNode } from 'react';
import { FileContextMenu, type FileMenuAction } from './FileContextMenu';

/** A button that opens a menu below itself; the menu returns focus to the button when it closes. */
export function MenuButton({ label, title, className, items, ready, children, disabled, describedBy, align = 'start' }: {
  /** The button's accessible name and the menu's. */
  readonly label: string;
  readonly title?: string;
  readonly className?: string;
  readonly items: readonly FileMenuAction[];
  /** Waited for before the menu opens, with the items that are there then. It stays closed when that is false. */
  readonly ready?: () => Promise<boolean>;
  readonly children: ReactNode;
  readonly disabled?: boolean;
  /** The id of text that adds to the button's name, such as what its dot means. */
  readonly describedBy?: string;
  /** Which edge of the button the menu lines up with. */
  readonly align?: 'start' | 'end';
}) {
  const button = useRef<HTMLButtonElement>(null);
  const [at, setAt] = useState<{ x: number; y: number } | null>(null);
  // The menu closes on the press that lands on its button; that click must not open it again.
  const wasOpen = useRef(false);
  const close = useCallback(() => { setAt(null); button.current?.focus({ preventScroll: true }); }, []);
  const open = () => {
    const bounds = button.current?.getBoundingClientRect();
    if (bounds && !button.current?.disabled) setAt({ x: align === 'end' ? bounds.right : bounds.left, y: bounds.bottom + 4 });
  };
  return <>
    <button ref={button} type="button" className={className} aria-label={label} title={title ?? label} aria-describedby={describedBy} aria-haspopup="menu" aria-expanded={at !== null} disabled={disabled}
      onPointerDown={() => { wasOpen.current = at !== null; }}
      onClick={() => {
        if (wasOpen.current) { wasOpen.current = false; return; }
        if (ready) void ready().then(isReady => { if (isReady) open(); }); else open();
      }}>{children}</button>
    {at && <FileContextMenu x={at.x} y={at.y} label={label} actions={items} close={close} alignEnd={align === 'end'} />}
  </>;
}
