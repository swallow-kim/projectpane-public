import { describe, expect, it } from 'vitest';
import { COLUMN_SORT, columnSortState, sortByColumn } from './column-sort';
import type { TabView } from './navigation';

const view: TabView = { sort: 'name', direction: 'asc', foldersFirst: false, filter: 'keep' };

describe('sorting by a column title', () => {
  it('names each column by its sort key', () => {
    expect(COLUMN_SORT).toEqual(['name', 'type', 'size', 'modified']);
  });

  it('sorts a new column ascending and flips the sorted one, keeping the rest of the view', () => {
    expect(sortByColumn(view, 'size')).toEqual({ ...view, sort: 'size', direction: 'asc' });
    expect(sortByColumn({ ...view, direction: 'desc' }, 'modified')).toEqual({ ...view, sort: 'modified', direction: 'asc' });
    expect(sortByColumn(view, 'name')).toEqual({ ...view, direction: 'desc' });
    expect(sortByColumn({ ...view, direction: 'desc' }, 'name')).toEqual(view);
  });

  it('marks only the sorted column', () => {
    expect(columnSortState(view, 'name')).toBe('ascending');
    expect(columnSortState({ ...view, direction: 'desc' }, 'name')).toBe('descending');
    expect(columnSortState(view, 'type')).toBeUndefined();
  });
});
