import { t, useLanguage } from '../shared/i18n';
import { useRef, type PointerEvent } from 'react';

export type LayoutCount = 1 | 2 | 3 | 4;
/** Sets a share of the parent in percent, or with `pixels` the width of the element before the splitter. */
export function Splitter({ axis, value, change, pixels }: {
  readonly axis: 'columns' | 'rows';
  readonly value: number;
  readonly change: (value: number) => void;
  readonly pixels?: { readonly min: number; readonly max: number; readonly label: string };
}) {
  useLanguage();
  const dragging = useRef<number | null>(null);
  const min = pixels?.min ?? 20, max = pixels?.max ?? 80, step = pixels ? 8 : 1, bigStep = pixels ? 40 : 10;
  const set = (next: number) => change(Math.max(min, Math.min(max, Math.round(next))));
  const stop = (element: HTMLDivElement, pointerId: number) => {
    if (dragging.current !== pointerId) return;
    dragging.current = null;
    if (element.hasPointerCapture(pointerId)) element.releasePointerCapture(pointerId);
  };
  const update = (event: PointerEvent<HTMLDivElement>) => {
    if (pixels) {
      const sized = event.currentTarget.previousElementSibling?.getBoundingClientRect();
      if (sized) set(event.clientX - sized.left);
      return;
    }
    const bounds = event.currentTarget.parentElement?.getBoundingClientRect();
    if (!bounds) return;
    const percent = axis === 'columns' ? (event.clientX - bounds.left) / bounds.width : (event.clientY - bounds.top) / bounds.height;
    set(percent * 100);
  };
  return <div role="separator" tabIndex={0} className={`splitter splitter-${axis}`} aria-label={pixels ? pixels.label : axis === 'columns' ? t('좌우 패널 비율', 'Horizontal pane ratio') : t('상하 패널 비율', 'Vertical pane ratio')}
    aria-orientation={axis === 'columns' ? 'vertical' : 'horizontal'} aria-valuemin={min} aria-valuemax={max} aria-valuenow={value}
    aria-valuetext={pixels ? `${value}px` : `${value}% / ${100 - value}%`}
    onPointerDown={event => { if (event.button !== 0 || dragging.current !== null) return; dragging.current = event.pointerId; event.currentTarget.setPointerCapture(event.pointerId); update(event); }}
    onPointerMove={event => {
      if (dragging.current !== event.pointerId) return;
      if (!(event.buttons & 1)) { stop(event.currentTarget, event.pointerId); return; }
      update(event);
    }}
    onPointerUp={event => stop(event.currentTarget, event.pointerId)}
    onPointerCancel={event => stop(event.currentTarget, event.pointerId)}
    onLostPointerCapture={event => { if (dragging.current === event.pointerId) dragging.current = null; }}
    onKeyDown={event => {
      if (event.defaultPrevented || event.nativeEvent.isComposing || event.keyCode === 229 || event.ctrlKey || event.altKey || event.metaKey) return;
      if (event.key === 'Escape' && dragging.current !== null) { event.preventDefault(); stop(event.currentTarget, dragging.current); return; }
      const backward = axis === 'columns' ? 'ArrowLeft' : 'ArrowUp';
      const forward = axis === 'columns' ? 'ArrowRight' : 'ArrowDown';
      const next = event.key === backward ? value - (event.shiftKey ? bigStep : step) : event.key === forward ? value + (event.shiftKey ? bigStep : step)
        : event.key === 'Home' ? min : event.key === 'End' ? max : null;
      if (next !== null) { event.preventDefault(); set(next); }
    }} />;
}
