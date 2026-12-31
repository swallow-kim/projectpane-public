import { beforeEach, describe, expect, it, vi } from 'vitest';
import { copyRemoteTabs, forgetRemoteTabs, loadRemoteTabs, saveRemoteTabs } from './remote-tabs';

const features = vi.hoisted(() => ({ REMOTE_SERVERS: true }));
vi.mock('../../shared/features', () => features);

const stored = new Map<string, string>();
const setItem = vi.fn((key: string, value: string) => { stored.set(key, value); });
beforeEach(() => {
  stored.clear(); setItem.mockClear();
  vi.stubGlobal('localStorage', { getItem: (key: string) => stored.get(key) ?? null, setItem, removeItem: (key: string) => { stored.delete(key); } });
});

describe('the server folders of tabs', () => {
  it('are kept per project, apart from the project file', () => {
    expect(loadRemoteTabs('none')).toEqual({});
    saveRemoteTabs('kept', { 'tab-1': 'sftp://test-server/var/www' });
    expect(loadRemoteTabs('kept')).toEqual({ 'tab-1': 'sftp://test-server/var/www' });
    expect(JSON.parse(stored.get('projectpane.remoteTabs.v1.kept')!)).toEqual({ 'tab-1': 'sftp://test-server/var/www' });
    expect(loadRemoteTabs('other')).toEqual({});
  });
  it('of a preset are kept beside those of the last session', () => {
    saveRemoteTabs('both', { 'tab-1': 'sftp://test-server/preset' }, 'preset');
    expect(loadRemoteTabs('both')).toEqual({});
    saveRemoteTabs('both', { 'tab-1': 'sftp://test-server/now' });
    expect(loadRemoteTabs('both', 'preset')).toEqual({ 'tab-1': 'sftp://test-server/preset' });
  });
  it('are written only when they change, and not at all without servers', () => {
    saveRemoteTabs('idle', {});
    expect(setItem).not.toHaveBeenCalled();
    for (let time = 0; time < 3; time++) saveRemoteTabs('idle', { 'tab-1': 'sftp://test-server/' });
    expect(setItem).toHaveBeenCalledTimes(1);
    saveRemoteTabs('idle', {});
    expect(stored.size).toBe(0);
    expect(loadRemoteTabs('idle')).toEqual({});
  });
  it('that cannot be read are left out', () => {
    stored.set('projectpane.remoteTabs.v1.torn', '{"tab-1":"sftp:');
    expect(loadRemoteTabs('torn')).toEqual({});
    stored.set('projectpane.remoteTabs.v1.list', '["sftp://test-server/"]');
    expect(loadRemoteTabs('list')).toEqual({});
    stored.set('projectpane.remoteTabs.v1.mixed', JSON.stringify({ 'tab-1': 'C:\\Work', 'tab-2': 7, 'tab-3': 'sftp:///etc', 'tab-4': 'sftp://test-server/etc' }));
    expect(loadRemoteTabs('mixed')).toEqual({ 'tab-4': 'sftp://test-server/etc' });
  });
  it('go along with a copy of the project, and away with the project', () => {
    saveRemoteTabs('from', { 'tab-1': 'sftp://test-server/now' });
    saveRemoteTabs('from', { 'tab-1': 'sftp://test-server/preset' }, 'preset');
    copyRemoteTabs('from', 'to');
    expect([loadRemoteTabs('to'), loadRemoteTabs('to', 'preset')]).toEqual([{ 'tab-1': 'sftp://test-server/now' }, { 'tab-1': 'sftp://test-server/preset' }]);
    forgetRemoteTabs('from');
    expect([loadRemoteTabs('from'), loadRemoteTabs('from', 'preset')]).toEqual([{}, {}]);
    expect([...stored.keys()].sort()).toEqual(['projectpane.remotePresetTabs.v1.to', 'projectpane.remoteTabs.v1.to']);
  });
  it('are neither read nor changed while servers are hidden', () => {
    saveRemoteTabs('hidden', { 'tab-1': 'sftp://test-server/' });
    features.REMOTE_SERVERS = false;
    expect(loadRemoteTabs('hidden')).toEqual({});
    saveRemoteTabs('hidden', {}); forgetRemoteTabs('hidden');
    features.REMOTE_SERVERS = true;
    expect(loadRemoteTabs('hidden')).toEqual({ 'tab-1': 'sftp://test-server/' });
  });
  it('last for this run when nothing can be stored', () => {
    const refuse = () => { throw new Error('denied'); };
    vi.stubGlobal('localStorage', { getItem: refuse, setItem: refuse, removeItem: refuse });
    expect(loadRemoteTabs('blocked')).toEqual({});
    saveRemoteTabs('blocked', { 'tab-1': 'sftp://test-server/' });
    expect(loadRemoteTabs('blocked')).toEqual({ 'tab-1': 'sftp://test-server/' });
    forgetRemoteTabs('blocked');
    expect(loadRemoteTabs('blocked')).toEqual({});
  });
});
