import { describe, expect, it } from 'vitest';
import { workspaceSchema, type TreePanel } from '../../shared/projects-schema';
import { restoreWorkspace, snapshotWorkspace } from '../../shared/projects-state';
import { createPane } from '../explorer/navigation';
import { resizeTree, toggleTree, treeAt, TREE_DEFAULT_WIDTH } from './use-folder-trees';

const WINDOW = { kind: 'window' } as const, PANE = { kind: 'pane', pane: 2 } as const;
const root = 'C:\\work';
const save = (trees?: readonly TreePanel[]) => snapshotWorkspace(root, { layout: 2, columns: 50, rows: 50, activePane: 0, trees,
  panes: [0, 1, 2, 3].map(() => createPane(root)) }).workspace;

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
  it('are left out until there is one, so older versions can still read the project', () => {
    expect('trees' in save()).toBe(false);
    expect('trees' in save([])).toBe(false);
    expect(restoreWorkspace(root, save()).trees).toEqual([]);
  });
  it('come back as they were, also those at places the app does not draw yet', () => {
    const trees = toggleTree(toggleTree([], WINDOW), PANE);
    expect(restoreWorkspace(root, save(trees)).trees).toEqual(trees);
  });
  it('refuse shared ids, shared places, unknown places and other widths', () => {
    const tree = toggleTree([], WINDOW)[0]!, workspace = save();
    for (const trees of [[tree, tree], [tree, { ...tree, id: 'b' }], [{ ...tree, width: 159 }], [{ ...tree, width: 200.5 }],
      [{ ...tree, placement: { kind: 'pane', pane: 4 } }], [{ ...tree, placement: { kind: 'dock' } }], [{ ...tree, extra: 1 }], null]) {
      expect(workspaceSchema.safeParse({ ...workspace, trees }).success).toBe(false);
    }
  });
});
