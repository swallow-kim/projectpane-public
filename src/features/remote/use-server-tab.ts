import { useEffect, useRef, useState } from 'react';
import { REMOTE_SERVERS } from '../../shared/features';
import { isConnectionFault, toFaultCode, type FaultCode } from '../../shared/fault';
import { t } from '../../shared/i18n';
import { disconnectServer, type ServerRow } from '../../shared/remote-ipc';
import { parseRemotePath } from '../../shared/remote-path';
import { listingStatus } from '../explorer/ListingFeedback';
import type { ListingState } from '../explorer/listing';
import { connect } from './remote-client';
import { onServerChange } from './server-changes';
import { rowOf, useServers } from './server-list';

/** The server of the folder a pane shows. */
export type ServerTab = {
  readonly name: string;
  readonly row: ServerRow | undefined;
  /** Why the folder cannot be read now, or not again. */
  readonly fault: FaultCode | null;
  /** The person can do something about it by connecting. */
  readonly canConnect: boolean;
  /** A login that was asked for here, or that this folder waits for. */
  readonly connecting: boolean;
  /** Logs in, and asks the person what it takes. */
  readonly connect: () => void;
  readonly disconnect: () => void;
};

/**
 * Follows the server of the folder at `path`; `null` for any other place.
 * `state` is what the pane has read of the folder, and `null` until that begins.
 * `reload` is called when the connection is back.
 */
export function useServerTab(path: string, state: ListingState | null, reload: () => void, notStored: () => void): ServerTab | null {
  const name = REMOTE_SERVERS ? parseRemotePath(path)?.server : undefined;
  const known = useServers(name !== undefined);
  const row = rowOf(known, name);
  const [asking, setAsking] = useState<string | null>(null);
  // Only for a login that got nowhere. Otherwise the row says why.
  const [failure, setFailure] = useState<{ readonly name: string; readonly code: FaultCode } | null>(null);
  const told = state?.status === 'error' ? state.error : state?.offline;
  const isCut = told !== undefined && isConnectionFault(told);
  const isUp = row?.state === 'connected';
  const isReading = state === null || state.status === 'loading' || state.refreshing === true;

  // The connection ended after the folder was read, so the list may be old by now.
  const isOld = useRef(false);
  // The folder was read over this connection. That does not help a second time.
  const isRead = useRef(false);
  useEffect(() => {
    if (isReading) isOld.current = false;
    else if (row?.state === 'lost' || row?.fault) isOld.current = true;
    if (!isUp) { isRead.current = false; return; }
    // Also when the person gives up that reading.
    if (isReading) { isRead.current = true; return; }
    if (isRead.current || !(isCut || isOld.current)) return;
    isOld.current = false; isRead.current = true;
    reload();
  }, [name, isUp, isReading, isCut, row?.state, row?.fault]);
  useEffect(() => { if (isUp) setFailure(null); }, [name, isUp]);
  useEffect(() => onServerChange(changed => setFailure(failure => failure?.name === changed ? null : failure)), []);

  if (name === undefined) return null;
  const isMissing = known.list !== null && known.list.fault === null && !row;
  const down = row && !isUp ? row.fault : null;
  const why = down ?? (isCut ? told : failure?.name === name ? failure.code : null);
  return {
    name, row, canConnect: !isMissing,
    // The person closed the question or did not answer it.
    fault: isMissing ? 'not_found' : isUp && isReading ? null : why === 'cancelled' ? 'login_needed' : why,
    connecting: asking === name || (isCut && row?.state === 'connecting'),
    connect: () => {
      setAsking(name); setFailure(null);
      connect(name, 'ask').then(note => { if (note.notStored) notStored(); }, (error: unknown) => setFailure({ name, code: toFaultCode(error) }))
        .finally(() => setAsking(current => current === name ? null : current));
    },
    disconnect: () => { void disconnectServer(name).catch(() => { /* The row says whether it is connected. */ }); },
  };
}

/** What the bottom row of a pane says about a folder on a server. */
export function serverStatus({ name, row }: ServerTab, state: ListingState): string {
  if (row?.state === 'connecting') return t('{server}에 연결하는 중…', 'Connecting to {server}…', { server: name });
  const isCut = state.status === 'error' && isConnectionFault(state.error);
  const isRead = state.status === 'complete' && !state.refreshing && !state.viewPending;
  if (!isCut && !isRead) return listingStatus(state);
  if (row?.state === 'connected') return t('{server} 연결됨', '{server} connected', { server: name });
  return row?.state === 'lost' ? t('{server} 연결 끊김', '{server} connection lost', { server: name }) : t('{server} 연결 안 됨', '{server} not connected', { server: name });
}
