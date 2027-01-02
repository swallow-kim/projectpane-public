import { describe, expect, it } from 'vitest';
import { IpcFault } from './fault';
import { parseNameSearchRequest, parseSearchReply, parseSearchOffset, type SearchIdentity } from './search-contracts';

const identity: SearchIdentity = { searchId: 'search-1', generation: 3 };
const reply = (batch: Record<string, unknown> = {}, id: unknown = identity) => ({ identity: id, batch: {
  offset: 0, items: [{ id: 'r-0', name: '메모.txt', path: '문서\\메모.txt', kind: 'file', modifiedAtMs: null, sizeBytes: 3 }],
  total: 1, visited: 2, skippedDirectories: 0, status: 'capped', capReason: 'result_limit', fault: null, ...batch } });
const code = (run: () => unknown) => { try { run(); } catch (error) { return error instanceof IpcFault ? error.code : 'other'; } return null; };

describe('file name search contract', () => {
  it('accepts the reply the backend documents', () => {
    expect(parseSearchReply(reply(), identity, 0).batch.items[0]).toMatchObject({ name: '메모.txt', path: '문서\\메모.txt' });
    expect(parseSearchReply(reply(), identity, 0).batch.items[0]).not.toHaveProperty('entryId');
    // On a server it says which entry of the folder it is.
    const there = { id: 'r-0', name: 'a', path: 'in/a', kind: 'file', modifiedAtMs: null, sizeBytes: 3, entryId: 'r-61' };
    expect(parseSearchReply(reply({ items: [there] }), identity, 0).batch.items[0]).toEqual(there);
    expect(parseSearchReply(reply({ items: [], total: 0, status: 'running', capReason: null }), identity, 0).batch.status).toBe('running');
    expect(parseSearchReply(reply({ items: [], total: 0, status: 'error', capReason: null, fault: 'access_denied' }), identity, 0).batch.fault).toBe('access_denied');
  });
  it('treats a reply of another search as stale and a malformed one as a protocol error', () => {
    expect(code(() => parseSearchReply(reply(), { ...identity, generation: 4 }, 0))).toBe('stale_request');
    expect(code(() => parseSearchReply(reply({}, { searchId: 'other', generation: 3 }), identity, 0))).toBe('stale_request');
    // It answers another offset than the one asked for.
    expect(code(() => parseSearchReply(reply(), identity, 1))).toBe('protocol_error');
    for (const bad of [{ total: 2001 }, { visited: 50_001 }, { status: 'capped', capReason: null }, { status: 'running' }, { status: 'error', capReason: null }, { total: 0 }, { extra: 1 },
      { fault: 'not_a_code', status: 'error', capReason: null }]) {
      expect(code(() => parseSearchReply(reply(bad), identity, 0)), JSON.stringify(bad)).toBe('protocol_error');
    }
  });
  it('refuses a request the backend would refuse', () => {
    expect(parseNameSearchRequest(identity, 'C:\\Root', 'a', ['.git', '대상 폴더'])).toEqual({ identity, root: 'C:\\Root', query: 'a', exclude: ['.git', '대상 폴더'] });
    expect(code(() => parseNameSearchRequest(identity, 'C:\\Root', '', []))).not.toBeNull();
    expect(code(() => parseNameSearchRequest(identity, 'C:\\Root', 'a'.repeat(257), []))).not.toBeNull();
    expect(code(() => parseNameSearchRequest({ searchId: 'ok', generation: 0 }, 'C:\\Root', 'a', []))).not.toBeNull();
    expect(code(() => parseNameSearchRequest(identity, '', 'a', []))).not.toBeNull();
    expect(code(() => parseSearchOffset(-1))).not.toBeNull();
    expect(code(() => parseSearchOffset(2001))).not.toBeNull();
    expect(parseSearchOffset(2000)).toBe(2000);
  });
});
