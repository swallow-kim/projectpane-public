import { useEffect, useId, useRef, useState } from 'react';
import { locale, t, useLanguage } from '../../shared/i18n';
import { modeChange, modeDigits, modeState, nextBox, stateOfDigits, type Box } from './mode-bits';
import { useServerDialog } from './use-server-dialog';
import type { ServerAction, ServerTransfers } from './use-server-transfers';

const who = () => [t('소유자', 'Owner'), t('그룹', 'Group'), t('그 외', 'Others')];
const what = () => [t('읽기', 'Read'), t('쓰기', 'Write'), t('실행', 'Execute')];
/** For a number, which is about all nine boxes whatever they were. */
const UNKNOWN = modeState([null]);

/** Changes who may read, write and execute items on a server. What the items do not have in common stays as it is until somebody chooses. */
export function ModeDialog({ action: { items, kinds, modes, folders, links }, servers, close }: { readonly action: Extract<ServerAction, { ask: 'mode' }>; readonly servers: ServerTransfers; readonly close: () => void }) {
  useLanguage();
  const [first] = useState(() => modeState(modes));
  const [boxes, setBoxes] = useState<readonly Box[]>(first);
  // What was typed since the last click on a box, as it is.
  const [typed, setTyped] = useState<string | null>(null);
  // Whoever is still typing is not told that digits are missing, only who wants to apply that.
  const [isTold, setTold] = useState(false);
  const [asNumber, setAsNumber] = useState(false);
  const [inside, setInside] = useState(false);
  const id = useId(), dialog = useServerDialog(close, items);
  const start = useRef<HTMLInputElement>(null);
  useEffect(() => start.current?.focus(), []);
  const change = modeChange(asNumber ? UNKNOWN : first, boxes);
  const isWrong = typed !== null && stateOfDigits(typed) === null, tellsWhy = isWrong && (isTold || !/^[0-7]{0,2}$/.test(typed));
  const canChange = !isWrong && change.set + change.clear > 0;
  const click = (place: number) => { setTyped(null); setBoxes(boxes.map((box, index) => index === place ? nextBox(box, asNumber ? false : first[place]!) : box)); };
  const type = (text: string) => {
    const state = stateOfDigits(text);
    setTyped(text); setTold(false);
    if (state) { setBoxes(state); setAsNumber(true); }
  };
  const [name = ''] = items.names, rest = items.names.length - 1;
  return <dialog {...dialog.props} className="operation-dialog mode-dialog" aria-labelledby={`${id}-title`} aria-describedby={`${id}-items`}>
    <h2 id={`${id}-title`}>{t('권한 바꾸기', 'Change permissions')}</h2>
    <form onSubmit={event => { event.preventDefault(); if (canChange) dialog.runJob(left => servers.setMode(items, kinds, change, inside, left)); else setTold(true); }}>
      <p id={`${id}-items`} className="operation-path">{rest ? t('{name} 외 {rest}개', '{name} and {rest} more', { name, rest: rest.toLocaleString(locale()) }) : name}</p>
      <table className="mode-dialog__table">
        <thead><tr><td />{what().map(label => <th key={label} scope="col">{label}</th>)}</tr></thead>
        <tbody>{who().map((person, line) => <tr key={person}><th scope="row">{person}</th>{what().map((label, column) => {
          const place = line * 3 + column, box = boxes[place];
          return <td key={label}><input type="checkbox" aria-label={`${person} ${label}`} checked={box === true} onChange={() => click(place)}
            ref={element => { if (place === 0) start.current = element; if (element) element.indeterminate = box === 'mixed'; }} /></td>;
        })}</tr>)}</tbody>
      </table>
      <label className="mode-dialog__number">{t('숫자로', 'As a number')}<input value={typed ?? modeDigits(boxes)} inputMode="numeric" autoComplete="off" spellCheck={false} aria-invalid={tellsWhy || undefined} aria-describedby={tellsWhy ? `${id}-digits` : undefined} onChange={event => type(event.target.value)} /></label>
      {tellsWhy && <small id={`${id}-digits`} className="mode-dialog__note">{t('0부터 7까지의 숫자 세 자리로 입력하세요. setuid, setgid, sticky는 여기서 바꿀 수 없습니다.', 'Type three digits from 0 to 7. setuid, setgid and sticky cannot be changed here.')}</small>}
      {folders && <label className="mode-dialog__inside"><input type="checkbox" checked={inside} onChange={event => setInside(event.target.checked)} />{t('폴더 안의 모든 항목에도 적용', 'Also apply to everything in the folders')}</label>}
      {inside && <small className="mode-dialog__note">{t('바꾼 칸만 적용하고 나머지는 항목마다 그대로 둡니다. 모두 똑같이 맞추려면 숫자로 입력하세요.', 'Only the boxes you change are applied, and the rest stays as it is at each item. To make all the same, type a number.')}</small>}
      {links && <small className="mode-dialog__note">{t('링크를 고르면 링크가 가리키는 항목의 권한을 바꿉니다.', 'For a link, the permissions of the item it leads to are changed.')}</small>}
      {dialog.alert}
      <div className="operation-dialog__actions">
        <button type="submit" className="primary" aria-disabled={!canChange || dialog.isBusy || undefined}>{t('바꾸기', 'Change')}</button>
        <button type="button" onClick={dialog.leave}>{t('취소', 'Cancel')}</button>
      </div>
    </form>
  </dialog>;
}
