/** Whoever has pressed a key so short a time ago may press the next one. */
const PAUSE_MS = 1500;
/** What ends when a dialog opens: a name that is typed in a list, and a menu. */
const ENDS = '.rename-field, [role="menu"]';

/**
 * Watches until `stop` whether somebody does something else. A question that
 * came up then would get the keys that are meant for that. It waits for what
 * fits `also` as well. Keys that are pressed in `own` belong to the question.
 */
export function watchUse({ also, own }: { readonly also?: string; readonly own?: string }) {
  let pressedAt = Number.NEGATIVE_INFINITY;
  const watching = new AbortController(), options = { capture: true, signal: watching.signal };
  const pressed = (event: Event) => {
    if (event instanceof KeyboardEvent && event.repeat) return;
    if (own && event.target instanceof Element && event.target.closest(own)) return;
    pressedAt = performance.now();
  };
  window.addEventListener('keydown', pressed, options);
  window.addEventListener('input', pressed, options);
  return {
    isInUse: () => document.querySelector(also ? `${ENDS}, ${also}` : ENDS) !== null || performance.now() - pressedAt < PAUSE_MS,
    stop: () => watching.abort(),
  };
}
