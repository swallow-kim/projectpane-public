import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { IpcFault } from '../../shared/fault';
import { samePath, volumeRoot } from '../../shared/folder-path';
import type { TreeFolders, TreeIdentity, TreeTransport } from '../../shared/tree-contracts';
import { FolderTreeModel, isLeaf, MAX_TREE_NODES, PREEMPT_MS, RETRY_PAUSE_MS } from './tree-model';

/** Folders by path; a read of an absent one fails as not found, and a held one waits for `release`. */
class Disk implements TreeTransport {
  reads: string[] = [];
  identities: TreeIdentity[] = [];
  cancelled: TreeIdentity[] = [];
  closed: TreeIdentity[] = [];
  held = new Map<string, () => void>();
  hold = new Set<string>();
  capped = new Set<string>();
  faults = new Map<string, IpcFault>();
  constructor(readonly folders: Record<string, string[]>) {}
  async read(identity: TreeIdentity, path: string): Promise<TreeFolders> {
    this.reads.push(path); this.identities.push(identity);
    if (this.hold.has(path)) await new Promise<void>(resolve => this.held.set(path, resolve));
    const fault = this.faults.get(path);
    if (fault) throw fault;
    const folders = this.folders[path];
    if (!folders) throw new IpcFault('not_found');
    return { folders: [...folders], capped: this.capped.has(path) };
  }
  async cancel(identity: TreeIdentity) { this.cancelled.push(identity); }
  async close(identity: TreeIdentity) { this.closed.push(identity); }
}
const settle = async () => { for (let turn = 0; turn < 40; turn++) await Promise.resolve(); };
const ROOT = 'C:\\work';
const disk = () => new Disk({
  'C:\\': ['other', 'work'], 'C:\\other': ['deep'], 'C:\\other\\deep': [],
  [ROOT]: ['docs', 'src'], [`${ROOT}\\docs`]: [], [`${ROOT}\\src`]: ['app', 'lib'], [`${ROOT}\\src\\app`]: ['ui'], [`${ROOT}\\src\\app\\ui`]: [], [`${ROOT}\\src\\lib`]: [],
});
const shown = (model: FolderTreeModel) => model.rows().map(({ node }) => `${'  '.repeat(node.depth)}${node.name}`);
const node = (model: FolderTreeModel, name: string) => model.rows().find(row => row.node.name === name)!.node;
async function opened(api = disk(), root = ROOT) {
  const model = new FolderTreeModel('tree-window', api);
  model.setRoot(root); await settle();
  return { api, model };
}

beforeEach(() => { vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'performance'] }); });
afterEach(() => { vi.useRealTimers(); });

