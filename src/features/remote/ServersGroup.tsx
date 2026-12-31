import { useEffect, useRef, useState } from 'react';
import { REMOTE_SERVERS } from '../../shared/features';
import { serverFaultMessage, toFaultCode, type FaultCode } from '../../shared/fault';
import { t } from '../../shared/i18n';
import { AddIcon, ServerIcon } from '../../shared/icons';
import { disconnectServer, serverStartFolder, type ServerRow } from '../../shared/remote-ipc';
import { FileContextMenu, type FileMenuAction } from '../explorer/FileContextMenu';
import { placeId } from '../places/places';
import { connect } from './remote-client';
import { Banner } from './RemoteBanner';
import { RemoteFault } from './RemoteFault';
import { RemoveServerDialog } from './RemoveServerDialog';
import { ServerDialog } from './ServerDialog';
import { rowOf, useKnownServers } from './server-list';

const ADD = 'server:add';
const serverId = (name: string) => placeId(`sftp://${name}/`);
/** A line in the list of "This PC". */
export type PlaceItem = { readonly id: string; readonly open: () => void; readonly menu?: (x: number, y: number) => void };

/**
 * The servers in "This PC": lines of its list, and what opens over it. `open`
 * goes to a folder, `focus` to a line and `notStored` says that Windows did not
 * keep the password.
 */
export function useServersGroup({ open, focus, notStored, returnFocus }: {
  readonly open: (path: string) => void;
  readonly focus: (id: string) => void;
  readonly notStored: () => void;
  readonly returnFocus: () => void;
}) {
  const known = useKnownServers();
  // With `isIn` the server was connected, but not opened.
  const [failure, setFailure] = useState<{ readonly name: string; readonly code: FaultCode; readonly isIn: boolean } | null>(null);
  const [menu, setMenu] = useState<{ readonly name: string; readonly x: number; readonly y: number } | null>(null);
  const [dialog, setDialog] = useState<{ readonly kind: 'add' } | { readonly kind: 'details' | 'remove'; readonly row: ServerRow } | null>(null);
  // Only the server that was opened last is gone to, and not once the tab shows something else.
  const opening = useRef(0);
  useEffect(() => () => { opening.current += 1; }, []);

  const openServer = async (name: string) => {
    const turn = ++opening.current;
    let isIn = false;
    setFailure(null);
    try {
      const note = await connect(name, 'ask');
      isIn = true;
      if (note.notStored) notStored();
      const folder = await serverStartFolder(name);
      if (opening.current === turn) open(folder);
    } catch (error) {
      const code = toFaultCode(error);
      // The person has closed the question, or disconnected it.
      if (opening.current === turn && code !== 'cancelled') setFailure({ name, code, isIn });
    }
  };
  // Another tab has connected it meanwhile, or it was removed.
  const failed = rowOf(known, failure?.name), isOver = failure !== null && known.list !== null && (!failed || (failed.state === 'connected' && !failure.isIn));
  useEffect(() => { if (isOver) setFailure(null); }, [isOver]);
  const rows = REMOTE_SERVERS ? known.list?.servers ?? [] : [];
  const items: readonly PlaceItem[] = REMOTE_SERVERS ? [
    ...rows.map(({ name }) => ({ id: serverId(name), open: () => { void openServer(name); }, menu: (x: number, y: number) => setMenu({ name, x, y }) })),
    { id: ADD, open: () => setDialog({ kind: 'add' }) },
  ] : [];

  const actions = ({ name, saved, state }: ServerRow): readonly FileMenuAction[] => [
    { id: 'open', group: 'open', label: t('열기', 'Open'), run: () => { void openServer(name); } },
    ...state === 'connected' || state === 'connecting' ? [{ id: 'disconnect', group: 'commands', label: state === 'connected' ? t('연결 끊기', 'Disconnect') : t('연결 취소', 'Cancel connecting'),
      run: () => { void disconnectServer(name).catch(() => { /* The line says whether it is connected. */ }); } } as const] : [],
    { id: 'details', group: 'info', label: t('서버 정보…', 'Server details…'), run: () => setDialog({ kind: 'details', row: { name, saved, state, fault: null, savedLogin: rowOf(known, name)?.savedLogin ?? false } }) },
    ...saved ? [{ id: 'remove', group: 'info', label: t('목록에서 제거…', 'Remove from list…'), run: () => { const row = rowOf(known, name); if (row) setDialog({ kind: 'remove', row }); } } as const] : [],
  ];
  const chosen = rowOf(known, menu?.name);
  return {
    items, rows, known,
    overlays: <>
      {failure && !isOver && <Banner onLeaveFocused={returnFocus}><div><strong>{failure.name}</strong><RemoteFault code={failure.code} /></div>
        <button type="button" onClick={() => { void openServer(failure.name); returnFocus(); }}>{failed?.state === 'connected' ? t('다시 시도', 'Retry') : t('연결', 'Connect')}</button></Banner>}
      {menu && chosen && <FileContextMenu x={menu.x} y={menu.y} label={t('{name} 서버 메뉴', '{name} server menu', { name: menu.name })} actions={actions(chosen)} close={() => { setMenu(null); returnFocus(); }} />}
      {dialog?.kind === 'add' && <ServerDialog added={name => focus(serverId(name))} close={() => setDialog(null)} />}
      {dialog?.kind === 'details' && <ServerDialog row={dialog.row} close={() => setDialog(null)} />}
      {dialog?.kind === 'remove' && <RemoveServerDialog name={dialog.row.name} close={() => setDialog(null)} />}
    </>,
  };
}

