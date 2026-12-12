import { isTauri } from '@tauri-apps/api/core';
import { invoke } from './client-log';
import { z } from 'zod';
import { IpcFault, toFaultCode } from './fault';

/** The most keys one `file_icons` request may carry. */
export const MAX_ICON_KEYS = 64;
const MAX_ICON_SIDE = 256;
const FOLDER_KEY = 'folder';
// The same rule the body applies: a dot and 1-32 of [a-z0-9._-].
const extensionKey = /^\.[a-z0-9._-]{1,32}$/;

/** True for `folder` and for a lower-case `.ext` the body accepts. */
export function isIconKey(key: string): boolean {
  return key === FOLDER_KEY || extensionKey.test(key);
}

const fileIconSchema = z.strictObject({
  key: z.string().refine(isIconKey),
  typeName: z.string().max(260),
  width: z.number().int().min(1).max(MAX_ICON_SIDE),
  height: z.number().int().min(1).max(MAX_ICON_SIDE),
  rgba: z.array(z.number().int().min(0).max(255)).max(MAX_ICON_SIDE * MAX_ICON_SIDE * 4),
}).refine(icon => icon.rgba.length === icon.width * icon.height * 4).readonly();
/** Windows' small icon for a file type as straight-alpha RGBA rows, with its type name. */
export type FileIcon = z.infer<typeof fileIconSchema>;

/**
 * Windows' icon and type name for each key the body accepts. Keys it would
 * reject are left out of the request. A key Windows cannot draw is missing
 * from the reply.
 */
export async function fetchFileIcons(keys: readonly string[]): Promise<readonly FileIcon[]> {
  const asked = [...new Set(keys.filter(isIconKey))];
  if (asked.length > MAX_ICON_KEYS) throw new IpcFault('invalid_request');
  if (asked.length === 0) return [];
  if (!isTauri()) throw new IpcFault('ipc_error');
  let reply: unknown;
  try {
    reply = await invoke<unknown>('file_icons', { keys: asked });
  } catch (error) {
    throw new IpcFault(toFaultCode(error));
  }
  const parsed = z.array(fileIconSchema).max(asked.length).safeParse(reply);
  if (!parsed.success || parsed.data.some(icon => !asked.includes(icon.key))) throw new IpcFault('protocol_error');
  return parsed.data;
}
