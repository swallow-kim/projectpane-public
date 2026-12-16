import { invoke } from './client-log';
import { IpcFault, toFaultCode } from './fault';
import { parseReadTreeFolder, parseTreeFolders, parseTreeIdentity, type TreeIdentity, type TreeTransport } from './tree-contracts';

async function request(command: 'read_tree_folder' | 'cancel_tree_read' | 'close_tree', payload: Readonly<Record<string, unknown>>): Promise<unknown> {
  try { return await invoke<unknown>(command, payload); }
  catch (error) { throw new IpcFault(toFaultCode(error)); }
}
async function end(command: 'cancel_tree_read' | 'close_tree', identity: TreeIdentity): Promise<void> {
  const result = await request(command, { identity: parseTreeIdentity(identity) });
  if (result !== null && result !== undefined) throw new IpcFault('protocol_error');
}

export const treeTransport: TreeTransport = {
  async read(identity, path) {
    const checked = parseReadTreeFolder(identity, path);
    return parseTreeFolders(await request('read_tree_folder', { request: checked }), checked.identity);
  },
  cancel: identity => end('cancel_tree_read', identity),
  close: identity => end('close_tree', identity),
};
