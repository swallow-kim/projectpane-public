import { useRef, type KeyboardEvent, type SyntheticEvent } from 'react';

/**
 * For a dialog with text fields: Enter and Escape that end an IME composition
 * neither submit nor close it, and while they are held down they act once.
 * `props` go on the dialog; ask `busy` before submitting.
 */
export function useImeDialog(close: () => void) {
  const composing = useRef(false);
  /** The key that ended the composition is still down. */
  const settling = useRef(false);
  const busy = () => composing.current || settling.current;
  const settle = () => { if (!composing.current) settling.current = false; };
  return { busy, props: {
    onCancel: (event: SyntheticEvent) => { event.preventDefault(); if (!busy()) close(); },
    onKeyDown: (event: KeyboardEvent) => {
      event.stopPropagation();
      const commits = event.key === 'Enter' || event.key === 'Escape';
      if (commits && (event.repeat || busy() || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229)) { event.preventDefault(); return; }
      if (!commits) settling.current = false;
      if (event.key === 'Escape') { event.preventDefault(); close(); }
    },
    onKeyUp: settle,
    onPointerDown: settle,
    onCompositionStart: () => { composing.current = true; },
    onCompositionEnd: () => { composing.current = false; settling.current = true; },
  } };
}
