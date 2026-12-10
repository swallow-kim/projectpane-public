export type ShellMenuPhase = 'preparing' | 'tracking' | 'invoking' | 'invoked' | 'cancelled' | 'inactive' | 'failed';

const PHASES: readonly string[] = ['preparing', 'tracking', 'invoking', 'invoked', 'cancelled', 'inactive', 'failed'];

export function bindShellMenuPhase(
  listen: (event: string, handler: (event: { payload: unknown }) => void) => Promise<() => void>,
  changed: (phase: ShellMenuPhase) => void,
): { dispose(): void } {
  let disposed = false;
  let stop: (() => void) | null = null;
  void listen('projectpane-shell-menu', event => {
    if (disposed || typeof event.payload !== 'string' || !PHASES.includes(event.payload)) return;
    changed(event.payload as ShellMenuPhase);
  }).then(release => { if (disposed) release(); else stop = release; }, () => { /* The pending notice still clears when the native call settles. */ });
  return { dispose() { disposed = true; stop?.(); stop = null; } };
}
