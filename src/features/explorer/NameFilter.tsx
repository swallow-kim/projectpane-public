import { t, useLanguage } from '../../shared/i18n';
import { FilterIcon } from '../../shared/icons';
import { useEffect, useImperativeHandle, useLayoutEffect, useRef, useState, type Ref } from 'react';
import type { TabView } from './navigation';
import { usePreference } from '../../shared/preferences';

export type NameFilterHandle = { typeFilter: (key: string) => boolean; eraseFilter: () => boolean; flushFilter: () => void };

/**
 * The pane's name filter. It is drawn as an icon until it is focused or holds
 * text, then as a search field; characters typed in the list start it.
 */
export function NameFilter({ pane, view, disabled, change, ref, returnToList }: {
  readonly ref?: Ref<NameFilterHandle>;
  readonly returnToList?: () => void;
  readonly pane: number;
  readonly view: TabView;
  readonly disabled: boolean;
  readonly change: (view: TabView) => void;
}) {
  useLanguage();
  const typing = usePreference('typing');
  const [filter, setFilter] = useState(view.filter);
  const composing = useRef(false);
  const input = useRef<HTMLInputElement>(null);
  const placeCaret = useRef(false);
  const latest = useRef({ view, change });
  latest.current = { view, change };
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const cancelFilter = () => {
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
  };
  const commitFilter = (value: string, immediate = false) => {
    cancelFilter();
    const apply = () => { timer.current = null; latest.current.change({ ...latest.current.view, filter: value }); };
    if (immediate) apply(); else timer.current = setTimeout(apply, 120);
  };
  useEffect(() => () => cancelFilter(), []);
  // The pane can clear the filter itself, to show a file that was searched for; the field follows unless typed text is still on its way.
  useEffect(() => { if (timer.current === null && !composing.current) setFilter(view.filter); }, [view.filter]);
  useImperativeHandle(ref, () => ({ typeFilter(key) {
    if (disabled || composing.current || !input.current) return false;
    // Starting from the list starts a fresh query; direct input editing keeps
    // its normal caret/selection behavior.
    placeCaret.current = true;
    setFilter(key); commitFilter(key);
    input.current.focus({ preventScroll: true });
    return true;
  },
  // Typed text still waiting for its delay is applied now, so a tab closed right after typing keeps it.
  flushFilter() {
    if (timer.current !== null && !composing.current) commitFilter(filter, true);
  },
  eraseFilter() {
    if (disabled || composing.current || !input.current || !filter) return false;
    const next = Array.from(filter).slice(0, -1).join('');
    placeCaret.current = true;
    setFilter(next); commitFilter(next);
    input.current.focus({ preventScroll: true });
    return true;
  } }));
  useLayoutEffect(() => {
    if (!placeCaret.current) return;
    placeCaret.current = false;
    input.current?.setSelectionRange(filter.length, filter.length);
  });
  useEffect(() => {
    const reset = () => { composing.current = false; };
    window.addEventListener('blur', reset);
    return () => window.removeEventListener('blur', reset);
  }, []);
  return <label className="name-filter" data-active={filter !== '' || undefined}>
    <FilterIcon className="name-filter__icon" />
    <input ref={input} type="search" aria-label={t('패널 {number} 이름 필터', 'Pane {number} name filter', { number: pane + 1 })} placeholder={t("이름 필터", "Filter by name")} title={typing === 'jump' ? t("이름 필터 · Esc: 비우고 목록으로", "Name filter · Esc: clear and return to the list") : t("목록에서 글자를 입력하면 새 필터 시작 · Esc: 비우고 목록으로", "Type in the list to start a new filter · Esc: clear and return to the list")} value={filter} disabled={disabled}
      onChange={event => { setFilter(event.target.value); if (!composing.current) commitFilter(event.target.value); }}
      onKeyDown={event => {
        if (event.key !== 'Escape' || event.defaultPrevented || composing.current || event.nativeEvent.isComposing || event.keyCode === 229
          || event.ctrlKey || event.altKey || event.metaKey) return;
        event.preventDefault(); event.stopPropagation();
        setFilter(''); commitFilter('', true); returnToList?.();
      }}
      onCompositionStart={() => { cancelFilter(); composing.current = true; }}
      onCompositionEnd={event => { composing.current = false; setFilter(event.currentTarget.value); commitFilter(event.currentTarget.value); }} />
  </label>;
}
