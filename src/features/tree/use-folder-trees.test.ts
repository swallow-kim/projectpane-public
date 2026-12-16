import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { workspaceSchema } from '../../shared/projects-schema';
import { restoreWorkspace, snapshotWorkspace } from '../../shared/projects-state';
import { createPane } from '../explorer/navigation';
import { copyTrees, forgetTrees, readTrees, writeTrees } from './tree-storage';
import { resizeTree, toggleTree, treeAt, TREE_DEFAULT_WIDTH } from './use-folder-trees';

const WINDOW = { kind: 'window' } as const, PANE = { kind: 'pane', pane: 2 } as const;
const root = 'C:\\work';
const workspace = snapshotWorkspace(root, { layout: 2, columns: 50, rows: 50, activePane: 0, panes: [0, 1, 2, 3].map(() => createPane(root)) }).workspace;

describe('the trees of a window', () => {
  it('has none at first, adds one when it is shown and keeps it when it is hidden', () => {
    const shown = toggleTree([], WINDOW);
    expect(shown).toEqual([{ id: 'tree-window', placement: WINDOW, visible: true, width: TREE_DEFAULT_WIDTH }]);
    const hidden = toggleTree(resizeTree(shown, 'tree-window', 333.4), WINDOW);
    expect(hidden).toEqual([{ id: 'tree-window', placement: WINDOW, visible: false, width: 333 }]);
    expect(toggleTree(hidden, WINDOW)[0]).toMatchObject({ visible: true, width: 333 });
  });
  it('keeps one tree for each place, each changed on its own', () => {
    const trees = toggleTree(toggleTree([], WINDOW), PANE);
    expect(trees.map(tree => tree.id)).toEqual(['tree-window', 'tree-pane-2']);
    expect(treeAt(resizeTree(trees, 'tree-pane-2', 9000), PANE)?.width).toBe(600);
    expect(treeAt(resizeTree(trees, 'tree-pane-2', 1), PANE)?.width).toBe(160);
    expect(treeAt(toggleTree(trees, PANE), WINDOW)?.visible).toBe(true);
  });
  it('never gives two trees one id', () => {
    const trees = toggleTree([{ id: 'tree-window', placement: PANE, visible: true, width: 200 }], WINDOW);
    expect(new Set(trees.map(tree => tree.id)).size).toBe(2);
  });
});

describe('saved trees', () => {
  const stored = new Map<string, string>();
  beforeEach(() => {
    stored.clear();
    vi.stubGlobal('localStorage', { getItem: (key: string) => stored.get(key) ?? null, setItem: (key: string, value: string) => { stored.set(key, value); }, removeItem: (key: string) => { stored.delete(key); } });
  });
  afterEach(() => { vi.unstubAllGlobals(); });
  const trees = toggleTree(toggleTree([], WINDOW), PANE);

  it('are kept for each project apart from its files, also those at places the app does not draw yet', () => {
    expect(readTrees('alpha')).toBeNull();
    writeTrees('alpha', trees);
    expect(readTrees('alpha')).toEqual(trees);
    expect(readTrees('beta')).toBeNull();
    copyTrees('alpha', 'copy'); copyTrees('beta', 'other');
    expect(readTrees('copy')).toEqual(trees);
    expect(readTrees('other')).toBeNull();
    forgetTrees('alpha');
    expect(readTrees('alpha')).toBeNull();
  });
  it('are never part of a workspace, which 2.0.x could not read then', () => {
    const opened = restoreWorkspace(root, { ...workspace, trees });
    expect('trees' in snapshotWorkspace(root, opened).workspace).toBe(false);
  });
  it('refuse shared ids, shared places, unknown places and other widths', () => {
    const tree = trees[0]!;
    expect(workspaceSchema.safeParse({ ...workspace, trees }).success).toBe(true);
    for (const bad of [[tree, tree], [tree, { ...tree, id: 'b' }], [{ ...tree, width: 159 }], [{ ...tree, width: 200.5 }],
      [{ ...tree, placement: { kind: 'pane', pane: 4 } }], [{ ...tree, placement: { kind: 'dock' } }], [{ ...tree, extra: 1 }]]) {
      expect(workspaceSchema.safeParse({ ...workspace, trees: bad }).success).toBe(false);
      writeTrees('alpha', bad as never);
      expect(readTrees('alpha')).toBeNull();
    }
    stored.set([...stored.keys()][0]!, '{');
    expect(readTrees('alpha')).toBeNull();
  });
  it('do no harm when storage is unavailable', () => {
    vi.stubGlobal('localStorage', undefined);
    writeTrees('alpha', trees); copyTrees('alpha', 'copy'); forgetTrees('alpha');
    expect(readTrees('alpha')).toBeNull();
  });
});
