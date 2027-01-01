import { locale, t, useLanguage } from '../../shared/i18n';
import { useEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent, type ReactNode, type RefObject } from 'react';
import { faultMessage } from '../../shared/fault';
import { pathBelow } from '../../shared/folder-path';
import { isRemotePath, parseRemotePath } from '../../shared/remote-path';
import { MAX_SEARCH_QUERY_UNITS, MAX_SEARCH_RESULTS, MAX_SEARCH_VISITED, type SearchItem, type SearchTransport } from '../../shared/search-contracts';
import { searchTransport } from '../../shared/search-ipc';
import { EntryIcon } from '../explorer/EntryIcon';
import { ROW_HEIGHT } from '../explorer/fixed-list';
import { entryIdForName } from '../explorer/navigation';
import { useFixedList } from '../explorer/use-fixed-list';
import { rowOf, useKnownServers } from '../remote/server-list';
import { useConnect } from '../remote/use-connect';
import { waitingFor, type Waiting } from '../remote/waiting';
import { DEFAULT_SEARCH_EXCLUDES, matchRanges, NameSearch, type NameSearchState, type SearchRoot } from './name-search';
import type { PaletteAction } from './palette';

/** The name with the matched parts heavier: weight carries the emphasis, not color. */
function MatchedName({ name, query }: { readonly name: string; readonly query: string }) {
  const parts: ReactNode[] = [];
  let from = 0;
  for (const [start, end] of matchRanges(name, query)) {
    if (start > from) parts.push(name.slice(from, start));
    parts.push(<mark key={start}>{name.slice(start, end)}</mark>);
    from = end;
  }
  if (from < name.length) parts.push(name.slice(from));
  return <>{parts}</>;
}

/** The folder of a match, relative to the search root; '' for the root itself. Between the two names stands one separator. */
const folderOf = (item: SearchItem) => item.path.slice(0, Math.max(0, item.path.length - item.name.length - 1));

/** What choosing a match does: its folder opens with the match selected; `open` opens a matched folder itself. */
export function findAction(root: string, item: SearchItem, open: boolean): PaletteAction {
  if (open && item.kind === 'folder') return { kind: 'folder', path: pathBelow(root, item.path) };
  const path = pathBelow(root, folderOf(item));
  // Two entries on a server can be shown with the same name.
  return { kind: 'reveal', path, entryId: isRemotePath(root) ? item.entryId ?? null : entryIdForName(item.name, path) };
}

function statusText(state: NameSearchState, waiting: Waiting | null): string {
  const number = (value: number) => value.toLocaleString(locale());
  const found = t('{count}개 찾음', '{count} found', { count: number(state.items.length) });
  const skipped = state.skippedDirectories > 0
    ? ' · ' + t('읽지 못한 폴더 {count}개', state.skippedDirectories === 1 ? '{count} folder could not be read' : '{count} folders could not be read', { count: number(state.skippedDirectories) }) : '';
  switch (state.phase) {
    case 'idle': return t("파일이나 폴더 이름의 일부를 입력하세요. * 와 ? 를 쓸 수 있습니다.", "Type part of a file or folder name. * and ? are wildcards.");
    case 'short': return t("두 글자 이상 입력하세요. * 또는 ? 가 있으면 한 글자도 됩니다.", "Type at least 2 characters, or 1 with * or ?.");
    case 'pending': return t("찾는 중…", "Searching…");
    case 'running': return t('찾는 중… {visited}개 확인', 'Searching… {visited} checked', { visited: number(state.visited) }) + ' · ' + found + skipped;
    case 'capped': return found + ' · ' + (state.capReason === 'result_limit'
      ? t('결과가 {limit}개에 이르러 검색을 일찍 멈췄습니다. 결과는 일부입니다.', 'The search stopped early at {limit} results. The results are partial.', { limit: number(MAX_SEARCH_RESULTS) })
      : t('항목 {limit}개를 확인한 뒤 검색을 일찍 멈췄습니다. 결과는 일부입니다.', 'The search stopped early after checking {limit} items. The results are partial.', { limit: number(MAX_SEARCH_VISITED) })) + skipped;
    case 'cancelled': return t("검색을 취소했습니다.", "The search was cancelled.") + (state.items.length ? ' · ' + found : '');
    case 'error': return (!waiting ? faultMessage(state.fault ?? 'ipc_error') : waiting.connecting ? t('{server}에 연결하는 중…', 'Connecting to {server}…', { server: waiting.server }) : waiting.reason)
      + (state.items.length ? ' · ' + found : '');
    default: return found + skipped;
  }
}

