const TYPES = ['mousedown', 'mouseup', 'auxclick'] as const;

export function bindMouseNavigation(
  host: Pick<Window, 'addEventListener' | 'removeEventListener'>,
  page: Pick<Document, 'elementFromPoint'>,
  travel: (pane: number | null, delta: -1 | 1) => void,
  ready: () => boolean,
): { dispose(): void } {
  const handle = (event: MouseEvent) => {
    if (event.button !== 3 && event.button !== 4) return;
    event.preventDefault();
    if (event.type !== 'mouseup' || !ready()) return;
    const holder = page.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLElement>('[data-pane]');
    const pane = holder ? Number(holder.dataset.pane) : null;
    travel(pane !== null && Number.isInteger(pane) ? pane : null, event.button === 3 ? -1 : 1);
  };
  for (const type of TYPES) host.addEventListener(type, handle as EventListener, { capture: true });
  return { dispose: () => { for (const type of TYPES) host.removeEventListener(type, handle as EventListener, { capture: true }); } };
}
