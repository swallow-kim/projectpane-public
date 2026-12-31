import { isTauri } from '@tauri-apps/api/core';
import { invoke } from './client-log';
import { MAX_ITEMS_AT_ONCE, MAX_MENU_PROGRAMS, launchVerbSchema, parseActivation, parseFindPrefix, parseFound, parseIdentity, parseLocated, parseInstalledPrograms, parseOffset, parsePath, parseProgramItems, parseReply, parseStaticVerbs, parseSyncReply, parseVerbId, type ChosenExtensionItem, type FolderProgram, type Identity, type ItemProgram, type InstalledPrograms, type ProgramItems, type StaticVerb, type Transport } from './contracts';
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
  async start(identity, path, view = DEFAULT_VIEW, trackChanges = false, again = false) {
    const expected = parseIdentity(identity);
    // Left out unless on, as before change tracking and servers existed.
    const args = { identity: expected, path: parsePath(path), view: parseView(view), ...(trackChanges ? { trackChanges } : {}), ...(again ? { again } : {}) };
    return parseReply(await request('start_listing', args), expected);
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

type MenuCommand = 'list_static_verbs' | 'run_static_verb' | 'open_folder_in' | 'open_items_in' | 'installed_menu_programs' | 'list_extension_items' | 'run_extension_item';
async function verbRequest(command: MenuCommand, args: Readonly<Record<string, unknown>>): Promise<unknown> {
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

/** The installed programs the right-click menu can offer, with the commands registered for every file, folders and the empty space. */
export async function installedMenuPrograms(): Promise<InstalledPrograms> {
  return parseInstalledPrograms(await verbRequest('installed_menu_programs', {}));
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

/** What the extensions of `programs` offer for entries of the listing, or for the folder's empty space without any. */
export async function listExtensionItems(identity: Identity, entryIds: readonly string[], programs: readonly string[]): Promise<readonly ProgramItems[]> {
  if (entryIds.length > MAX_ITEMS_AT_ONCE || !programs.length || programs.length > MAX_MENU_PROGRAMS) throw new IpcFault('invalid_request');
  return parseProgramItems(await verbRequest('list_extension_items', { identity: parseIdentity(identity), entryIds: entryIds.map(parseEntryId), programs }));
}

/** Runs an item `listExtensionItems` returned for the same entries; false when nothing ran. */
export async function runExtensionItem(identity: Identity, entryIds: readonly string[], item: ChosenExtensionItem): Promise<boolean> {
  if (entryIds.length > MAX_ITEMS_AT_ONCE) throw new IpcFault('invalid_request');
  const { program, class: extension, command, label } = item;
  const ran = await verbRequest('run_extension_item', { identity: parseIdentity(identity), entryIds: entryIds.map(parseEntryId), program, class: extension, command, label });
  if (typeof ran !== 'boolean') throw new IpcFault('protocol_error');
  return ran;
}
