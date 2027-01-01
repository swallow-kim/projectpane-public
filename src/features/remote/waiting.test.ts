import { expect, it, vi } from 'vitest';
import type { ServerRow } from '../../shared/remote-ipc';
import { serverFaultMessage, serverFileFaultMessage } from '../../shared/fault';
import type { KnownServers } from './server-list';
import { waitingFor } from './waiting';

vi.mock('../../shared/features', () => ({ REMOTE_SERVERS: true }));

const known = (state?: ServerRow['state'], failed = false): KnownServers => ({ failed, list: { fault: failed ? 'io_error' : null, favorites: [],
  servers: state ? [{ name: 'web', state } as ServerRow] : [] } as unknown as KnownServers['list'] });
const nobody = () => false;

it('says why a folder on a server cannot be read, and whether a login would help', () => {
  expect(waitingFor('sftp://web/srv', 'login_needed', known('idle' as ServerRow['state']), nobody))
    .toEqual({ server: 'web', reason: serverFaultMessage('login_needed'), canConnect: true, connecting: false, connected: false });
  // A fault of the folder itself is no matter of the connection.
  expect(waitingFor('sftp://web/srv', 'access_denied', known('connected'), nobody))
    .toEqual({ server: 'web', reason: serverFileFaultMessage('access_denied'), canConnect: false, connecting: false, connected: true });
  expect(waitingFor('sftp://web/srv', 'timeout', known('connected'), nobody)).toMatchObject({ canConnect: true, connected: true });
  expect(waitingFor('C:\\Work', 'timeout', known('connected'), nobody)).toBeNull();
});

it('takes a question that the person has closed for a login that is still needed', () => {
  expect(waitingFor('sftp://web/srv', 'cancelled', known('lost'), nobody)).toMatchObject({ reason: serverFaultMessage('login_needed'), canConnect: true });
});

it('knows a login that is under way, from here or from elsewhere', () => {
  expect(waitingFor('sftp://web/srv', 'login_needed', known('lost'), name => name === 'web')).toMatchObject({ connecting: true });
  expect(waitingFor('sftp://web/srv', 'login_needed', known('connecting'), nobody)).toMatchObject({ connecting: true });
  // A login does not change who may read the folder.
  expect(waitingFor('sftp://web/srv', 'access_denied', known('connecting'), nobody)).toMatchObject({ connecting: false });
});

it('has no login for a server that is not in the list, but only when the list is known', () => {
  expect(waitingFor('sftp://old/srv', 'not_found', known('connected'), nobody)).toMatchObject({ reason: serverFaultMessage('not_found'), canConnect: false });
  expect(waitingFor('sftp://old/srv', 'login_needed', known('connected'), nobody)).toMatchObject({ reason: serverFaultMessage('not_found'), canConnect: false });
  expect(waitingFor('sftp://old/srv', 'login_needed', known(undefined, true), nobody)).toMatchObject({ reason: serverFaultMessage('login_needed'), canConnect: true });
  expect(waitingFor('sftp://old/srv', 'login_needed', { list: null, failed: false }, nobody)).toMatchObject({ canConnect: true });
});
