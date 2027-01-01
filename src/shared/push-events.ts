// Events the desktop service sends to the main window when the startup
// configuration's `push` says so. They carry no payload: the reader asks the
// service with its existing command.
export const WATCH_EVENT = 'projectpane-watch';
export const OPERATION_STATE_EVENT = 'projectpane-operation-state';
export const COPY_JOBS_EVENT = 'projectpane-copy-jobs';
/** Sent whatever `push` says: a server, its connection or a question of a login has changed. */
export const REMOTE_EVENT = 'projectpane-remote';
/** Sent whatever `push` says: something about a file on a server that is edited on this PC has changed. */
export const EDITS_EVENT = 'projectpane-edits';
/** A reader told by events still asks this often, in case one was missed. */
export const PUSH_SAFETY_MS = 30_000;
export type PushListen = (event: string, handler: () => void) => Promise<() => void>;
