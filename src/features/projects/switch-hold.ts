/**
 * The longest a project switch keeps the project being left on screen while
 * the next one's panes read the rows at their saved scroll positions. A pane
 * not ready by then is shown anyway: with its remembered rows if it has them,
 * otherwise with an empty list and "Reading" in its bottom row.
 */
export const PROJECT_SWITCH_WAIT_MS = 350;

/** Settles when every wait has settled, or after `limitMs`, whichever is first. */
export function waitAtMost(waits: readonly Promise<unknown>[], limitMs: number): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  return Promise.race([
    Promise.allSettled(waits).then(() => undefined),
    new Promise<void>(resolve => { timer = setTimeout(resolve, limitMs); }),
  ]).finally(() => clearTimeout(timer));
}
