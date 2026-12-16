import { useCallback, useRef, useState, type ReactNode } from 'react';
import { FileContextMenu, type FileMenuAction } from '../features/explorer/FileContextMenu';

/** A button that opens a menu below itself; the menu returns focus to the button when it closes. */
export function MenuButton({ label, title, className, items, children, disabled, describedBy, align = 'start' }: {
  /** The button's accessible name and the menu's. */
  readonly label: string;
  readonly title?: string;
  readonly className?: string;
  readonly items: readonly FileMenuAction[];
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
  return <>
    <button ref={button} type="button" className={className} aria-label={label} title={title ?? label} aria-describedby={describedBy} aria-haspopup="menu" aria-expanded={at !== null} disabled={disabled}
      onPointerDown={() => { wasOpen.current = at !== null; }}
      onClick={event => {
        if (wasOpen.current) { wasOpen.current = false; return; }
        const bounds = event.currentTarget.getBoundingClientRect();
        setAt({ x: align === 'end' ? bounds.right : bounds.left, y: bounds.bottom + 4 });
      }}>{children}</button>
    {at && <FileContextMenu x={at.x} y={at.y} label={label} actions={items} close={close} alignEnd={align === 'end'} />}
  </>;
}
