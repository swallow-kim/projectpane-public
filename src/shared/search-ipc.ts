import { invoke } from '@tauri-apps/api/core';
import { IpcFault, toFaultCode } from './fault';
import { parseNameSearchRequest, parseSearchIdentity, parseSearchOffset, parseSearchReply, type SearchTransport } from './search-contracts';

async function request(command: 'start_name_search' | 'read_name_search' | 'cancel_name_search', payload: Readonly<Record<string, unknown>>): Promise<unknown> {
  try { return await invoke<unknown>(command, { request: payload }); }
  catch (error) { throw new IpcFault(toFaultCode(error)); }
}

export const searchTransport: SearchTransport = {
  async start(identity, root, query, exclude) {
    const checked = parseNameSearchRequest(identity, root, query, exclude);
    return parseSearchReply(await request('start_name_search', checked), checked.identity, 0);
  },
  async read(identity, offset) {
    const expected = parseSearchIdentity(identity), from = parseSearchOffset(offset);
    return parseSearchReply(await request('read_name_search', { identity: expected, offset: from }), expected, from);
  },
  async cancel(identity) {
    const result = await request('cancel_name_search', { identity: parseSearchIdentity(identity) });
    if (result !== null && result !== undefined) throw new IpcFault('protocol_error');
  },
};
