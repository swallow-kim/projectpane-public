import { useCallback, useEffect, useMemo, useState } from 'react';
import { readTrees, writeTrees } from './tree-storage';
import { TREE_MAX_WIDTH, TREE_MIN_WIDTH, type TreePanel, type TreePlacement } from '../../shared/projects-schema';

export const TREE_DEFAULT_WIDTH = 240;
function samePlace(a: TreePlacement, b: TreePlacement): boolean {
  return a.kind === 'window' ? b.kind === 'window' : b.kind === 'pane' && a.pane === b.pane;
}
export function treeAt(trees: readonly TreePanel[], place: TreePlacement): TreePanel | undefined {
  return trees.find(tree => samePlace(tree.placement, place));
}
/** Shows or hides the tree at `place`; the first time it is added there. The trees at other places stay as they are. */
export function toggleTree(trees: readonly TreePanel[], place: TreePlacement): readonly TreePanel[] {
  const shown = treeAt(trees, place);
  if (shown) return trees.map(tree => tree === shown ? { ...tree, visible: !tree.visible } : tree);
  const name = place.kind === 'window' ? 'tree-window' : `tree-pane-${place.pane}`;
  const id = trees.some(tree => tree.id === name) ? crypto.randomUUID() : name;
  return [...trees, { id, placement: place, visible: true, width: TREE_DEFAULT_WIDTH }];
}
export function resizeTree(trees: readonly TreePanel[], id: string, width: number): readonly TreePanel[] {
  const next = Math.max(TREE_MIN_WIDTH, Math.min(TREE_MAX_WIDTH, Math.round(width)));
  return trees.map(tree => tree.id === id && tree.width !== next ? { ...tree, width: next } : tree);
}

type Shown = { readonly projectId: string | null; readonly trees: readonly TreePanel[] };
/**
 * The open project's trees, at whatever place. They belong to the window, not to the saved workspace:
 * each project's are kept in the app's own view settings, like the column widths, so the project
 * files stay readable by 2.0.x and restoring a preset leaves the trees as they are.
 */
export function useFolderTrees() {
  const [{ projectId, trees }, setShown] = useState<Shown>({ projectId: null, trees: [] });
  /** `saved` are the trees 2.1.0 saved with the workspace; they count until the project has its own setting. */
  const restore = useCallback((id: string, saved?: readonly TreePanel[]) => setShown({ projectId: id, trees: readTrees(id) ?? saved ?? [] }), []);
  useEffect(() => { if (projectId !== null && trees.length) writeTrees(projectId, trees); }, [projectId, trees]);
  const toggle = useCallback((place: TreePlacement) => setShown(current => ({ ...current, trees: toggleTree(current.trees, place) })), []);
  const resize = useCallback((id: string, width: number) => setShown(current => ({ ...current, trees: resizeTree(current.trees, id, width) })), []);
  return useMemo(() => ({ trees, restore, toggle, resize }), [trees, restore, toggle, resize]);
}