const addressOf = ({ saved }: ServerRow) => saved ? `${saved.user}@${saved.host}${saved.port === 22 ? '' : `:${saved.port}`}` : t('SSH 설정 파일', 'SSH config file');
const stateOf = ({ state }: ServerRow) => state === 'connected' ? t('연결됨', 'Connected') : state === 'connecting' ? t('연결하는 중…', 'Connecting…') : state === 'lost' ? t('연결 끊김', 'Connection lost') : '';

/** The lines of `useServersGroup`. The first of them has the number `first` in the list. */
export function ServersGroup({ group, first, focusedIndex, pane, choose }: {
  readonly group: ReturnType<typeof useServersGroup>;
  readonly first: number;
  readonly focusedIndex: number;
  readonly pane: number;
  readonly choose: (index: number) => void;
}) {
  const line = (index: number) => ({ role: 'option', id: `place-${pane}-${index}`, className: 'place-row', 'aria-selected': index === focusedIndex, 'data-focused': index === focusedIndex,
    onClick: () => choose(index) });
  const { rows, items, known } = group;
  const label = t('SSH 서버', 'SSH servers'), add = rows.length;
  return <div role="group" aria-label={label}>
    <div className="places-group" aria-hidden="true">{label}</div>
    {known.list?.fault && <p className="places-note" role="status">{serverFaultMessage(known.list.fault)}</p>}
    {known.failed && <p className="places-note" role="status">{t('서버 목록을 읽지 못했습니다. F5로 다시 시도하세요.', 'The list of servers could not be read. Press F5 to try again.')}</p>}
    {rows.map((row, index) => <div key={row.name} {...line(first + index)} data-place={`sftp://${row.name}/`} title={`${row.name} · ${addressOf(row)}`}
      onDoubleClick={items[index]!.open} onContextMenu={event => { event.preventDefault(); choose(first + index); items[index]!.menu!(event.clientX, event.clientY); }}>
      <span className="file-name"><ServerIcon className="entry-icon" /><span className="file-name__text">{row.name}</span></span>
      <span className="kind">{addressOf(row)}</span>
      <span className="place-state">{stateOf(row)}</span>
    </div>)}
    <div {...line(first + add)} onClick={() => { choose(first + add); items[add]!.open(); }}>
      <span className="file-name"><AddIcon className="entry-icon" /><span className="file-name__text">{t('서버 추가…', 'Add a server…')}</span></span>
    </div>
  </div>;
}
