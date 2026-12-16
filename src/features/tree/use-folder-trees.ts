import { useCallback, useMemo, useState } from 'react';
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

/** The open project's trees, at whatever place: saved and restored together with its panes. */
export function useFolderTrees() {
  const [trees, setTrees] = useState<readonly TreePanel[]>([]);
  const toggle = useCallback((place: TreePlacement) => setTrees(current => toggleTree(current, place)), []);
  const resize = useCallback((id: string, width: number) => setTrees(current => resizeTree(current, id, width)), []);
  return useMemo(() => ({ trees, restore: setTrees, toggle, resize }), [trees, toggle, resize]);
}
