import { isConnectionFault, serverFaultMessage, serverFileFaultMessage, type FaultCode } from '../../shared/fault';
import { parseRemotePath } from '../../shared/remote-path';
import { rowOf, type KnownServers } from './server-list';

/** What can be said about a folder on a server that could not be read, and whether the person can do something about it by connecting. */
export type Waiting = {
  readonly server: string;
  readonly reason: string;
  readonly canConnect: boolean;
  /** A login that the person was asked for here, or one that is under way for something else. */
  readonly connecting: boolean;
  readonly connected: boolean;
};

/** `null` for a folder on this PC. */
export function waitingFor(path: string, told: FaultCode, known: KnownServers, isAsking: (server: string) => boolean): Waiting | null {
  const server = parseRemotePath(path)?.server;
  if (server === undefined) return null;
  // The person closed the question or did not answer it.
  const code = told === 'cancelled' ? 'login_needed' : told;
  const row = rowOf(known, server), isCut = isConnectionFault(code), isMissing = known.list !== null && known.list.fault === null && !row;
  return { server, canConnect: isCut && !isMissing, connecting: isCut && (isAsking(server) || row?.state === 'connecting'), connected: row?.state === 'connected',
    reason: isMissing ? serverFaultMessage('not_found') : isCut ? serverFaultMessage(code) : serverFileFaultMessage(code) };
}
