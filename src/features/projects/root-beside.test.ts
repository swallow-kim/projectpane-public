import { beforeEach, expect, it, vi } from 'vitest';
import { areRootsStored, copyRootBeside, forgetRootBeside, rootBeside, storeRootsAgain, writeRootBeside } from './root-beside';
import { writeHomeRoot } from './home-root';

const features = vi.hoisted(() => ({ REMOTE_SERVERS: true }));
vi.mock('../../shared/features', () => features);

const ROOT = 'sftp://test-server/srv/site', DRIVE = 'C:\\';
const at = (id: string, rootPath = DRIVE) => ({ id, rootPath });
const stored = new Map<string, string>();
let isFull = false;
const change = (run: () => void) => { if (isFull) throw new Error('full'); run(); };
beforeEach(() => {
  stored.clear(); isFull = false;
  vi.stubGlobal('localStorage', { getItem: (key: string) => stored.get(key) ?? null, setItem: (key: string, value: string) => change(() => stored.set(key, value)), removeItem: (key: string) => change(() => stored.delete(key)) });
});

it('a project has one root: a folder of this PC, This PC or a folder on a server', () => {
  const project = at('one');
  expect(rootBeside(project)).toEqual({});
  writeRootBeside(project, { homeRoot: true });
  expect([rootBeside(project), [...stored.keys()]]).toEqual([{ homeRoot: true }, ['projectpane.homeRoot.v1.one']]);
  writeRootBeside(project, { homeRoot: false, remoteRoot: ROOT });
  expect([rootBeside(project), [...stored.keys()]]).toEqual([{ remoteRoot: ROOT }, ['projectpane.remoteRoot.v1.one']]);
  writeRootBeside(project, { homeRoot: true });
  expect([rootBeside(project), [...stored.keys()]]).toEqual([{ homeRoot: true }, ['projectpane.homeRoot.v1.one']]);
  writeRootBeside(project, {});
  expect([rootBeside(project), stored.size]).toEqual([{}, 0]);
});

it('a copy has the root that counts, and not what an older version has left behind', () => {
  const from = at('from');
  const copies = (id: string, original: ReturnType<typeof at>) => { const copy = at(id, original.rootPath); copyRootBeside(original, copy); return rootBeside(copy); };
  expect(copies('plain', from)).toEqual({});
  writeRootBeside(from, { remoteRoot: ROOT });
  expect(copies('there', from)).toEqual({ remoteRoot: ROOT });
  // That version has given the project a folder of this PC.
  expect(copies('moved', at('from', 'D:\\Work'))).toEqual({});
  // It knows This PC as a root, and not the server.
  writeHomeRoot('from', true);
  expect(copies('here', from)).toEqual({ homeRoot: true });
  expect([...stored.keys()].filter(key => /\.(moved|here)$/.test(key))).toEqual(['projectpane.homeRoot.v1.here']);
});

it('goes away with the project', () => {
  for (const root of [{ homeRoot: true }, { remoteRoot: ROOT }]) {
    writeRootBeside(at('gone'), root);
    forgetRootBeside(at('gone'));
    expect([rootBeside(at('gone')), stored.size]).toEqual([{}, 0]);
  }
});

it('says when a root could not be stored, and stores it with the next try', () => {
  writeRootBeside(at('full'), { remoteRoot: 'sftp://test-server/old' });
  isFull = true;
  writeRootBeside(at('full'), { remoteRoot: ROOT });
  writeRootBeside(at('home'), { homeRoot: true });
  // They count as long as the app runs.
  expect([rootBeside(at('full')), rootBeside(at('home')), areRootsStored()]).toEqual([{ remoteRoot: ROOT }, { homeRoot: true }, false]);
  storeRootsAgain();
  expect(areRootsStored()).toBe(false);
  // Nobody needs that of a project that is gone.
  forgetRootBeside(at('home'));
  isFull = false;
  storeRootsAgain();
  expect(areRootsStored()).toBe(true);
  expect(stored).toEqual(new Map([['projectpane.remoteRoot.v1.full', JSON.stringify({ root: ROOT, fileRoot: DRIVE })]]));
});

it('leaves a folder on a server alone while servers are hidden', () => {
  writeRootBeside(at('hidden'), { remoteRoot: ROOT });
  features.REMOTE_SERVERS = false;
  expect(rootBeside(at('hidden'))).toEqual({});
  writeRootBeside(at('hidden'), {});
  forgetRootBeside(at('hidden'));
  features.REMOTE_SERVERS = true;
  expect(rootBeside(at('hidden'))).toEqual({ remoteRoot: ROOT });
});
