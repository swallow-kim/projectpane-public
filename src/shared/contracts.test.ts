import { describe, expect, it } from 'vitest';
import fixture from '../../tests/fixtures/ipc-contract.json';
import { MAX_ENTRIES, MAX_FRAME, MAX_MENU_PROGRAMS, MAX_SNAPSHOT_BYTES, MAX_STATIC_VERBS, parseActivation, parseIdentity, parseInstalledPrograms, parseProgramItems, parseOffset, parsePath, parseReply, parseStaticVerbs, startupSchema, syncReplySchema } from './contracts';
import { IpcFault, toFaultCode } from './fault';

const identity = parseIdentity(fixture.validReply.identity);
const reply = fixture.validReply;

describe('native IPC trust boundary', () => {
  it('accepts the shared wire fixture and preserves epoch zero', () => {
    const parsed = parseReply(reply, identity);
    expect(parsed.batch.entries[0]?.modifiedAtMs).toBe(0);
    expect(parsed.batch.capReason).toBeNull();
  });
  it('rejects shared malformed fields and missing diagnostics', () => {
    for (const mutation of fixture.invalidReplyMutations) {
      expect(() => parseReply({ ...reply, batch: { ...reply.batch, [mutation.field]: mutation.value } }, identity)).toThrow(IpcFault);
    }
    const { snapshotBytes, ...withoutSnapshot } = reply.batch;
    const { capReason, ...withoutReason } = reply.batch;
    expect(snapshotBytes).toBeGreaterThan(0);
    expect(capReason).toBeNull();
    for (const batch of [withoutSnapshot, withoutReason]) expect(() => parseReply({ ...reply, batch }, identity)).toThrow(IpcFault);
  });
  it('rejects wrong identity and unsafe request ranges before dispatch', () => {
    expect(() => parseReply(reply, parseIdentity({ ...identity, generation: 2 }))).toThrow(new IpcFault('stale_request'));
    for (const generation of [0, -1, 1.5, Number.MAX_SAFE_INTEGER + 1]) expect(() => parseIdentity({ ...identity, generation })).toThrow(IpcFault);
    expect(() => parseIdentity({ ...identity, pane: 4 })).toThrow(IpcFault);
    expect(() => parseIdentity({ ...identity, requestId: 'path/private' })).toThrow(IpcFault);
    for (const offset of [-1, 0.5, MAX_ENTRIES + 1]) expect(() => parseOffset(offset)).toThrow(IpcFault);
  });
  it('bounds UTF8 paths and rejects NUL without interpreting OS paths in the UI', () => {
    expect(parsePath('C:\\fixture')).toBe('C:\\fixture');
    expect(parsePath('/fixture')).toBe('/fixture');
    for (const path of ['', 'C:\\bad\0name', `C:\\${'한'.repeat(11_000)}`]) expect(() => parsePath(path)).toThrow(new IpcFault('invalid_path'));
  });
  it('rejects excess page/frame allocation, duplicate rows and invalid timestamps', () => {
    const entries = Array.from({ length: 65 }, (_, index) => ({ ...reply.batch.entries[0], id: `entry-${index}` }));
    expect(() => parseReply({ identity, batch: { ...reply.batch, total: 65, entries } }, identity)).toThrow(IpcFault);
    expect(() => parseReply({ identity, batch: { ...reply.batch, total: 2, entries: [reply.batch.entries[0], reply.batch.entries[0]] } }, identity)).toThrow(IpcFault);
    for (const modifiedAtMs of [NaN, 8_640_000_000_000_001, '2026-10-04']) {
      expect(() => parseReply({ identity, batch: { ...reply.batch, entries: [{ ...reply.batch.entries[0], modifiedAtMs }] } }, identity)).toThrow(IpcFault);
    }
    const large = { identity, batch: { ...reply.batch, total: 64, entries: entries.slice(0, 64).map(entry => ({ ...entry, name: 'a'.repeat(5000) })) } };
    expect(JSON.stringify(large).length).toBeGreaterThan(MAX_FRAME);
    expect(() => parseReply(large, identity)).toThrow(IpcFault);
  });
  it('takes what a server tells about an entry, and nothing else', () => {
    const read = (remote: unknown) => parseReply({ identity, batch: { ...reply.batch, entries: [{ ...reply.batch.entries[0], remote }] } }, identity).batch.entries[0]?.remote;
    for (const remote of [{ mode: 0o644, link: false, locked: false }, { mode: 0o7777, link: true, locked: true }, { mode: 0, link: false, locked: true }]) expect(read(remote)).toEqual(remote);
    expect(parseReply(reply, identity).batch.entries[0]).not.toHaveProperty('remote');
    for (const remote of [null, {}, { mode: 0o644, link: false }, { mode: 0o10000, link: false, locked: false }, { mode: -1, link: false, locked: false },
      { mode: 'rw-r--r--', link: false, locked: false }, { mode: 0o644, link: false, locked: false, owner: 'private-input' }]) expect(() => read(remote)).toThrow(IpcFault);
  });
  it('takes the path of an opened file only when it is on a server', () => {
    const opened = (answer: object) => parseActivation({ identity, ...answer }, identity);
    expect(opened({ kind: 'file', path: null }).path).toBeNull();
    expect(opened({ kind: 'file', path: 'sftp://test-server/etc/nginx.conf' }).path).toBe('sftp://test-server/etc/nginx.conf');
    expect(opened({ kind: 'folder', path: 'C:\\Work' }).path).toBe('C:\\Work');
    // Windows has opened such a file already, so nothing here may take it for one to edit.
    for (const path of ['C:\\Work\\a.txt', 'sftp://', '']) expect(() => opened({ kind: 'file', path }), path).toThrow(new IpcFault('protocol_error'));
    expect(() => opened({ kind: 'folder', path: null })).toThrow(new IpcFault('protocol_error'));
  });
  it('accepts explicit capped output without raising limits', () => {
    const batch = { ...reply.batch, total: MAX_ENTRIES, complete: true, capped: true, capReason: 'entry_limit', snapshotBytes: MAX_SNAPSHOT_BYTES };
    expect(parseReply({ identity, batch }, identity).batch.capped).toBe(true);
  });
  it('keeps untrusted rejection text and unknown fault codes out of user messages', () => {
    expect(toFaultCode({ code: 'not_found' })).toBe('not_found');
    for (const error of ['private-input', { code: 'private-input' }, { code: 'not_found', path: 'private-input' }]) {
      const fault = new IpcFault(toFaultCode(error));
      expect(fault.code).toBe('ipc_error');
      expect(fault.message).not.toContain('private-input');
    }
  });
  it('accepts only atomic bounded startup configuration and known warnings', () => {
    expect(startupSchema.safeParse({ folders: ['/fixture'], error: null, warnings: ['state_invalid'] }).success).toBe(true);
    expect(startupSchema.safeParse({ folders: ['/fixture'], error: 'invalid_startup_args', warnings: [] }).success).toBe(false);
    expect(startupSchema.safeParse({ folders: [], error: null, warnings: ['private-input'] }).success).toBe(false);
    expect(startupSchema.safeParse({ folders: [], error: null, warnings: [], push: { watch: true, operations: false, copyJobs: true } }).success).toBe(true);
    expect(startupSchema.safeParse({ folders: [], error: null, warnings: [], push: { watch: true, operations: true } }).success).toBe(false);
    expect(startupSchema.safeParse({ folders: [], error: null, warnings: [], push: { watch: true, operations: true, copyJobs: true, listing: true } }).success).toBe(false);
  });
});

