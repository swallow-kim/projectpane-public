import { invoke as tauriInvoke, isTauri, type InvokeArgs, type InvokeOptions } from '@tauri-apps/api/core';

// The window's share of the local diagnostic log (see src-tauri/src/desktop/diagnostics.rs).
// Lines stay on this computer; nothing is sent anywhere.

/** Failures that are the normal end of a request, not a problem to report. */
const EXPECTED = new Set(['cancelled', 'stale_request', 'launch_cancelled', 'login_needed']);
const MAX_EVENTS = 100;
/** One failure that keeps repeating (a polled command, say) is written this many times at most. */
const MAX_REPEATS = 3;
const MAX_DETAIL = 300;
let sent = 0;
const repeats = new Map<string, number>();

const identifier = (value: unknown): string | undefined =>
  typeof value === 'string' && /^[a-z_]{1,64}$/.test(value) ? value : undefined;

/** The short reason a command failed with: a fault code, or a reason string the command returned. */
export function failureReason(error: unknown): string {
  if (typeof error === 'object' && error !== null) return identifier(Reflect.get(error, 'code')) ?? 'ipc_error';
  return identifier(error) ?? 'ipc_error';
}

/** Paths and quoted text (which may be file names) become `<path>` and `"…"`; the native side does this again. */
export function redactDetail(text: string): string {
  const redacted = text
    .replace(/file:\/\/[^\s"'`)]*/gi, '<path>')
    .replace(/sftp:\/\/[^"'<>|\n\r\t`]*/gi, '<path>')
    .replace(/(^|[^A-Za-z0-9])[A-Za-z]:[\\/][^"'<>|:\n\r\t`]*/g, '$1<path>')
    .replace(/\\\\[^"'<>|:\n\r\t`]+/g, '<path>')
    .replace(/(["'`])[^"'`\n]*\1/g, '$1…$1')
    // eslint-disable-next-line no-control-regex
    .replace(/[\u0000-\u001f\u007f]/g, ' ')
    .trim();
  return Array.from(redacted).length > MAX_DETAIL ? Array.from(redacted).slice(0, MAX_DETAIL).join('') + '…' : redacted;
}

function send(event: { kind: 'command_failed' | 'client_error'; command?: string; code?: string; detail?: string }) {
  if (!isTauri() || sent >= MAX_EVENTS) return;
  const key = `${event.kind}/${event.command ?? ''}/${event.code ?? ''}/${event.detail ?? ''}`;
  const count = repeats.get(key) ?? 0;
  if (count >= MAX_REPEATS) return;
  repeats.set(key, count + 1);
  sent += 1;
  void Promise.resolve().then(() => tauriInvoke('record_client_event', { event })).catch(() => undefined);
}

export function recordCommandFailure(command: string, error: unknown) {
  const code = failureReason(error);
  if (command === 'record_client_event' || EXPECTED.has(code) || !identifier(command)) return;
  send({ kind: 'command_failed', command, code });
}

/** `invoke` from @tauri-apps/api/core, with a failed command written to the local log. */
export async function invoke<T>(command: string, args?: InvokeArgs, options?: InvokeOptions): Promise<T> {
  try {
    // Called with exactly the arguments given, as a direct call would be.
    return await (options !== undefined ? tauriInvoke<T>(command, args, options) : args !== undefined ? tauriInvoke<T>(command, args) : tauriInvoke<T>(command));
  } catch (error) {
    recordCommandFailure(command, error);
    throw error;
  }
}

function describe(reason: unknown): string {
  if (reason instanceof Error) return `${reason.name}: ${reason.message}`;
  return typeof reason === 'string' ? reason : 'non-error value';
}

/** Writes errors nothing else handled to the local log. */
export function bindClientErrorLog() {
  window.addEventListener('error', event => send({ kind: 'client_error', detail: redactDetail(describe(event.error ?? event.message)) }));
  window.addEventListener('unhandledrejection', event => send({ kind: 'client_error', detail: redactDetail(describe(event.reason)) }));
}

export type LogLocation = { readonly directory: string | null };
export async function logLocation(): Promise<LogLocation | null> {
  if (!isTauri()) return null;
  try {
    const reply = await tauriInvoke<unknown>('log_location');
    const directory = typeof reply === 'object' && reply !== null ? Reflect.get(reply, 'directory') : undefined;
    return typeof directory === 'string' && directory ? { directory } : null;
  } catch { return null; }
}
export const openLogFolder = () => invoke<void>('open_log_folder');

/** For tests: forget what was written. */
export function resetClientLogForTest() { sent = 0; repeats.clear(); }
