import { z } from 'zod';
import { invoke } from './client-log';
import { IpcFault, nativeFaultCodes, toFaultCode } from './fault';

// The commands for servers over SSH. After each change of a server, its
// connection or a question the core sends REMOTE_EVENT.

const authSchema = z.discriminatedUnion('kind', [
  // Whatever ssh.exe tries by itself: the agent and the keys in ~/.ssh.
  z.strictObject({ kind: z.literal('auto') }),
  z.strictObject({ kind: z.literal('password') }),
  z.strictObject({ kind: z.literal('key_file'), path: z.string() }),
]);
const savedServerSchema = z.strictObject({
  name: z.string(), host: z.string(), port: z.number().int().min(1).max(65_535), user: z.string(),
  /** Empty for the folder the server starts in. */
  startPath: z.string(), auth: authSchema,
});
const faultSchema = z.enum(nativeFaultCodes).nullable();
const rowSchema = z.strictObject({
  name: z.string(),
  /** `null` for a host of the ssh config. */
  saved: savedServerSchema.nullable(),
  state: z.enum(['idle', 'connecting', 'connected', 'lost']),
  /** Why the last login did not work. */
  fault: faultSchema,
  /** Windows keeps a password for it. */
  savedLogin: z.boolean(),
});
/** A favorite folder on a server. */
const favoriteSchema = z.strictObject({ name: z.string(), path: z.string() });
/** `fault` says why the saved servers and the favorites are missing; the servers of the ssh config are there all the same. */
const listSchema = z.strictObject({ servers: z.array(rowSchema), favorites: z.array(favoriteSchema), fault: faultSchema });
/** `notStored`: Windows did not take the password that should have been stored. */
const noteSchema = z.strictObject({ notStored: z.boolean() });

const question = {
  id: z.string(), server: z.string(),
  /** Who logs in where, such as `user@host`. */
  address: z.string(),
  /** The question as ssh.exe or the server wrote it. */
  text: z.string(),
};
/** The answer before, if it did not work: whether it was the stored one, and whether it was to be stored. */
const refused = z.strictObject({ stored: z.boolean(), save: z.boolean() }).nullable();
const promptSchema = z.discriminatedUnion('kind', [
  z.strictObject({ ...question, kind: z.literal('host_key'), host: z.string(), algorithm: z.string(), fingerprint: z.string() }),
  z.strictObject({ ...question, kind: z.literal('password'), refused }),
  z.strictObject({ ...question, kind: z.literal('passphrase'), file: z.string(), refused }),
  z.strictObject({ ...question, kind: z.literal('other'), refused: z.boolean() }),
]);

export type SavedServer = z.infer<typeof savedServerSchema>;
export type ServerRow = z.infer<typeof rowSchema>;
export type ServerFavorite = z.infer<typeof favoriteSchema>;
export type ServerList = z.infer<typeof listSchema>;
export type LoginNote = z.infer<typeof noteSchema>;
export type LoginPrompt = z.infer<typeof promptSchema>;
/** `silent` never asks the person, and fails with `login_needed` instead. */
export type ConnectHow = 'silent' | 'ask';

/** Calls a command for servers and checks its answer. */
export async function call<T>(schema: z.ZodType<T>, command: string, args?: Record<string, unknown>): Promise<T> {
  let reply: unknown;
  try { reply = await (args ? invoke<unknown>(command, args) : invoke<unknown>(command)); } catch (error) { throw new IpcFault(toFaultCode(error)); }
  const parsed = schema.safeParse(reply);
  if (!parsed.success) throw new IpcFault('protocol_error');
  return parsed.data;
}
/** The same for a command without an answer. */
export const run = async (command: string, args?: Record<string, unknown>): Promise<void> => { await call(z.nullish(z.never()), command, args); };

export const listServers = () => call(listSchema, 'list_servers');
/** Adds a server or, with `replace`, changes the one of this name. */
export const saveServer = (server: SavedServer, replace: boolean) => run('save_server', { server, replace });
export const removeServer = (name: string) => run('remove_server', { name });
/** Ends when the login has worked or failed; with `ask` it waits for the person. */
export const connectServer = (name: string, how: ConnectHow) => call(noteSchema, 'connect_server', { name, how });
export const disconnectServer = (name: string) => run('disconnect_server', { name });
/** The folder a server opens with, such as `sftp://name/var/www`. */
export const serverStartFolder = (name: string) => call(z.string(), 'server_start_folder', { name });
/** Opens a terminal of Windows in this folder. The person logs in there by themselves. */
export const openServerTerminal = (path: string) => run('open_server_terminal', { path });
/** Adds a favorite folder or, with `replaces`, changes the one of that path. */
export const saveServerFavorite = (favorite: ServerFavorite, replaces: string | null) => run('save_server_favorite', { favorite, replaces });
export const removeServerFavorite = (path: string) => run('remove_server_favorite', { path });
/** The servers in the tabs of this project, and in those of the other projects that were open in this run. */
export const setServerTabs = (active: readonly string[], parked: readonly string[]) => run('set_server_tabs', { active, parked });
/** Removes the stored password. */
export const forgetServerLogin = (name: string) => run('forget_server_login', { name });
/** Logs in to a server that is not in the list yet; `endServerTrial` ends that unless it has been added. */
export const tryServer = (server: SavedServer) => call(noteSchema, 'try_server', { server });
export const endServerTrial = () => run('end_server_trial');
/** What the person is asked now, the oldest question first. */
export const loginPrompts = () => call(z.array(promptSchema), 'login_prompts');
/** `null` cancels the login. For a new host key any text means yes. */
export const answerLoginPrompt = (id: string, answer: string | null, save: boolean) => run('answer_login_prompt', { id, answer, save });
/** The version of OpenSSH on this PC that is too old, for `ssh_outdated`. `null` when it does not say. */
export const outdatedSshVersion = () => call(z.string().nullable(), 'outdated_ssh_version');
/** Where Windows adds the OpenSSH client. */
export const openOptionalFeatures = () => run('open_optional_features');
