import type { TabView } from './navigation';

/** The sort key of each column, in column order. */
export const COLUMN_SORT: readonly TabView['sort'][] = ['name', 'type', 'size', 'modified'];

/** A column title sorts its column ascending; on the sorted column it flips the direction. */
export function sortByColumn(view: TabView, key: TabView['sort']): TabView {
  return { ...view, sort: key, direction: view.sort === key && view.direction === 'asc' ? 'desc' : 'asc' };
}

/** The `aria-sort` value of a column: set on the sorted column only. */
export function columnSortState(view: TabView, key: TabView['sort']): 'ascending' | 'descending' | undefined {
  if (view.sort !== key) return undefined;
  return view.direction === 'asc' ? 'ascending' : 'descending';
}
