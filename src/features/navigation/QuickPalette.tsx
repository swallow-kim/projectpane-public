import { t, useLanguage } from '../../shared/i18n';
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { createPortal } from 'react-dom';
import { REMOTE_SERVERS } from '../../shared/features';
import type { Favorite } from '../favorites/favorites';
import { useServers } from '../remote/server-list';
import { localizePalette, searchPalette, type PaletteAction, type PaletteItem } from './palette';
import { FindFiles } from './FindFiles';
import type { SearchRoot } from './name-search';

/** "Go": projects, tabs, folders and commands of the open workspace. "Find": file names under the project folder, or under the shown folder on a server. */
export type PaletteMode = 'go' | 'find';
const MODES = [['go', 'Ctrl+Shift+P', 'Control+Shift+P'], ['find', 'Ctrl+Shift+F', 'Control+Shift+F']] as const;

export function QuickPalette({ items, mode: openedIn = 'go', findRoot = null, dismiss, run, notStored }: {
  /** What can be chosen, with the favorites on servers. They may come only after the palette has opened. */
  readonly items: (onServers: readonly Favorite[]) => readonly PaletteItem[];
  /** The mode the palette opens in; the switch at its top and both shortcuts change it. */
  readonly mode?: PaletteMode;
  /** Searched by the "Find files" mode; null when there is nowhere to search. */
  readonly findRoot?: SearchRoot | null;
  readonly dismiss: () => void; readonly run: (action: PaletteAction) => void;
  /** Windows did not keep the password of a server that was connected from here. */
  readonly notStored: () => void;
}) {
  useLanguage();
  const dialog = useRef<HTMLDialogElement>(null);
  const opener = useRef(document.activeElement);
  const input = useRef<HTMLInputElement>(null);
  const composition = useRef(false), settling = useRef(false), leaving = useRef(false);
  // The active row is known by its name, as favorites on servers can come in before it. Without a
  // choice it is the one that was drawn first.
  const [query, setQuery] = useState(''), [chosen, setChosen] = useState<string | null>(null), drawn = useRef<string | null>(null);
  const [mode, setMode] = useState<PaletteMode>(openedIn);
  // Each mode keeps its own text, so switching back finds it as it was left.
  const [findQuery, setFindQuery] = useState('');
  const findKeys = useRef<((event: KeyboardEvent<HTMLElement>) => void) | null>(null);
  const modes = useRef<HTMLDivElement>(null);
  const id = useId();
  const onServers = useServers(REMOTE_SERVERS).list?.favorites;
  const all = useMemo(() => items(onServers ?? []), [items, onServers]);
  const results = searchPalette(localizePalette(all), query);
  const active = Math.max(0, results.findIndex(item => item.id === (chosen ?? drawn.current)));
  useEffect(() => { drawn.current = results[active]?.id ?? null; });
  // The search field takes the focus in either mode; where it is disabled, the mode switch does.
  const focusField = () => {
    if (input.current && !input.current.disabled) input.current.focus();
    else modes.current?.querySelector<HTMLElement>('[aria-selected=true]')?.focus();
  };
  const focusedMode = useRef<PaletteMode | null>(null);
  useLayoutEffect(() => {
    if (leaving.current) return;
    if (!dialog.current?.open) dialog.current?.showModal();
    if (focusedMode.current === mode) return;
    focusedMode.current = mode;
    focusField();
  });
  useEffect(() => { document.getElementById(`${id}-${active}`)?.scrollIntoView({ block: 'nearest' }); }, [id, active, query]);
  const close = (action?: PaletteAction) => {
    if (leaving.current) return;
    leaving.current = true; dialog.current?.close(); dismiss();
    requestAnimationFrame(() => {
      if (opener.current instanceof HTMLElement && opener.current.isConnected && !opener.current.closest('[inert]')) opener.current.focus({ preventScroll: true });
      if (action) run(action);
    });
  };
  return createPortal(<dialog ref={dialog} className="operation-dialog quick-palette" aria-labelledby={`${id}-title`}
    onCancel={event => { event.preventDefault(); if (!composition.current && !settling.current) close(); }}
    onCompositionStart={() => { composition.current = true; }} onCompositionEnd={() => { composition.current = false; settling.current = true; }}
    onKeyUp={() => { if (!composition.current) settling.current = false; }}
    onPointerDown={() => { if (!composition.current) settling.current = false; }}
    onKeyDown={event => {
      event.stopPropagation();
      // Candidate navigation and commit belong to the IME, not the palette.
      if (event.defaultPrevented || event.nativeEvent.isComposing || event.keyCode === 229 || composition.current) return;
      if (settling.current) {
        if (['Enter', 'Escape', 'ArrowUp', 'ArrowDown'].includes(event.key)) event.preventDefault();
        return;
      }
      if (event.key === 'Escape') { event.preventDefault(); close(); }
      if (event.ctrlKey && event.shiftKey && !event.altKey && !event.metaKey && (event.key.toLowerCase() === 'p' || event.key.toLowerCase() === 'f')) {
        event.preventDefault();
        if (!event.repeat) setMode(event.key.toLowerCase() === 'p' ? 'go' : 'find');
        return;
      }
      if (mode === 'find') { if (event.target === input.current) findKeys.current?.(event); return; }
      if (event.target === input.current) {
        if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
          event.preventDefault(); setChosen(results[(active + (event.key === 'ArrowDown' ? 1 : results.length - 1)) % results.length]?.id ?? null);
        }
        if (event.key === 'Enter') { event.preventDefault(); if (!event.repeat && results[active] && !results[active].disabled) close(results[active].action); }
      }
    }}>
    <h2 id={`${id}-title`}>{t("빠른 이동과 명령", "Quick navigation and commands")}</h2>
    {/* The two modes. One is always chosen; the arrow keys and both shortcuts move between them. */}
    <div ref={modes} className="palette-modes" role="tablist" aria-label={t("찾을 대상", "What to find")}
      onKeyDown={event => {
        if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
        event.preventDefault();
        const to = mode === 'go' ? 'find' : 'go';
        focusedMode.current = to;
        setMode(to);
        // A shortcut can have gone to the other mode's field by then.
        requestAnimationFrame(() => { if (focusedMode.current === to) modes.current?.querySelector<HTMLElement>('[aria-selected=true]')?.focus(); });
      }}>
      {MODES.map(([value, keys, aria]) => <button type="button" role="tab" key={value} id={`${id}-mode-${value}`} aria-selected={mode === value} aria-controls={`${id}-panel`} aria-keyshortcuts={aria}
        tabIndex={mode === value ? 0 : -1} onClick={() => setMode(value)}>{value === 'go' ? t("이동", "Go to") : t("파일 찾기", "Find files")}<kbd>{keys}</kbd></button>)}
    </div>
    <div className="palette-panel" role="tabpanel" id={`${id}-panel`} aria-labelledby={`${id}-mode-${mode}`}>
    {mode === 'find' ? <FindFiles id={id} place={findRoot} query={findQuery} changeQuery={setFindQuery} input={input} keys={findKeys} close={close} notStored={notStored} /> : <>
    <input ref={input} role="combobox" aria-label={t("빠른 이동 검색", "Search quick navigation")} aria-autocomplete="list" aria-expanded="true" aria-controls={`${id}-results`}
      aria-activedescendant={results.length ? `${id}-${active}` : undefined} autoComplete="off" maxLength={256} value={query}
      placeholder={t("프로젝트, 탭, 즐겨찾기, 최근 폴더, 명령", "Projects, tabs, favorites, recent folders, commands")} onChange={event => { setQuery(event.target.value); setChosen(null); drawn.current = null; }} />
    <p>{t("열린 작업 공간의 정보만 검색합니다. 최근 폴더는 열린 탭의 탐색 이력이며, 디스크를 검색하지 않습니다.", "Searches only the open workspace. Recent folders come from open tabs’ navigation history; this does not search the disk.")}</p>
    <div role="listbox" aria-label={t("빠른 이동 결과", "Quick navigation results")} id={`${id}-results`} className="palette-results">
      {results.map((item, position) => <button type="button" role="option" id={`${id}-${position}`} key={item.id} tabIndex={-1} aria-selected={position === active} aria-disabled={item.disabled || undefined}
        title={`${item.label} · ${item.detail}`} onMouseDown={event => event.preventDefault()} onClick={() => { if (!composition.current && !item.disabled) close(item.action); }}>
        <span className="palette-group">{item.group}</span><strong>{item.label}</strong><span className="palette-detail">{item.detail}</span>
      </button>)}
    </div>
    <div className="palette-footer"><span role="status">{results.length ? t('{count}개 표시 · 최대 100개', '{count} shown · Up to 100', { count: results.length }) : t("일치하는 항목이 없습니다.", "No matching items.")}</span><button onClick={() => close()}>{t("닫기", "Close")}</button></div>
    </>}
    </div>
  </dialog>, document.body);
}