describe('a folder tree', () => {
  it('starts at the project folder and reads only what is opened', async () => {
    const { api, model } = await opened();
    expect(shown(model)).toEqual(['work', '  docs', '  src']);
    expect(api.reads).toEqual([ROOT]);
    // Whether a folder holds folders is not asked before it is opened.
    expect(isLeaf(node(model, 'docs'))).toBe(false);
    model.expand(node(model, 'docs')); await settle();
    expect(isLeaf(node(model, 'docs'))).toBe(true);
    expect(node(model, 'docs').expanded).toBe(false);
    expect(api.reads).toEqual([ROOT, `${ROOT}\\docs`]);
  });

  it('does not start or end a worker before its first read', () => {
    const api = disk();
    new FolderTreeModel('tree-window', api).dispose();
    expect(api.reads).toEqual([]);
    expect(api.closed).toEqual([]);
  });

  it('opens the folders above the followed one and makes it the keyboard row', async () => {
    const { api, model } = await opened();
    const reveal = model.reveal;
    model.follow(`${ROOT}\\src\\app`); await settle();
    expect(shown(model)).toEqual(['work', '  docs', '  src', '    app', '    lib']);
    expect(model.cursor?.name).toBe('app');
    expect(model.isTarget(model.cursor!)).toBe(true);
    expect(model.reveal).toBeGreaterThan(reveal);
    // The followed folder itself stays closed, so it is not read.
    expect(api.reads).toEqual([ROOT, `${ROOT}\\src`]);
  });

  it('reads a folder once more when the followed one is not in it yet', async () => {
    const { api, model } = await opened();
    api.folders[ROOT] = ['docs', 'new', 'src'];
    model.follow(`${ROOT}\\new`); await settle();
    expect(model.cursor?.name).toBe('new');
    expect(api.reads).toEqual([ROOT, ROOT]);
    // One that stays missing ends at the nearest folder, without asking again and again.
    model.follow(`${ROOT}\\hidden\\x`); await settle();
    expect(model.cursor?.name).toBe('work');
    expect(model.isTarget(model.cursor!)).toBe(false);
    expect(api.reads).toEqual([ROOT, ROOT, ROOT]);
  });

  it('shows a folder outside the project below its drive only while it is followed', async () => {
    const { api, model } = await opened();
    model.follow('C:\\other\\deep'); await settle();
    expect(shown(model)).toEqual(['work', '  docs', '  src', 'C:\\', '  other', '    deep', '  work']);
    expect(model.cursor?.path).toBe('C:\\other\\deep');
    model.follow(`${ROOT}\\docs`); await settle();
    expect(shown(model)).toEqual(['work', '  docs', '  src']);
    expect(api.reads).toEqual([ROOT, 'C:\\', 'C:\\other']);
  });

  it('keeps a folder chosen below the drive where it was chosen, also when it is in the project', async () => {
    const { model } = await opened();
    model.follow('C:\\other'); await settle();
    model.moveTo(model.rows().find(row => row.node.path === ROOT && row.node.depth === 1)!.node);
    model.follow(ROOT); await settle();
    expect(model.cursor?.depth).toBe(1);
    expect(shown(model)).toContain('C:\\');
  });

  it('names the drive or the share of a path', () => {
    expect(volumeRoot('c:/a/b')).toBe('C:\\');
    expect(volumeRoot('\\\\host\\share\\a\\b')).toBe('\\\\host\\share');
    expect(volumeRoot('\\\\wsl.localhost\\Ubuntu\\home')).toBe('\\\\wsl.localhost\\Ubuntu');
    expect(volumeRoot('not a path')).toBeNull();
    expect(volumeRoot('sftp://web/var/www')).toBe('sftp://web/');
    expect(volumeRoot('sftp://web')).toBe('sftp://web/');
    expect(volumeRoot('sftp://')).toBeNull();
  });

  it('tells two folders of a server apart that differ only in case, and a server from this PC', () => {
    expect(samePath('sftp://web/A', 'sftp://web/A')).toBe(true);
    expect(samePath('sftp://web/A', 'sftp://web/a')).toBe(false);
    expect(samePath('sftp://web/A', 'sftp://db/A')).toBe(false);
    expect(samePath('sftp://web/', 'C:\\')).toBe(false);
    expect(samePath('C:\\', 'sftp://web/')).toBe(false);
  });

  const SITE = 'sftp://web/srv/site';
  const withServer = () => new Disk({ ...disk().folders, 'sftp://web/': ['etc', 'srv'], 'sftp://web/etc': [], 'sftp://web/srv': ['Site', 'site'], [SITE]: ['a\\b', 'con', 'log.'], [`${SITE}/a\\b`]: [], 'sftp://web/srv/Site': [] });

  it('shows a folder on a server below the name of the server while it is followed', async () => {
    const { model } = await opened(withServer());
    model.follow(SITE); await settle();
    expect(shown(model)).toEqual(['work', '  docs', '  src', 'web', '  etc', '  srv', '    Site', '    site']);
    expect(model.cursor?.path).toBe(SITE);
    // Names that differ only in case are two folders there.
    model.follow('sftp://web/srv/Site'); await settle();
    expect(model.cursor?.path).toBe('sftp://web/srv/Site');
    model.follow('sftp://web/srv/SITE'); await settle();
    expect(model.cursor?.path).toBe('sftp://web/srv');
    model.follow(ROOT); await settle();
    expect(shown(model)).toEqual(['work', '  docs', '  src']);
  });

  it('starts at the folder on a server that is the root of the project', async () => {
    const { model } = await opened(withServer(), SITE);
    // A server can have names that Windows cannot.
    expect(shown(model)).toEqual(['site', '  a\\b', '  con', '  log.']);
    model.follow(`${SITE}/a\\b`); await settle();
    expect(model.cursor?.name).toBe('a\\b');
    model.follow('sftp://web/etc'); await settle();
    expect(shown(model).slice(4)).toEqual(['web', '  etc', '  srv']);
  });

  it('reads a server that could not be reached again once it can be, and goes on to the folder of the tab', async () => {
    const api = withServer(), down = new IpcFault('login_needed');
    for (const folder of ['sftp://web/', SITE]) api.faults.set(folder, down);
    const { model } = await opened(api);
    model.follow(SITE); await settle();
    const top = () => model.rows().find(row => row.node.path === 'sftp://web/')!.node;
    expect([top().error, model.cursor?.path]).toEqual(['login_needed', 'sftp://web/']);
    const reads = api.reads.length;
    // Neither another server nor this PC says anything about it.
    model.reachable('sftp://db/', top()); model.listed(ROOT, 'a/0'); model.listed('sftp://db/', 'b/0'); await settle();
    expect(api.reads.slice(reads)).toEqual([ROOT]);
    // The person can ask each time, however often that did not help before.
    for (let time = 0; time < 3; time++) { model.reachable('sftp://web/', top()); await settle(); }
    expect(api.reads.slice(reads + 1)).toEqual(['sftp://web/', 'sftp://web/', 'sftp://web/']);
    api.faults.clear();
    model.reachable(SITE); await settle();
    expect(top().error).toBeNull();
    expect(model.cursor?.path).toBe(SITE);
  });

  it('does not read a folder that breaks the connection again and again by itself', async () => {
    const api = withServer(), etc = 'sftp://web/etc';
    const { model } = await opened(api);
    model.follow(SITE); await settle();
    // The server hangs there, so the connection is made once more, and is there again.
    api.faults.set(etc, new IpcFault('timeout'));
    model.expand(node(model, 'etc')); await settle();
    expect(node(model, 'etc').error).toBe('timeout');
    const reads = () => api.reads.filter(path => path === etc).length;
    for (let time = 0; time < 3; time++) { model.reachable('sftp://web/'); await settle(); }
    model.listed(SITE, 'a/0'); await settle();
    // Nor when the person has connected the server for another folder.
    model.reachable('sftp://web/', node(model, 'web')); await settle();
    expect(reads()).toBe(1);
    // It ends the connection: that can have had another reason, so it is tried once more.
    api.faults.set(etc, new IpcFault('remote_disconnected'));
    model.reachable('sftp://web/', node(model, 'etc')); await settle();
    expect(reads()).toBe(2);
    for (let time = 0; time < 3; time++) { model.reachable('sftp://web/'); await settle(); }
    expect(reads()).toBe(3);
    vi.advanceTimersByTime(RETRY_PAUSE_MS);
    model.reachable('sftp://web/'); await settle();
    expect(reads()).toBe(4);
  });

  it('waits for a login after the person has closed the question, and does not ask twice at the same time', async () => {
    const api = withServer();
    api.faults.set('sftp://web/', new IpcFault('cancelled'));
    const { model } = await opened(api);
    model.follow(SITE); await settle();
    const top = model.rows().find(row => row.node.path === 'sftp://web/')!.node;
    expect(top.error).toBe('login_needed');
    api.faults.clear(); api.hold.add('sftp://web/');
    const reads = api.reads.length;
    model.reachable(SITE, top); await settle();
    model.reachable(SITE, top); await settle();
    // A tab can be connected to it by now as well.
    model.reachable(SITE); await settle();
    expect(api.reads.slice(reads)).toEqual(['sftp://web/']);
    api.held.get('sftp://web/')!(); await settle();
    expect(model.cursor?.path).toBe(SITE);
    expect(api.reads.filter(path => path === 'sftp://web/')).toHaveLength(2);
  });

  it('goes on below a folder of a server that may only be entered', async () => {
    const ME = 'sftp://web/home/me', other = 'sftp://web/home/other';
    const api = new Disk({ ...disk().folders, 'sftp://web/': ['etc', 'home'], [ME]: ['site'], [`${ME}/site`]: [], [other]: [] });
    api.faults.set('sftp://web/home', new IpcFault('access_denied'));
    const { model } = await opened(api);
    model.follow(`${ME}/site`); await settle();
    // Only one that could be listed is known to be there.
    expect(shown(model).slice(3)).toEqual(['web', '  etc', '  home']);
    expect([model.cursor?.name, node(model, 'home').error]).toEqual(['home', 'access_denied']);
    api.hold.add(ME);
    model.listed(`${ME}/site`, 'a/0');
    expect(shown(model).slice(3)).toEqual(['web', '  etc', '  home', '    me']);
    await settle(); api.hold.clear(); api.held.get(ME)!(); await settle();
    const all = ['web', '  etc', '  home', '    me', '      site'];
    expect(shown(model).slice(3)).toEqual(all);
    expect([model.cursor?.path, node(model, 'home').error]).toEqual([`${ME}/site`, 'access_denied']);
    // Nobody can be told of the others, and what is known stays.
    model.refresh(); await settle();
    expect(shown(model).slice(3)).toEqual(all);
    // The list can be there before the tree has got so far.
    model.listed(other, 'a/1'); model.follow(other); await settle();
    expect(shown(model).slice(3)).toEqual([...all, '    other']);
    expect(model.cursor?.path).toBe(other);
    // On this PC it ends there as ever.
    api.faults.set('C:\\', new IpcFault('access_denied'));
    model.listed('C:\\other', 'a/2'); model.follow('C:\\other'); await settle();
    expect(shown(model).slice(3)).toEqual(['C:\\']);
  });

  it('stays where the person has gone since a folder could not be read', async () => {
    const api = withServer();
    api.faults.set('sftp://web/', new IpcFault('remote_disconnected'));
    const { model } = await opened(api);
    model.follow(SITE); await settle();
    model.moveTo(node(model, 'docs'));
    api.faults.clear();
    model.listed(SITE, 'a/0'); await settle();
    expect(model.cursor?.name).toBe('docs');
    expect(shown(model)).toEqual(['work', '  docs', '  src', 'web', '  etc', '  srv']);
  });

  it('follows names in a WSL distribution by their exact case, and others in any case', async () => {
    const wsl = '\\\\wsl.localhost\\Ubuntu\\home';
    const { model } = await opened(new Disk({ [wsl]: ['Src', 'src'], [`${wsl}\\src`]: [], [`${wsl}\\Src`]: [] }), wsl);
    model.follow(`${wsl}\\src`); await settle();
    expect(model.cursor?.name).toBe('src');
    model.follow(`${wsl}\\SRC`); await settle();
    expect(model.cursor?.name).toBe('home');
    const other = await opened();
    other.model.follow('c:\\WORK\\SRC'); await settle();
    expect(other.model.cursor?.name).toBe('src');
  });

  it('closes and opens a folder, moving the keyboard row out of it and reading it again', async () => {
    const { api, model } = await opened();
    model.follow(`${ROOT}\\src\\app`); await settle();
    const src = node(model, 'src');
    model.collapse(src);
    expect(shown(model)).toEqual(['work', '  docs', '  src']);
    expect(model.cursor).toBe(src);
    api.folders[`${ROOT}\\src`] = ['app', 'zoo'];
    model.expand(src);
    // The names read last time are shown until the new ones arrive.
    expect(shown(model)).toEqual(['work', '  docs', '  src', '    app', '    lib']);
    await settle();
    expect(shown(model)).toEqual(['work', '  docs', '  src', '    app', '    zoo']);
  });

  it('keeps open folders over a new reading and leaves a folder that is gone', async () => {
    const { api, model } = await opened();
    model.follow(`${ROOT}\\src\\app\\ui`); await settle();
    api.folders[`${ROOT}\\src`] = ['app'];
    model.refresh(); await settle();
    expect(shown(model)).toEqual(['work', '  docs', '  src', '    app', '      ui']);
    expect(model.cursor?.name).toBe('ui');
    api.folders[ROOT] = ['docs'];
    model.refresh(); await settle();
    expect(shown(model)).toEqual(['work', '  docs']);
    expect(model.cursor?.name).toBe('work');
  });

  it('reads the followed folder again once for each new listing, if it shows what is inside', async () => {
    const { api, model } = await opened();
    model.follow(ROOT);
    model.listed(ROOT, 'a/0'); await settle();
    expect(api.reads).toEqual([ROOT, ROOT]);
    model.listed(ROOT, 'a/0'); await settle();
    expect(api.reads).toHaveLength(2);
    api.folders[ROOT] = ['docs', 'extra', 'src'];
    model.listed(ROOT, 'a/1'); await settle();
    expect(shown(model)).toEqual(['work', '  docs', '  extra', '  src']);
    // Closed, or never opened: nothing to bring up to date.
    model.listed(`${ROOT}\\src`, 'b/0'); await settle();
    expect(api.reads).toHaveLength(3);
    // One that held no folders may hold some now.
    model.expand(node(model, 'docs')); await settle();
    api.folders[`${ROOT}\\docs`] = ['guide'];
    model.listed(`${ROOT}\\docs`, 'c/0'); await settle();
    expect(isLeaf(node(model, 'docs'))).toBe(false);
  });

  it('reads one folder at a time, with a later identity for each', async () => {
    const api = disk();
    api.hold.add(ROOT);
    const { model } = await opened(api);
    model.refresh();
    expect(api.reads).toEqual([ROOT]);
    api.hold.clear(); api.held.get(ROOT)!(); await settle();
    expect(api.reads).toEqual([ROOT, ROOT]);
    const generations = api.identities.map(identity => identity.generation);
    expect(generations[1]).toBeGreaterThan(generations[0]!);
    expect(api.identities.every(identity => identity.treeId === 'tree-window')).toBe(true);
  });

  it('lets a folder the person opens pass one that answers slowly, which is read again after it', async () => {
    const { api, model } = await opened();
    const src = `${ROOT}\\src`, docs = `${ROOT}\\docs`;
    api.hold.add(src);
    model.expand(node(model, 'src'));
    model.expand(node(model, 'docs')); await settle();
    expect(api.reads).toEqual([ROOT, src]);
    vi.advanceTimersByTime(PREEMPT_MS); await settle();
    expect(api.reads).toEqual([ROOT, src, docs, src]);
    expect(isLeaf(node(model, 'docs'))).toBe(true);
    // The first answer comes too late to count.
    const late = api.held.get(src)!;
    late(); await settle();
    expect(shown(model)).toEqual(['work', '  docs', '  src', '    app', '    lib']);
  });

  it('reads a folder once when the followed one is below it, and again only if that one is not there yet', async () => {
    const api = disk(), model = new FolderTreeModel('tree-window', api);
    // As when a project is opened.
    model.setRoot(ROOT); model.follow(`${ROOT}\\src\\app`); await settle();
    expect(model.cursor?.name).toBe('app');
    expect(api.reads).toEqual([ROOT, `${ROOT}\\src`]);

    // What is being read can be from before the folder was made.
    api.hold.add(ROOT);
    model.refresh(); model.follow(`${ROOT}\\new`); await settle();
    const begun = api.reads.length;
    api.held.get(ROOT)!(); await settle();
    api.folders[ROOT] = ['docs', 'new', 'src'];
    for (let time = 0; time < 3; time++) { api.held.get(ROOT)?.(); await settle(); }
    expect(model.cursor?.name).toBe('new');
    expect(api.reads.slice(begun).filter(path => path === ROOT)).toHaveLength(1);
  });

  it('reads what is above the followed folder first, and does not wait long for a slow server', async () => {
    const api = withServer(), model = new FolderTreeModel('tree-window', api);
    api.hold.add(SITE);
    model.setRoot(SITE); model.follow(`${ROOT}\\src`); await settle();
    expect(api.reads).toEqual([SITE]);
    vi.advanceTimersByTime(PREEMPT_MS); await settle();
    // All of the way comes before the server has its turn again.
    expect(api.reads).toEqual([SITE, 'C:\\', ROOT, SITE]);
    expect(model.cursor?.path).toBe(`${ROOT}\\src`);
    api.held.get(SITE)!(); await settle();
    expect(shown(model).slice(0, 4)).toEqual(['site', '  a\\b', '  con', '  log.']);
    expect(model.busy).toBe(false);
  });

  it('reads first what the person has asked for last', async () => {
    const { api, model } = await opened(withServer(), SITE);
    model.follow('sftp://web/etc'); await settle();
    const etc = node(model, 'etc'), reads = api.reads.length;
    // They open a folder that answers slowly, and go somewhere else then.
    api.hold.add('sftp://web/etc');
    model.expand(etc); model.follow(`${ROOT}\\docs`); await settle();
    vi.advanceTimersByTime(PREEMPT_MS); await settle();
    expect(model.cursor?.path).toBe(`${ROOT}\\docs`);
    // A folder that they open passes the way to where they went before.
    const { api: slow, model: other } = await opened();
    slow.hold.add(`${ROOT}\\src`);
    other.follow(`${ROOT}\\src\\app`); await settle();
    other.refresh(); other.expand(node(other, 'docs')); await settle();
    expect(slow.reads).toEqual([ROOT, `${ROOT}\\src`]);
    vi.advanceTimersByTime(PREEMPT_MS); await settle();
    expect(slow.reads.slice(2)).toEqual([`${ROOT}\\docs`, `${ROOT}\\src`]);
    slow.held.get(`${ROOT}\\src`)!(); await settle();
    expect(other.cursor?.name).toBe('app');
    // What nobody waits for comes last.
    expect(slow.reads.slice(4)).toEqual([ROOT]);
    expect(api.reads.slice(reads, reads + 3)).toEqual(['sftp://web/etc', 'C:\\', ROOT]);
  });

  it('goes on with what it was reading when a root is shown again', async () => {
    const api = disk(), src = `${ROOT}\\src`;
    api.hold.add(ROOT);
    const { model } = await opened(api);
    model.setRoot('C:\\other'); await settle();
    expect(api.cancelled).toEqual([api.identities[0]]);
    expect(shown(model)).toEqual(['other', '  deep']);
    api.hold.clear();
    // The followed folder can be the root itself.
    model.setRoot(ROOT); model.follow(ROOT); await settle();
    expect(shown(model)).toEqual(['work', '  docs', '  src']);

    api.hold.add(src);
    model.expand(node(model, 'src')); model.expand(node(model, 'docs'));
    // At "This PC" a window without a project shows no root at all.
    model.setRoot(null);
    expect([shown(model), model.busy, api.cancelled.length]).toEqual([[], false, 2]);
    vi.advanceTimersByTime(PREEMPT_MS); await settle();
    expect(api.reads.at(-1)).toBe(src);
    api.hold.clear();
    model.setRoot(ROOT); await settle();
    expect(shown(model)).toEqual(['work', '  docs', '  src', '    app', '    lib']);
    expect(isLeaf(node(model, 'docs'))).toBe(true);
    expect(model.busy).toBe(false);
  });

  it('begins anew where a server has become another one', async () => {
    const api = withServer(), con = `${SITE}/con`;
    api.folders[con] = ['old'];
    const { model } = await opened(api, SITE);
    model.expand(node(model, 'con')); await settle();
    model.follow(`${con}/old`); model.listed(`${con}/old`, 'a/0'); await settle();
    const reads = api.reads.length, before = shown(model);
    model.forgetServer('db'); await settle();
    expect([shown(model), api.reads.length]).toEqual([before, reads]);

    // Folders with the same names, but others inside. The answer of the one before comes late.
    api.hold.add(SITE);
    model.refresh(); await settle();
    const late = api.held.get(SITE)!;
    api.hold.clear();
    api.folders[SITE] = ['con', 'new']; api.folders[con] = ['other'];
    model.forgetServer('web'); late();
    expect(shown(model)).toEqual(['site']);
    await settle();
    expect(shown(model)).toEqual(['site', '  con', '    other', '  new']);
    expect(model.cursor?.path).toBe(con);
    // That it could be listed was about the other server.
    api.folders['sftp://web/home/me'] = [];
    model.follow('sftp://web/home/me'); model.listed('sftp://web/home/me', 'b/0');
    api.folders['sftp://web/'] = ['home']; api.faults.set('sftp://web/home', new IpcFault('access_denied'));
    model.forgetServer('web'); await settle();
    expect(shown(model)).toEqual(['site', '  con', '  new', 'web', '  home']);

    // The same for what is not shown at the moment, and for a server beside a project on this PC.
    api.folders['sftp://web/'] = ['srv']; api.folders['sftp://web/srv'] = ['site'];
    model.setRoot(ROOT); await settle();
    model.follow(con); await settle();
    expect(model.cursor?.path).toBe(con);
    api.folders[SITE] = ['third'];
    model.forgetServer('web'); await settle();
    expect(shown(model)).toEqual(['work', '  docs', '  src', 'web', '  srv', '    site', '      third']);
    model.setRoot(SITE); await settle();
    expect(shown(model)).toEqual(['site', '  third']);
  });

  it('says that there can be more in a folder when nothing was told of it in time', async () => {
    const { api, model } = await opened(), docs = `${ROOT}\\docs`;
    api.capped.add(docs);
    model.expand(node(model, 'docs')); await settle();
    expect(isLeaf(node(model, 'docs'))).toBe(false);
    expect([node(model, 'docs').expanded, node(model, 'docs').capped]).toEqual([true, true]);
    // Closing and opening it asks again, as with any other.
    api.capped.clear();
    model.toggle(node(model, 'docs')); model.toggle(node(model, 'docs')); await settle();
    expect(isLeaf(node(model, 'docs'))).toBe(true);
    expect(node(model, 'docs').expanded).toBe(false);
  });

  it('ends a read when its folder is closed or the person cancels', async () => {
    const { api, model } = await opened();
    const src = `${ROOT}\\src`;
    api.hold.add(src);
    model.expand(node(model, 'src'));
    expect(model.isReading(node(model, 'src'))).toBe(true);
    model.collapse(node(model, 'src'));
    expect(api.cancelled).toEqual([api.identities[1]]);
    expect(model.busy).toBe(false);
    model.expand(node(model, 'src'));
    expect(model.cancel()).toBe(true);
    expect(node(model, 'src').expanded).toBe(false);
    expect(api.cancelled).toHaveLength(2);
    expect(model.cancel()).toBe(false);
  });

  it('keeps an error on its folder and tries again when it is opened again', async () => {
    const { api, model } = await opened();
    const src = `${ROOT}\\src`;
    api.faults.set(src, new IpcFault('timeout'));
    model.expand(node(model, 'src')); await settle();
    expect(node(model, 'src').error).toBe('timeout');
    api.faults.clear();
    model.toggle(node(model, 'src')); model.toggle(node(model, 'src')); await settle();
    expect(node(model, 'src').error).toBeNull();
    expect(shown(model)).toContain('    app');
  });

  it('tries folders that could not be read again when a pane lists a folder of the same drive', async () => {
    const api = disk(), src = `${ROOT}\\src`, docs = `${ROOT}\\docs`;
    api.faults.set(ROOT, new IpcFault('timeout'));
    const { model } = await opened(api);
    expect(node(model, 'work').error).toBe('timeout');
    api.faults.clear();
    // Another drive says nothing about this one.
    model.listed('D:\\data', 'a/0'); await settle();
    expect(api.reads).toEqual([ROOT]);
    model.listed(`${src}\\app`, 'b/0'); await settle();
    expect(node(model, 'work').error).toBeNull();
    expect(shown(model)).toEqual(['work', '  docs', '  src']);
    // A folder that may not be read stays so: asking again would not help.
    api.faults.set(docs, new IpcFault('access_denied'));
    model.expand(node(model, 'docs')); await settle();
    const reads = api.reads.length;
    model.listed(`${src}\\app`, 'b/1'); await settle();
    expect(api.reads).toHaveLength(reads);
  });

  it('repeats a read that keeps failing only once in a while', async () => {
    const api = disk();
    api.faults.set(ROOT, new IpcFault('timeout'));
    const { model } = await opened(api);
    for (let listing = 0; listing < 5; listing++) { model.listed(`${ROOT}\\src`, `a/${listing}`); await settle(); }
    expect(api.reads).toHaveLength(2);
    vi.advanceTimersByTime(RETRY_PAUSE_MS);
    model.listed(`${ROOT}\\src`, 'a/5'); await settle();
    expect(api.reads).toHaveLength(3);
  });

  it('takes a folder that was deleted out of the one that shows it', async () => {
    const { api, model } = await opened();
    delete api.folders[`${ROOT}\\src`]; api.folders[ROOT] = ['docs'];
    model.expand(node(model, 'src')); await settle();
    expect(shown(model)).toEqual(['work', '  docs']);
  });

  it('leaves out names that cannot be opened by path and reports a limit', async () => {
    const api = new Disk({ [ROOT]: ['good', 'nul', 'trailing.', 'a:b'] });
    api.capped.add(ROOT);
    const { model } = await opened(api);
    expect(shown(model)).toEqual(['work', '  good']);
    expect(node(model, 'work').capped).toBe(true);
  });

  it('remembers the open folders of the projects shown last', async () => {
    const { api, model } = await opened();
    model.follow(`${ROOT}\\src\\app`); await settle();
    const before = shown(model), reads = api.reads.length;
    model.setRoot('C:\\other'); await settle();
    expect(shown(model)).toEqual(['other', '  deep']);
    model.setRoot(ROOT); await settle();
    expect(shown(model)).toEqual(before);
    expect(api.reads).toHaveLength(reads + 1);
  });

  it('forgets what is inside closed folders once it holds too many', async () => {
    const names = Array.from({ length: 10_000 }, (_, index) => `d${index}`);
    const tops = Array.from({ length: 6 }, (_, index) => `t${index}`);
    const { model } = await opened(new Disk({ [ROOT]: tops, ...Object.fromEntries(tops.map(top => [`${ROOT}\\${top}`, names])) }));
    for (const top of tops) { model.expand(node(model, top)); await settle(); model.collapse(node(model, top)); }
    const kept = tops.reduce((sum, top) => sum + (node(model, top).children?.length ?? 0), 0);
    expect(kept).toBeLessThan(MAX_TREE_NODES);
  });

  it('keeps two trees apart and ends each with its own close', async () => {
    const api = disk();
    const window = new FolderTreeModel('tree-window', api), pane = new FolderTreeModel('tree-pane-1', api);
    window.setRoot(ROOT); pane.setRoot('C:\\other'); await settle();
    expect(shown(window)).toEqual(['work', '  docs', '  src']);
    expect(shown(pane)).toEqual(['other', '  deep']);
    pane.dispose();
    expect(api.closed.map(identity => identity.treeId)).toEqual(['tree-pane-1']);
    expect(api.closed[0]!.generation).toBeGreaterThan(Math.max(...api.identities.map(identity => identity.generation)));
    window.refresh(); await settle();
    expect(shown(window)).toEqual(['work', '  docs', '  src']);
  });
});
