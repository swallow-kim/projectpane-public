import { t, useLanguage } from '../../shared/i18n';
import { useCallback, useRef, useState, type CSSProperties, type PointerEvent } from 'react';
import { FileContextMenu } from './FileContextMenu';
import { clampColumn, COLUMN_LABELS, COLUMN_MAX, COLUMN_MIN, columnMinimumWidth, columnStorageKey, columnTemplate, DEFAULT_COLUMNS, parseColumns, type ColumnWidths } from './column-widths';
import { COLUMN_SORT, columnSortState } from './column-sort';
import type { TabView } from './navigation';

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
 * A right-click, the Menu key or Shift+F10 on the row opens its menu, which
 * holds "Folders first".
 */
export function ColumnHeading({ widths, change, view, sort, disabled = false, toggleFoldersFirst, permissions = false }: {
  readonly widths: ColumnWidths;
  readonly change: (next: ColumnWidths, persist: boolean) => void;
  readonly view: TabView;
  readonly sort: (key: TabView['sort']) => void;
  /** Sorting is unavailable, as for the synthetic list. */
  readonly disabled?: boolean;
  /** Turns "Folders first" on or off; absent where the list cannot be sorted. */
  readonly toggleFoldersFirst?: () => void;
  /** The second column holds permissions instead of types, as on a server. */
  readonly permissions?: boolean;
}) {
  useLanguage();
  const heading = useRef<HTMLDivElement>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; opener: HTMLElement | null } | null>(null);
  const closeMenu = useCallback(() => setMenu(current => {
    (current?.opener?.isConnected ? current.opener : heading.current?.querySelector<HTMLElement>('.column-sort'))?.focus({ preventScroll: true });
    return null;
  }), []);
  const menuAvailable = !disabled && toggleFoldersFirst !== undefined;
  const drag = useRef<{ pointerId: number; startX: number; startWidth: number; index: number; original: ColumnWidths; next: ColumnWidths } | null>(null);
  const [resizing, setResizing] = useState(false);
  const finish = (event: PointerEvent<HTMLElement>, commit: boolean) => {
    const active = drag.current;
    if (!active || active.pointerId !== event.pointerId) return;
    drag.current = null; setResizing(false);
    change(commit ? active.next : active.original, commit);
    if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId);
  };
  return <><div ref={heading} className="column-heading marquee-heading" data-resizing={resizing}
    onContextMenu={event => {
      if (!menuAvailable || drag.current) return;
      event.preventDefault();
      setMenu({ x: event.clientX, y: event.clientY, opener: document.activeElement instanceof HTMLElement && event.currentTarget.contains(document.activeElement) ? document.activeElement : null });
    }}
    onKeyDown={event => {
      if (!menuAvailable || event.altKey || event.ctrlKey || event.metaKey || !(event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10'))) return;
      event.preventDefault(); event.stopPropagation();
      const opener = event.target instanceof HTMLElement ? event.target : null;
      const bounds = (opener ?? event.currentTarget).getBoundingClientRect();
      setMenu({ x: bounds.left, y: bounds.bottom, opener });
    }}>
    {COLUMN_LABELS.map((labelKo, index) => {
      const label = permissions && index === 1 ? t('권한', 'Permissions') : t(labelKo, COLUMN_LABELS_EN[index]);
      const sorted = columnSortState(view, COLUMN_SORT[index]);
      return <span className="column-label" data-sort={sorted} key={labelKo} title={index === 3 ? t("PC 현지 시간", "PC local time") : undefined}>
      {/* The handle is a sibling, so its clicks, double-clicks and drags never reach this button. */}
      <button type="button" className="column-sort" disabled={disabled} aria-haspopup={menuAvailable ? 'menu' : undefined} onClick={() => { if (!drag.current) sort(COLUMN_SORT[index]); }}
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
  </div>
    {menu && toggleFoldersFirst && <FileContextMenu x={menu.x} y={menu.y} label={t("목록 보기 메뉴", "List view menu")} close={closeMenu}
      actions={[{ id: 'folders-first', group: 'info', label: t("폴더 우선", "Folders first"), checked: view.foldersFirst, run: toggleFoldersFirst }]} />}
  </>;
}
