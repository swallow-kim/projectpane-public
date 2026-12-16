import { useEffect, useRef, type RefObject } from 'react';

const MIN_THUMB = 24;

/**
 * A thin scroll bar drawn over the bottom edge of a sideways-scrolling tab
 * strip, only while the tabs do not fit. It takes no room, its thumb can be
 * dragged, and a plain mouse wheel over the strip scrolls it sideways.
 *
 * It is the pointer's way to scroll; the keyboard moves through the tabs
 * themselves, so it is hidden from assistive technology. It must sit next to
 * the strip inside an element that holds nothing else. The native bar is not
 * used: it would take height from the tabs, and a press on it would drag the
 * window, because the strip is part of the title bar.
 */
export function TabScrollbar({ strip }: { readonly strip: RefObject<HTMLElement | null> }) {
  const bar = useRef<HTMLDivElement>(null);
  const thumb = useRef<HTMLDivElement>(null);
  const drag = useRef<{ readonly x: number; readonly scroll: number } | null>(null);
  const update = useRef(() => {
    const element = strip.current;
    if (!element || !bar.current || !thumb.current) return;
    const range = element.scrollWidth - element.clientWidth;
    bar.current.hidden = range <= 1;
    if (range <= 1) return;
    const width = Math.max(MIN_THUMB, element.clientWidth ** 2 / element.scrollWidth);
    thumb.current.style.width = `${width}px`;
    thumb.current.style.transform = `translateX(${element.scrollLeft / range * (element.clientWidth - width)}px)`;
  }).current;
  // The strip's owner renders again when its tabs change, and this with it.
  useEffect(update);
  useEffect(() => {
    const element = strip.current;
    const area = bar.current?.parentElement;
    if (!element || !area) return;
    const wheel = (event: WheelEvent) => {
      if (event.ctrlKey || event.deltaX !== 0 || event.deltaY === 0 || element.scrollWidth - element.clientWidth <= 1) return;
      event.preventDefault();
      element.scrollLeft += event.deltaY * (event.deltaMode === WheelEvent.DOM_DELTA_LINE ? 32 : event.deltaMode === WheelEvent.DOM_DELTA_PAGE ? element.clientWidth : 1);
    };
    const resize = new ResizeObserver(update);
    resize.observe(element);
    element.addEventListener('scroll', update, { passive: true });
    area.addEventListener('wheel', wheel, { passive: false });
    return () => { resize.disconnect(); element.removeEventListener('scroll', update); area.removeEventListener('wheel', wheel); };
  }, [strip, update]);
  const end = () => { drag.current = null; thumb.current?.removeAttribute('data-dragging'); };
  return <div ref={bar} className="tab-scrollbar" aria-hidden="true" hidden>
    <div ref={thumb} className="tab-scrollbar__thumb"
      onPointerDown={event => {
        if (event.button !== 0 || !strip.current) return;
        event.preventDefault();
        drag.current = { x: event.clientX, scroll: strip.current.scrollLeft };
        event.currentTarget.setPointerCapture(event.pointerId);
        event.currentTarget.setAttribute('data-dragging', '');
      }}
      onPointerMove={event => {
        const element = strip.current;
        if (!drag.current || !element) return;
        const room = element.clientWidth - event.currentTarget.offsetWidth;
        if (room > 0) element.scrollLeft = drag.current.scroll + (event.clientX - drag.current.x) * (element.scrollWidth - element.clientWidth) / room;
      }}
      onPointerUp={end} onPointerCancel={end} onLostPointerCapture={end} />
  </div>;
}
