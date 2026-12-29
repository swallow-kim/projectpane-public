import { isTauri } from '@tauri-apps/api/core';
import { invoke } from './client-log';
import { MAX_ITEMS_AT_ONCE, launchVerbSchema, parseActivation, parseFindPrefix, parseFound, parseIdentity, parseLocated, parseOffset, parsePath, parseReply, parseStaticVerbs, parseSyncReply, parseVerbId, type FolderProgram, type Identity, type ItemProgram, type StaticVerb, type Transport } from './contracts';
import { IpcFault, toFaultCode } from './fault';
import { beginIpcObservation, type IpcCommand } from './ipc-observation';
import { DEFAULT_VIEW, parseEntryId, parseView } from './listing-view';

export const desktop = isTauri();
// Finding by name is a typing aid, not one of the observed listing commands.
async function request(command: IpcCommand | 'find_entry', args: Readonly<Record<string, unknown>> & { readonly identity: Identity }): Promise<unknown> {
  const complete = command === 'find_entry' ? undefined : beginIpcObservation(command, args.identity);
  try {
    const result = await invoke<unknown>(command, args);
    complete?.('success');
    return result;
  } catch (error) {
    complete?.('failure');
    throw new IpcFault(toFaultCode(error));
  }
}

export const transport: Transport = {
  async start(identity, path, view = DEFAULT_VIEW, trackChanges = false) {
    const expected = parseIdentity(identity);
    // Left out unless on, as before change tracking existed.
    const args = { identity: expected, path: parsePath(path), view: parseView(view) };
    return parseReply(await request('start_listing', trackChanges ? { ...args, trackChanges: true } : args), expected);
  },
  async sync(identity) {
    const expected = parseIdentity(identity);
    return parseSyncReply(await request('sync_listing', { identity: expected }), expected);
  },
  async read(identity, offset) {
    const expected = parseIdentity(identity);
    return parseReply(await request('read_listing', { identity: expected, offset: parseOffset(offset) }), expected);
  },
  async cancel(identity) {
    const result = await request('cancel_listing', { identity: parseIdentity(identity) });
    if (result !== null && result !== undefined) throw new IpcFault('protocol_error');
  },
  async setView(identity, view) {
    const expected = parseIdentity(identity);
    return parseReply(await request('set_listing_view', { identity: expected, view: parseView(view) }), expected);
  },
  async locate(identity, entryId) {
    const expected = parseIdentity(identity);
    return parseLocated(await request('locate_entry', { identity: expected, entryId: parseEntryId(entryId) }), expected);
  },
  async find(identity, prefix, after) {
    const expected = parseIdentity(identity);
    return parseFound(await request('find_entry', { identity: expected, prefix: parseFindPrefix(prefix), after: parseOffset(after) }), expected);
  },
  async activate(identity, entryId, verb = 'default') {
    const expected = parseIdentity(identity);
    if (!launchVerbSchema.safeParse(verb).success) throw new IpcFault('invalid_request');
    // The default verb is left out, as before "Open with" existed.
    const args = verb === 'default' ? { identity: expected, entryId: parseEntryId(entryId) } : { identity: expected, entryId: parseEntryId(entryId), verb };
    return parseActivation(await request('activate_entry', args), expected);
  },
};

async function verbRequest(command: 'list_static_verbs' | 'run_static_verb' | 'open_folder_in' | 'open_items_in' | 'powershell7_installed', args: Readonly<Record<string, unknown>>): Promise<unknown> {
  try {
    return await invoke<unknown>(command, args);
  } catch (error) {
    throw new IpcFault(toFaultCode(error));
  }
}

/** The commands Windows registers for an entry, or for the folder's empty space when `entryId` is null. */
export async function listStaticVerbs(identity: Identity, entryId: string | null): Promise<readonly StaticVerb[]> {
  return parseStaticVerbs(await verbRequest('list_static_verbs', { identity: parseIdentity(identity), entryId: entryId === null ? null : parseEntryId(entryId) }));
}

/** Runs a command `listStaticVerbs` returned for the same entry or empty space. */
export async function runStaticVerb(identity: Identity, entryId: string | null, verbId: string): Promise<void> {
  const result = await verbRequest('run_static_verb', { identity: parseIdentity(identity), entryId: entryId === null ? null : parseEntryId(entryId), verbId: parseVerbId(verbId) });
  if (result !== null && result !== undefined) throw new IpcFault('protocol_error');
}

/** Whether PowerShell 7 is installed for the empty-space menu to offer. */
export async function powershell7Installed(): Promise<boolean> {
  const result = await verbRequest('powershell7_installed', {});
  if (typeof result !== 'boolean') throw new IpcFault('protocol_error');
  return result;
}

/** Opens the folder the listing of `identity` shows in `program`. */
export async function openFolderIn(identity: Identity, program: FolderProgram): Promise<void> {
  const result = await verbRequest('open_folder_in', { identity: parseIdentity(identity), program });
  if (result !== null && result !== undefined) throw new IpcFault('protocol_error');
}

/** Opens entries of the listing of `identity` in `program`, all in one go. */
export async function openItemsIn(identity: Identity, entryIds: readonly string[], program: ItemProgram): Promise<void> {
  if (!entryIds.length || entryIds.length > MAX_ITEMS_AT_ONCE) throw new IpcFault('invalid_request');
  const result = await verbRequest('open_items_in', { identity: parseIdentity(identity), entryIds: entryIds.map(parseEntryId), program });
  if (result !== null && result !== undefined) throw new IpcFault('protocol_error');
}
