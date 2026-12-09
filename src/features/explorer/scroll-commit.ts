/** How long the list waits after its last scroll event before it stores the scroll position. */
export const SCROLL_COMMIT_MS = 150;

/**
 * Keeps the latest pushed value and commits it once, `delayMs` after the last
 * push. `flush` commits a waiting value at once; `cancel` drops it.
 */
export function createScrollCommit<T>(commit: (value: T) => void, delayMs = SCROLL_COMMIT_MS): { push(value: T): void; flush(): void; cancel(): void } {
  let pending: { readonly value: T } | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const cancel = () => {
    clearTimeout(timer);
    timer = undefined;
    pending = null;
  };
  const flush = () => {
    const held = pending;
    cancel();
    if (held) commit(held.value);
  };
  return {
    push(value) {
      clearTimeout(timer);
      pending = { value };
      timer = setTimeout(flush, delayMs);
    },
    flush,
    cancel,
  };
}
