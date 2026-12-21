import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { t, useLanguage } from '../../shared/i18n';
import { DriveIcon, DiscIcon, NetworkIcon, WslIcon } from '../../shared/icons';
import type { ListPosition, PositionUpdate } from '../explorer/navigation';
import { groupLabel, isDrive, kindLabel, listPlaces, placeDetails, placeGroup, placeId, placeTitle, spaceText, type Place, type PlaceDetails, type PlaceGroup } from './places';

function PlaceIcon({ kind }: { readonly kind: Place['kind'] }) {
  const Icon = kind === 'wsl' ? WslIcon : kind === 'optical' ? DiscIcon : kind === 'network_drive' || kind === 'network_location' ? NetworkIcon : DriveIcon;
  return <Icon className="entry-icon" size={16} />;
}

/**
 * What a tab shows at "This PC": drives, network locations and WSL
 * distributions. A place opens like a folder; nothing here can be copied,
 * moved or deleted. Names and free space of drives arrive after the list, one
 * drive at a time, so a drive that does not answer delays nothing.
 */
export function PlacesList({ pane, visible, position, onPosition, open, onBack, onLeaveFocused, onCount, refresh, composing }: {
  readonly pane: number;
  readonly visible: boolean;
  readonly position: ListPosition;
  readonly onPosition: (update: PositionUpdate) => void;
  readonly open: (path: string) => void;
  readonly onBack: () => void;
  /** The list is going away while it has the keyboard. */
  readonly onLeaveFocused?: () => void;
  readonly onCount?: (count: number) => void;
  /** Changes when the user asks for the list again (F5 or the refresh button). */
  readonly refresh: number;
  readonly composing: () => boolean;
}) {
  useLanguage();
  const [places, setPlaces] = useState<readonly Place[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [details, setDetails] = useState<ReadonlyMap<string, PlaceDetails | null>>(new Map());
  const list = useRef<HTMLDivElement>(null);
  const run = useRef(0);
  const load = () => {
    const token = ++run.current;
    void listPlaces().then(found => {
      if (token !== run.current) return;
      setPlaces(found); setFailed(false);
      for (const place of found.filter(isDrive)) void placeDetails(place.path).then(value => {
        // A drive that gives nothing this time keeps the name and space it gave before.
        if (token === run.current && value) setDetails(current => new Map(current).set(place.path, value));
      }, () => { /* The drive is listed without its name and space. */ });
    }, () => { if (token === run.current) setFailed(true); });
  };
  useEffect(() => {
    if (!visible) return;
    load();
    // A drive plugged in or a share added while another window was in front.
    const again = () => load();
    window.addEventListener('focus', again);
    return () => { run.current += 1; window.removeEventListener('focus', again); };
  }, [visible, refresh]);
  const count = places?.length ?? 0;
  useEffect(() => { onCount?.(count); }, [count, onCount]);
  const leaveFocused = useRef(onLeaveFocused);
  leaveFocused.current = onLeaveFocused;
  useLayoutEffect(() => () => { if (list.current && document.activeElement === list.current) leaveFocused.current?.(); }, []);

  const shown = places ?? [];
  const focusedIndex = Math.max(0, shown.findIndex(place => placeId(place.path) === position.focusedId));
  const focus = (index: number) => {
    const place = shown[index];
    if (place) onPosition(current => ({ ...current, selected: new Set(), focusedId: placeId(place.path), focusedIndex: index, anchorId: null }));
  };
  useLayoutEffect(() => {
    list.current?.querySelector('[data-focused="true"]')?.scrollIntoView({ block: 'nearest' });
  }, [focusedIndex, count]);
  const groups: PlaceGroup[] = ['drives', 'network', 'wsl'];
  return <div className="places" role="presentation">
    <div className="column-heading places-heading" aria-hidden="true"><span>{t("이름", "Name")}</span><span>{t("종류", "Type")}</span><span>{t("여유 공간", "Free space")}</span></div>
    <div ref={list} className="places-list" role="listbox" tabIndex={0} aria-label={t('패널 {number} 내 PC', 'Pane {number} This PC', { number: pane + 1 })}
      aria-busy={places === null && !failed} aria-activedescendant={shown.length ? `place-${pane}-${focusedIndex}` : undefined}
      onKeyDown={event => {
        if (event.defaultPrevented || composing() || event.nativeEvent.isComposing || event.keyCode === 229) return;
        if (event.ctrlKey || event.altKey || event.metaKey || event.shiftKey) return;
        let next: number | null = null;
        switch (event.key) {
          case 'ArrowDown': next = Math.min(focusedIndex + 1, shown.length - 1); break;
          case 'ArrowUp': next = Math.max(focusedIndex - 1, 0); break;
          case 'Home': next = 0; break;
          case 'End': next = shown.length - 1; break;
          case 'Enter': { const place = shown[focusedIndex]; if (place) { event.preventDefault(); open(place.path); } return; }
          case 'Backspace': event.preventDefault(); onBack(); return;
          default: return;
        }
        event.preventDefault();
        focus(next);
      }}>
      {/* A status, not an alert: the pane stays usable through its address box. */}
      {failed && <p className="places-note" role="status">{t("드라이브 목록을 읽지 못했습니다. F5로 다시 시도하세요.", "The list of drives could not be read. Press F5 to try again.")}</p>}
      {groups.map(group => {
        const members = shown.map((place, index) => ({ place, index })).filter(item => placeGroup(item.place) === group);
        if (!members.length) return null;
        return <div key={group} role="group" aria-label={groupLabel(group)}>
          <div className="places-group" aria-hidden="true">{groupLabel(group)}</div>
          {members.map(({ place, index }) => {
            const info = details.get(place.path), title = placeTitle(place, info);
            const where = place.target ?? (isDrive(place) ? '' : place.path);
            return <div key={place.path} role="option" id={`place-${pane}-${index}`} className="place-row" aria-selected={index === focusedIndex} data-focused={index === focusedIndex}
              data-place={place.path} data-wide={!isDrive(place) || undefined} title={where ? `${title} · ${where}` : title}
              onClick={() => { list.current?.focus({ preventScroll: true }); focus(index); }} onDoubleClick={() => open(place.path)}>
              <span className="file-name"><PlaceIcon kind={place.kind} /><span className="file-name__text">{title}</span></span>
              <span className="kind">{where ? `${kindLabel(place.kind)} · ${where}` : kindLabel(place.kind)}</span>
              {isDrive(place) && <span className="size">{spaceText(info)}</span>}
            </div>;
          })}
        </div>;
      })}
    </div>
  </div>;
}
