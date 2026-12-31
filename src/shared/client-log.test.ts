import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const tauri = vi.hoisted(() => ({ invoke: vi.fn(), isTauri: vi.fn(() => true) }));
vi.mock('@tauri-apps/api/core', () => tauri);

import { failureReason, invoke, recordCommandFailure, redactDetail, resetClientLogForTest } from './client-log';

const recorded = () => tauri.invoke.mock.calls.filter(([command]) => command === 'record_client_event').map(([, args]) => (args as { event: unknown }).event);
const settle = () => new Promise(resolve => setTimeout(resolve, 0));

describe('client log', () => {
  beforeEach(() => { tauri.invoke.mockReset(); tauri.isTauri.mockReturnValue(true); resetClientLogForTest(); });
  afterEach(() => vi.clearAllMocks());

  it('redacts paths and quoted names and caps the length', () => {
    expect(redactDetail('TypeError: cannot read C:\\Users\\Kim Min\\보고서.docx: denied')).toBe('TypeError: cannot read <path>: denied');
    expect(redactDetail('at \\\\server\\share\\a b')).toBe('at <path>');
    expect(redactDetail('load file:///D:/x/y.js failed')).toBe('load <path> failed');
    // Anything can be in a name on a server.
    expect(redactDetail('Error: no such tab sftp://web/srv/a b:c')).toBe('Error: no such tab <path>');
    expect(redactDetail('Error: no such tab "SFTP://web/Kim\'s "a"|`<b>` c"\nin a line')).toBe('Error: no such tab "<path> in a line');
    expect(redactDetail('open "한글.txt" or \'a.txt\'')).toBe('open "…" or \'…\'');
    expect(Array.from(redactDetail('가'.repeat(400)))).toHaveLength(301);
  });

  it('reads the reason from a fault, a reason string, or anything else', () => {
    expect(failureReason({ code: 'access_denied' })).toBe('access_denied');
    expect(failureReason('open_failed')).toBe('open_failed');
    expect(failureReason(new Error('C:\\x'))).toBe('ipc_error');
    expect(failureReason('Some Text')).toBe('ipc_error');
  });

  it('records a failed command and still rejects with the original error', async () => {
    const fault = { code: 'access_denied' };
    tauri.invoke.mockImplementation((command: string) => command === 'start_listing' ? Promise.reject(fault) : Promise.resolve());
    await expect(invoke('start_listing', { path: 'C:\\secret' })).rejects.toBe(fault);
    await settle();
    expect(recorded()).toEqual([{ kind: 'command_failed', command: 'start_listing', code: 'access_denied' }]);
  });

  it('leaves out expected endings, its own failures and repeats past three', async () => {
    tauri.invoke.mockRejectedValue({ code: 'cancelled' });
    recordCommandFailure('start_listing', { code: 'cancelled' });
    // A server that waits for its password.
    recordCommandFailure('connect_server', { code: 'login_needed' });
    recordCommandFailure('record_client_event', { code: 'io_error' });
    for (let i = 0; i < 5; i += 1) recordCommandFailure('poll_watch', { code: 'io_error' });
    await settle();
    expect(recorded()).toHaveLength(3);
  });

  it('writes nothing outside the desktop app', async () => {
    tauri.isTauri.mockReturnValue(false);
    recordCommandFailure('start_listing', { code: 'io_error' });
    await settle();
    expect(recorded()).toEqual([]);
  });
});
