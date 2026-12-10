import { useEffect, type RefObject } from 'react';

/** Shows the dialog as a modal while it is mounted; leaving returns focus to the control that opened it. */
export function useModal(dialog: RefObject<HTMLDialogElement | null>): void {
  useEffect(() => {
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const element = dialog.current;
    if (element && !element.open) element.showModal();
    return () => { if (opener?.isConnected && !opener.closest('[inert]')) opener.focus({ preventScroll: true }); };
  }, [dialog]);
}
