import { treePanelsSchema, type TreePanel } from '../../shared/projects-schema';

const storageKey = (projectId: string) => `projectpane.trees.v1.${projectId}`;

/** The trees kept for a project; null when there are none or they cannot be read. */
export function readTrees(projectId: string): readonly TreePanel[] | null {
  try {
    const parsed = treePanelsSchema.safeParse(JSON.parse(globalThis.localStorage.getItem(storageKey(projectId)) ?? 'null'));
    return parsed.success ? parsed.data : null;
  } catch { return null; }
}
export function writeTrees(projectId: string, trees: readonly TreePanel[]): void {
  try { globalThis.localStorage.setItem(storageKey(projectId), JSON.stringify(trees)); } catch { /* The trees stay usable when storage is unavailable. */ }
}
/** A copy of a project starts with the trees of the original. */
export function copyTrees(from: string, to: string): void {
  const trees = readTrees(from);
  if (trees) writeTrees(to, trees);
}
export function forgetTrees(projectId: string): void {
  try { globalThis.localStorage.removeItem(storageKey(projectId)); } catch { /* Nothing is stored then. */ }
}
