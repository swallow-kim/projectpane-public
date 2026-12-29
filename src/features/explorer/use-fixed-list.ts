import { useLayoutEffect, useRef, useState, type RefObject } from 'react';
import { revealRow, ROW_HEIGHT, visibleRange } from './fixed-list';

/** `endSpace` is the blank height kept below the last row. */
export function useFixedList(count: number, scroller: RefObject<HTMLDivElement | null>, endSpace = 0) {
  const [viewport, setViewport] = useState({ top: 0, height: 0 });
  const measured = useRef({ top: 0, height: 0, scrollHeight: 0 });
  useLayoutEffect(() => {
    const element = scroller.current;
    if (!element) return;
    let frame = 0;
    const measure = (resized = false) => {
      frame = 0;
      const top = element.scrollTop, height = element.clientHeight;
      // A scheduled scroll frame may run before ResizeObserver. Keep its
      // previous height until the resize callback has applied anchoring.
      measured.current = { top, height: resized ? height : measured.current.height, scrollHeight: element.scrollHeight };
      setViewport(previous => previous.top === top && previous.height === height ? previous : { top, height });
    };
    const schedule = () => { if (!frame) frame = requestAnimationFrame(() => measure()); };
    const observer = new ResizeObserver(() => {
      const previous = measured.current;
      // Late toolbar/status layout can shrink the viewport after End has
      // revealed the last row. Preserve that bottom position, or the one in
      // the space below it, but never override a subsequent user scroll or a
      // changed listing length. A list at its top stays there, also when only
      // the space at its end does not fit.
      if (previous.top > 0 && previous.height > element.clientHeight && previous.scrollHeight === element.scrollHeight
        && Math.abs(element.scrollTop - previous.top) <= 1
        && previous.top + previous.height >= previous.scrollHeight - endSpace - 1) {
        element.scrollTop = Math.max(0, element.scrollHeight - endSpace - element.clientHeight, previous.top + previous.height - element.clientHeight);
      }
      measure(true);
    });
    observer.observe(element);
    element.addEventListener('scroll', schedule, { passive: true });
    measure(true);
    return () => { observer.disconnect(); element.removeEventListener('scroll', schedule); cancelAnimationFrame(frame); };
  }, [scroller, endSpace]);
  const range = visibleRange(count, viewport.top, viewport.height);
  const rows = Array.from({ length: range.end - range.first }, (_, offset) => {
    const index = range.first + offset;
    return { index, key: index, start: index * ROW_HEIGHT, size: ROW_HEIGHT };
  });
  // Reads a scroll position set in code now, instead of on the next scroll frame.
  const sync = () => {
    const element = scroller.current;
    if (!element) return;
    measured.current = { top: element.scrollTop, height: element.clientHeight, scrollHeight: element.scrollHeight };
    setViewport({ top: element.scrollTop, height: element.clientHeight });
  };
  return {
    rows, totalSize: count * ROW_HEIGHT + endSpace, sync,
    scrollToIndex(index: number) {
      const element = scroller.current;
      if (!element || !count) return;
      element.scrollTop = revealRow(Math.max(0, Math.min(count - 1, index)), element.scrollTop, element.clientHeight);
      sync();
    },
  };
}
