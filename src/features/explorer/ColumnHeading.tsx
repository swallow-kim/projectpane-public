import { t, useLanguage } from '../../shared/i18n';
import { useRef, useState, type CSSProperties, type PointerEvent } from 'react';
import { clampColumn, COLUMN_LABELS, COLUMN_MAX, COLUMN_MIN, columnMinimumWidth, columnStorageKey, columnTemplate, DEFAULT_COLUMNS, parseColumns, type ColumnWidths } from './column-widths';
import { COLUMN_SORT, columnSortState } from './column-sort';
import type { TabView } from './navigation';
import './columns.css';

const COLUMN_LABELS_EN = ['Name', 'Type', 'Size', 'Date modified'] as const;

export function useColumnWidths(pane: number) {
  const [widths, setWidths] = useState<ColumnWidths>(() => {
    try { return parseColumns(localStorage.getItem(columnStorageKey(pane))); } catch { return DEFAULT_COLUMNS; }
  });
  const change = (next: ColumnWidths, persist: boolean) => {
    setWidths(next);
    if (persist) { try { localStorage.setItem(columnStorageKey(pane), JSON.stringify(next)); } catch { /* Resizing remains usable when storage is unavailable. */ } }
  };
  return { widths, change, style: { '--file-columns': columnTemplate(widths), '--file-columns-min': `${columnMinimumWidth(widths)}px` } as CSSProperties };
}

/**
 * Column titles with their resize handles. A title sorts the list by its
 * column (`sort` chooses the direction); the handle beside it only resizes.
 * The heading sits beside a listbox, not in a grid, so it has no row or
 * column-header roles: the sorted title says its direction in its name.
 */
export function ColumnHeading({ widths, change, view, sort, disabled = false }: {
  readonly widths: ColumnWidths;
  readonly change: (next: ColumnWidths, persist: boolean) => void;
  readonly view: TabView;
  readonly sort: (key: TabView['sort']) => void;
  /** Sorting is unavailable, as for the synthetic list. */
  readonly disabled?: boolean;
}) {
  useLanguage();
  const drag = useRef<{ pointerId: number; startX: number; startWidth: number; index: number; original: ColumnWidths; next: ColumnWidths } | null>(null);
  const [resizing, setResizing] = useState(false);
  const finish = (event: PointerEvent<HTMLElement>, commit: boolean) => {
    const active = drag.current;
    if (!active || active.pointerId !== event.pointerId) return;
    drag.current = null; setResizing(false);
    change(commit ? active.next : active.original, commit);
    if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId);
  };
  return <div className="column-heading marquee-heading" data-resizing={resizing}>
    {COLUMN_LABELS.map((labelKo, index) => {
      const label = t(labelKo, COLUMN_LABELS_EN[index]);
      const sorted = columnSortState(view, COLUMN_SORT[index]);
      return <span className="column-label" data-sort={sorted} key={labelKo} title={index === 3 ? t("PC 현지 시간", "PC local time") : undefined}>
      {/* The handle is a sibling, so its clicks, double-clicks and drags never reach this button. */}
      <button type="button" className="column-sort" disabled={disabled} onClick={() => { if (!drag.current) sort(COLUMN_SORT[index]); }}
        aria-label={sorted === 'ascending' ? t('{label}, 오름차순 정렬됨', '{label}, sorted ascending', { label })
          : sorted === 'descending' ? t('{label}, 내림차순 정렬됨', '{label}, sorted descending', { label }) : undefined}>{label}</button>
      <span className="column-resizer" role="separator" aria-orientation="vertical" tabIndex={0}
        aria-label={t('{label} 열 너비', '{label} column width', { label })} aria-valuemin={COLUMN_MIN[index]} aria-valuemax={COLUMN_MAX} aria-valuenow={widths[index] ?? COLUMN_MIN[index]} aria-valuetext={widths[index] === null ? t("자동 너비", "Automatic width") : t('{width} 픽셀', '{width} pixels', { width: widths[index] ?? 0 })}
        title={t("드래그 또는 좌우 화살표로 너비 조절 · 두 번 클릭하면 기본 너비", "Drag or use Left/Right arrows to resize · Double-click to reset")}
        onPointerDown={event => {
          if (event.button !== 0 || drag.current) return;
          event.preventDefault(); event.stopPropagation(); event.currentTarget.focus();
          const startWidth = event.currentTarget.parentElement?.getBoundingClientRect().width ?? COLUMN_MIN[index];
          drag.current = { pointerId: event.pointerId, startX: event.clientX, startWidth, index, original: widths, next: widths };
          event.currentTarget.setPointerCapture(event.pointerId); setResizing(true);
        }}
        onPointerMove={event => {
          const active = drag.current;
          if (!active || active.pointerId !== event.pointerId) return;
          const next = [...active.original]; next[active.index] = clampColumn(active.index, active.startWidth + event.clientX - active.startX);
          active.next = next; change(next, false);
        }}
        onPointerUp={event => finish(event, true)} onPointerCancel={event => finish(event, false)} onLostPointerCapture={event => finish(event, false)}
        onDoubleClick={event => { event.preventDefault(); event.stopPropagation(); const next = [...widths]; next[index] = DEFAULT_COLUMNS[index]; change(next, true); }}
        onKeyDown={event => {
          if (event.key === 'Escape' && drag.current) {
            event.preventDefault(); event.stopPropagation(); const active = drag.current; drag.current = null; setResizing(false); change(active.original, false);
            if (event.currentTarget.hasPointerCapture(active.pointerId)) event.currentTarget.releasePointerCapture(active.pointerId);
            return;
          }
          if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key) || drag.current) return;
          event.preventDefault(); event.stopPropagation();
          const current = event.currentTarget.parentElement?.getBoundingClientRect().width ?? COLUMN_MIN[index];
          const width = event.key === 'Home' ? COLUMN_MIN[index] : event.key === 'End' ? COLUMN_MAX : current + (event.key === 'ArrowRight' ? 1 : -1) * (event.shiftKey ? 1 : 10);
          const next = [...widths]; next[index] = clampColumn(index, width); change(next, true);
        }} />
    </span>;
    })}
  </div>;
}
