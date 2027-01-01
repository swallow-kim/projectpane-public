import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ServerUse } from './server-use';
import type { RemoteTabs } from './remote-tabs';

type Told = [active: readonly string[], parked: readonly string[]];
const settle = () => new Promise<void>(resolve => setTimeout(resolve, 0));

describe('the servers in use', () => {
  const told: Told[] = [];
  const kept = new Map<string, RemoteTabs>();
  let tell = vi.fn(async (...now: Told) => { told.push(now); });
  let use: ServerUse;
  beforeEach(() => {
    told.length = 0; kept.clear();
    tell = vi.fn(async (...now: Told) => { told.push(now); });
    use = new ServerUse((active, parked) => tell(active, parked), project => kept.get(project) ?? {});
  });

  it('are told to nobody as long as there are none', async () => {
    use.show('alpha', ['C:\\Work', '']);
    use.show('beta', []);
    await settle();
    expect(told).toEqual([]);
  });

  it('are told once, when they change', async () => {
    use.show('alpha', ['sftp://web/srv', 'C:\\Work', 'sftp://db/', 'sftp://web/var']);
    await settle();
    use.show('alpha', ['sftp://db/etc', 'sftp://web/srv']);
    await settle();
    expect(told).toEqual([[['db', 'web'], []]]);
    use.show('alpha', ['C:\\Work']);
    await settle();
    expect(told.slice(1)).toEqual([[[], []]]);
  });

  it('of a project that was open before are parked until its tabs or the project have gone', async () => {
    kept.set('alpha', { 'tab-1': 'sftp://web/srv' }).set('never-opened', { 'tab-1': 'sftp://db/' });
    use.show('alpha', ['sftp://web/srv']);
    use.show('beta', ['C:\\Beta']);
    await settle();
    use.show('alpha', ['sftp://web/srv']);
    await settle();
    use.show('beta', ['C:\\Beta']);
    await settle();
    kept.delete('alpha');
    use.show('beta', ['C:\\Beta', 'C:\\Beta']);
    await settle();
    expect(told).toEqual([[['web'], []], [[], ['web']], [['web'], []], [[], ['web']], [[], []]]);
  });

  it('are parked with a project that has its root there, whatever its tabs show', async () => {
    const root = (id: string) => ({ alpha: 'sftp://web/srv', gamma: 'sftp://nas/' })[id];
    // Of the one on the screen the root is among the folders.
    use.show('alpha', ['C:\\Work', 'sftp://web/srv'], root);
    await settle();
    use.show('beta', ['sftp://db/'], root);
    await settle();
    // Nobody has opened the third one yet.
    expect(told).toEqual([[['web'], []], [['db'], ['web']]]);
    use.show('beta', ['sftp://db/'], () => undefined);
    await settle();
    expect(told.slice(2)).toEqual([[['db'], []]]);
  });

  it('of a workspace that is no project are active only', async () => {
    use.show(null, ['sftp://web/srv']);
    await settle();
    use.show('alpha', []);
    await settle();
    expect(told).toEqual([[['web'], []], [[], []]]);
  });

  it('are told one after the other, the last state last', async () => {
    const waiting: (() => void)[] = [];
    tell = vi.fn(async (...now: Told) => { told.push(now); await new Promise<void>(resolve => waiting.push(resolve)); });
    for (const path of ['sftp://a/', 'sftp://b/', 'sftp://c/']) use.show('alpha', [path]);
    await settle();
    expect(told).toEqual([[['a'], []]]);
    waiting.shift()!();
    await settle();
    expect(told).toEqual([[['a'], []], [['c'], []]]);
    waiting.shift()!();
    await settle();
    expect(tell).toHaveBeenCalledTimes(2);
  });

  it('are told again with the next change when that did not work', async () => {
    tell = vi.fn(async () => { throw new Error('no answer'); });
    use.show('alpha', ['sftp://web/srv']);
    await settle();
    expect(tell).toHaveBeenCalledTimes(1);
    tell = vi.fn(async (...now: Told) => { told.push(now); });
    use.show('alpha', ['sftp://web/srv/site']);
    await settle();
    expect(told).toEqual([[['web'], []]]);
  });
});