/**
 * The palette's "Find files" mode: searches names under the open project's
 * folder, or under the folder on a server that is shown. The search belongs to
 * this component: leaving the mode or closing the palette cancels it.
 */
export function FindFiles({ id, place, query, changeQuery, input, keys, close, notStored, api = searchTransport }: {
  /** The palette's id; the results and their rows derive theirs from it. */
  readonly id: string;
  /** It stays the same as long as this is shown; null when no project is open and no folder on a server is shown. */
  readonly place: SearchRoot | null;
  readonly query: string;
  readonly changeQuery: (query: string) => void;
  readonly input: RefObject<HTMLInputElement | null>;
  /** Receives the search field's key handler; the palette calls it after its own input-method checks. */
  readonly keys: RefObject<((event: KeyboardEvent<HTMLElement>) => void) | null>;
  readonly close: (action?: PaletteAction) => void;
  /** Windows did not keep the password of a server that was connected from here. */
  readonly notStored: () => void;
  readonly api?: SearchTransport;
}) {
  useLanguage();
  const root = place?.path ?? null, isProject = place?.isProject ?? true;
  const [store] = useState(() => {
    const listeners = new Set<() => void>();
    // Without a project nothing is ever searched; the root is not used then.
    const search = new NameSearch(api, root ?? '', () => { for (const listener of listeners) listener(); });
    return { search, subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; }, snapshot: () => search.state };
  });
  const state = useSyncExternalStore(store.subscribe, store.snapshot);
  useEffect(() => { if (root !== null) store.search.setQuery(query); }, [store, root, query]);
  useEffect(() => () => store.search.dispose(), [store]);
  const known = useKnownServers(), login = useConnect(() => store.search.retry(true), notStored);
  const waiting = root !== null && state.fault ? waitingFor(root, state.fault, known, login.isAsking) : null;
  // It can also be something else that connects the server.
  const isUp = rowOf(known, parseRemotePath(root ?? '')?.server)?.state === 'connected';
  useEffect(() => { if (isUp) store.search.retry(false); }, [store, isUp]);
  const scroller = useRef<HTMLDivElement>(null);
  const { items } = state;
  const list = useFixedList(items.length, scroller);
  const [index, setIndex] = useState(0);
  // A new search starts at its first match; more matches of the same search keep the place.
  useEffect(() => { setIndex(0); }, [state.query]);
  const active = Math.min(index, Math.max(0, items.length - 1));
  // That row may be scrolled out of those that are drawn.
  const isDrawn = list.rows.some(row => row.index === active);
  const move = (next: number) => {
    const target = Math.max(0, Math.min(items.length - 1, next));
    setIndex(target);
    list.scrollToIndex(target);
  };
  const choose = (item: SearchItem | undefined, open: boolean) => { if (root !== null && item) close(findAction(root, item, open)); };
  const page = Math.max(1, Math.floor((scroller.current?.clientHeight ?? ROW_HEIGHT) / ROW_HEIGHT) - 1);
  const failed = state.phase === 'error' && !waiting?.connecting, warn = state.phase === 'capped' || failed;
  keys.current = event => {
    if (event.altKey || event.metaKey) return;
    if (event.key === 'Enter') { event.preventDefault(); if (!event.repeat && !event.shiftKey) choose(items[active], event.ctrlKey); return; }
    if (event.ctrlKey || event.shiftKey) return;
    const next = event.key === 'ArrowDown' ? active + 1 : event.key === 'ArrowUp' ? active - 1 : event.key === 'PageDown' ? active + page : event.key === 'PageUp' ? active - page
      : event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 : null;
    if (next === null) return;
    event.preventDefault();
    if (items.length) move(next);
  };
  useEffect(() => () => { keys.current = null; }, [keys]);
  return <>
    <input ref={input} role="combobox" aria-label={t("파일 이름 검색", "Search file names")} aria-autocomplete="list" aria-expanded={items.length > 0} aria-controls={`${id}-found`}
      aria-activedescendant={isDrawn ? `${id}-found-${active}` : undefined} aria-describedby={`${id}-find-hint`} autoComplete="off" maxLength={MAX_SEARCH_QUERY_UNITS} value={query} disabled={root === null}
      placeholder={isProject ? t("프로젝트 폴더에서 찾을 파일 이름", "File name to find in the project folder") : t("지금 보는 서버 폴더에서 찾을 파일 이름", "File name to find in the server folder shown")} onChange={event => changeQuery(event.target.value)} />
    {root === null
      ? <p id={`${id}-find-hint`} className="find-unavailable">{t("열린 프로젝트가 없어 파일을 찾을 수 없습니다. 프로젝트를 열면 그 폴더 아래의 파일과 폴더 이름을 찾습니다.", "No project is open, so there is nowhere to search. Open a project to find file and folder names under its folder.")}</p>
      : <p id={`${id}-find-hint`}>{isProject ? t('열린 프로젝트의 폴더 아래에서 이름으로 찾습니다. 제외: {names}', 'Searches names under the open project’s folder. Excluded: {names}', { names: DEFAULT_SEARCH_EXCLUDES.join(', ') })
        : t('{folder} 아래에서 이름으로 찾습니다. 제외: {names}', 'Searches names under {folder}. Excluded: {names}', { folder: root, names: DEFAULT_SEARCH_EXCLUDES.join(', ') })}</p>}
    <div ref={scroller} role="listbox" aria-label={t("찾은 파일", "Files found")} id={`${id}-found`} className="find-results"
      style={{ height: `min(${items.length * ROW_HEIGHT}px, 52vh, 468px)` }}>
      <div style={{ height: list.totalSize, position: 'relative' }}>
        {list.rows.map(row => {
          const item = items[row.index];
          if (!item) return null;
          const folder = folderOf(item);
          return <div role="option" id={`${id}-found-${row.index}`} key={item.id} className="find-row" aria-selected={row.index === active} aria-posinset={row.index + 1} aria-setsize={items.length}
            title={item.path} style={{ height: row.size, transform: `translateY(${row.start}px)` }}
            onMouseDown={event => event.preventDefault()} onClick={event => choose(item, event.ctrlKey)}>
            <span className="find-name"><EntryIcon kind={item.kind} name={item.name} /><MatchedName name={item.name} query={state.query} /></span>
            <span className="find-folder">{folder || (isProject ? t("프로젝트 폴더", "Project folder") : t("서버 폴더", "Server folder"))}</span>
          </div>;
        })}
      </div>
    </div>
    <div className="palette-footer"><span role={failed ? 'alert' : 'status'} className="find-status" data-level={warn ? 'warn' : undefined}>{root === null ? '' : statusText(state, waiting)}</span>
      {waiting?.canConnect && !waiting.connecting && <button onClick={() => { input.current?.focus(); login.connect(waiting.server); }}>{waiting.connected ? t("다시 시도", "Retry") : t("연결", "Connect")}</button>}
      <button onClick={() => close()}>{t("닫기", "Close")}</button></div>
  </>;
}