describe('sync reply', () => {
  const ok = { identity: fixture.validReply.identity, revision: 3, total: 4, applied: 1, fullReason: null };
  it('accepts a known full reason or none', () => {
    expect(syncReplySchema.parse(ok).fullReason).toBeNull();
    expect(syncReplySchema.parse({ ...ok, applied: 0, fullReason: 'root_changed' }).fullReason).toBe('root_changed');
  });
  it('sync reply rejects an unknown full reason', () => {
    expect(() => syncReplySchema.parse({ ...ok, fullReason: 'other' })).toThrow();
    expect(() => syncReplySchema.parse({ ...ok, extra: 1 })).toThrow();
    expect(syncReplySchema.parse({ ...ok, applied: 1500 }).applied).toBe(1500);
    expect(() => syncReplySchema.parse({ ...ok, applied: 1501 })).toThrow();
    expect(() => syncReplySchema.parse({ ...ok, applied: 1, fullReason: 'overflow' })).toThrow();
    expect(() => syncReplySchema.parse({ ...ok, fullReason: undefined })).toThrow();
  });
});

describe('programs in the right-click menu', () => {
  const gitBash = { id: 'verb:git_shell', name: 'Open Git Bash here', items: true, space: true };
  it('accepts the installed programs and refuses a repeated or malformed one', () => {
    const reply = (programs: unknown, commands: unknown = []) => parseInstalledPrograms({ programs, commands });
    expect(reply([{ id: 'vscode', name: 'VS Code', items: true, space: true }, gitBash]).programs).toHaveLength(2);
    expect(reply([])).toEqual({ programs: [], commands: [] });
    for (const refused of [[gitBash, gitBash], [{ ...gitBash, id: '' }], [{ ...gitBash, name: '' }], [{ ...gitBash, items: 1 }], [{ ...gitBash, path: 'C:\\x.exe' }], null,
      Array.from({ length: MAX_MENU_PROGRAMS + 1 }, (_, index) => ({ ...gitBash, id: `verb:${index}` }))]) {
      expect(() => reply(refused)).toThrow(new IpcFault('protocol_error'));
    }
  });
  it('accepts the commands registered for files, folders and the empty space together', () => {
    const command = (scope: string, index: number) => ({ id: `${scope}|v${index}`, label: 'Open', program: `verb:v${index}` });
    const commands = ['file', 'folder', 'background'].flatMap(scope => Array.from({ length: MAX_STATIC_VERBS }, (_, index) => command(scope, index)));
    expect(parseInstalledPrograms({ programs: [], commands }).commands).toHaveLength(3 * MAX_STATIC_VERBS);
    for (const refused of [undefined, null, [...commands, command('file', 64)], [command('file', 1), command('file', 1)], [{ ...command('file', 1), label: '' }]]) {
      expect(() => parseInstalledPrograms({ programs: [], commands: refused })).toThrow(new IpcFault('protocol_error'));
    }
    expect(() => parseInstalledPrograms([])).toThrow(new IpcFault('protocol_error'));
  });
  it('accepts the items of extensions and refuses a malformed menu', () => {
    const zip = { label: '알집으로 압축하기', command: 1, disabled: false, children: [] };
    const menu = { label: 'Zip', command: null, disabled: false, children: [zip] };
    const found = { program: 'ext:alzip', class: '{4EB37360-49E8-11D3-95B5-004033382980}', items: [zip, menu] };
    expect(parseProgramItems([found, { ...found, class: '{4EB37360-49E8-11D3-95B5-004033382981}' }])).toHaveLength(2);
    expect(parseProgramItems([])).toEqual([]);
    for (const refused of [[found, found], [{ ...found, program: 'vscode' }], [{ ...found, class: 'txtfile' }], [{ ...found, items: [] }],
      [{ ...found, items: [{ ...zip, label: '' }] }], [{ ...found, items: [{ ...zip, command: 0 }] }], [{ ...found, items: [{ ...zip, command: null }] }],
      [{ ...found, items: [{ ...menu, command: 1 }] }], [{ ...found, items: [{ ...menu, children: [{ ...menu, children: [{ ...menu, children: [menu] }] }] }] }], null]) {
      expect(() => parseProgramItems(refused)).toThrow(new IpcFault('protocol_error'));
    }
  });
  it('accepts a registered command only with the program it belongs to', () => {
    const verb = { id: 'folder|git_shell', label: 'Open Git Bash here', program: 'verb:git_shell' };
    expect(parseStaticVerbs([verb, { id: 'file|3D Edit', label: '3D Edit', program: 'verb-type' }])).toHaveLength(2);
    expect(parseStaticVerbs(Array.from({ length: MAX_STATIC_VERBS }, (_, index) => ({ ...verb, id: `folder|${index}` })))).toHaveLength(64);
    for (const program of [undefined, '', 'git_shell', 'vscode']) expect(() => parseStaticVerbs([{ ...verb, program }])).toThrow(new IpcFault('protocol_error'));
  });
});
