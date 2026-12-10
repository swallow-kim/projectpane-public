import { describe, expect, it } from 'vitest';
import { createPane, currentLocation, navigateTab, rememberPosition } from '../features/explorer/navigation';
import fixture from '../../tests/fixtures/projects/project-v2.json';
import { parseProject, snapshotWorkspace, restoreWorkspace, recoverWorkspace } from './projects';

// These tests cover the 100,000-row synthetic tab, which a pane has only when a test asks for it.
Reflect.set(globalThis, '__projectpaneTest', { syntheticTab: true });

describe('pure workspace conversion', () => {
  it('drops synthetic tabs and ephemeral state while preserving current location, scroll and focused entry', () => {
    const pane = createPane('C:\\Example\\before');
    const real = pane.tabs[1];
    const moved = navigateTab(real, 'C:\\Example\\after');
    const tab = { ...rememberPosition(moved, { ...currentLocation(moved).position,
      selected: new Set(['selected']), focusedId: 'selected', scrollId: 'row', scrollIndex: 4, scrollTop: 4 * 26 + 7 }), draft: 'unsaved draft' };
    const input = { layout: 4 as const, columns: 50, rows: 50, activePane: 0,
      panes: [{ tabs: [pane.tabs[0], tab], activeId: tab.id }, createPane(), createPane(), createPane()] };
    const saved = snapshotWorkspace('C:\\Example', input);
    const restored = restoreWorkspace('C:\\Example', saved.workspace);
    expect(saved.workspace.panes[0].tabs).toHaveLength(1);
    expect(saved.workspace.panes[0].tabs[0].path).toEqual({ kind: 'relative', value: 'after' });
    // The focused entry is kept so it is focused again on return; the selection is not.
    expect(saved.workspace.panes[0].tabs[0].scroll).toEqual({ entryId: 'row', index: 4, intraRowOffset: 7, focusId: 'selected' });
    expect(restored.panes[0].tabs[0]).toMatchObject({ source: 'real', cursor: 0, draft: 'C:\\Example\\after' });
    expect(restored.panes[0].tabs[0].history).toHaveLength(1);
    expect(currentLocation(restored.panes[0].tabs[0]).position.selected.size).toBe(0);
    expect(currentLocation(restored.panes[0].tabs[0]).position).toMatchObject({ focusedId: 'selected', anchorId: 'selected', scrollId: 'row', scrollIndex: 4 });
    expect(JSON.stringify(saved)).not.toContain('unsaved draft');
  });
  it('replaces synthetic-only panes with deterministic safe real tabs', () => {
    const panes = [0, 1, 2, 3].map(() => {
      const synthetic = createPane().tabs[0];
      return { tabs: [synthetic], activeId: synthetic.id };
    });
    const input = { layout: 1 as const, columns: 50, rows: 50, activePane: 0, panes };
    const saved = snapshotWorkspace('C:\\Example', input);
    expect(snapshotWorkspace('C:\\Example', input)).toEqual(saved);
    expect(saved.workspace.panes.every(p => p.tabs.length === 1 && p.tabs[0].path.kind === 'empty')).toBe(true);
    expect(saved.warnings).toContain('synthetic_tabs_omitted');
  });
});
describe('three-pane layout', () => {
  const geometry = { columns: 35, rows: 65, activePane: 2, panes: [0, 1, 2, 3].map(index => createPane(`C:\\Example\\pane-${index}`)) };
  it.each(['left', 'right'] as const)('round trips the tall pane on the %s with every pane, hidden ones included', tallSide => {
    const saved = snapshotWorkspace('C:\\Example', { ...geometry, layout: 3, tallSide });
    expect(saved.workspace).toMatchObject({ layout: 3, tallSide, columns: 35, rows: 65, activePane: 2 });
    expect(saved.workspace.panes.map(pane => pane.tabs[0].path.value)).toEqual(['pane-0', 'pane-1', 'pane-2', 'pane-3']);
    const restored = restoreWorkspace('C:\\Example', saved.workspace);
    expect(restored).toMatchObject({ layout: 3, tallSide, columns: 35, rows: 65, activePane: 2 });
    expect(restored.panes.map(pane => pane.tabs[0].draft)).toEqual([0, 1, 2, 3].map(index => `C:\\Example\\pane-${index}`));
  });
  it('writes the left side when the input names none and for the other layouts', () => {
    expect(snapshotWorkspace('C:\\Example', { ...geometry, layout: 3 }).workspace.tallSide).toBe('left');
    expect(snapshotWorkspace('C:\\Example', { ...geometry, layout: 2, activePane: 0 }).workspace.tallSide).toBe('left');
    expect(snapshotWorkspace('C:\\Example', { ...geometry, layout: 4, tallSide: 'right' }).workspace.tallSide).toBe('right');
  });
  it('restores a workspace saved before the side existed with the tall pane on the left', () => {
    const { tallSide: _tallSide, ...legacy } = fixture.preset;
    const restored = restoreWorkspace('C:\\Example', recoverWorkspace({ ...legacy, layout: 3 }).workspace);
    expect(restored).toMatchObject({ layout: 3, tallSide: 'left' });
  });
  it('refuses an active pane that the layout hides and recovery resets it', () => {
    expect(() => snapshotWorkspace('C:\\Example', { ...geometry, layout: 3, activePane: 3 })).toThrow('invalid_document');
    const recovered = recoverWorkspace({ ...fixture.preset, layout: 3, activePane: 3 });
    expect(recovered.workspace.activePane).toBe(0);
    expect(recovered.warnings).toEqual(['active_pane_reset']);
  });
});
describe('explicit recovery', () => {
  it('preserves original and warns for every repair', () => {
    const input = { ...fixture.preset, columns: 200, activePane: 9,
      panes: fixture.preset.panes.map((pane, index) => index === 0 ? { ...pane, activeTabId: 'missing' } : pane) };
    const before = JSON.stringify(input);
    const result = recoverWorkspace(input);
    expect(result.original).toEqual(input);
    expect(JSON.stringify(input)).toBe(before);
    expect(result.workspace).toEqual(parseProject(fixture).preset);
    expect(result.workspace.tallSide).toBe('left');
    expect(result.warnings).toEqual(['columns_reset', 'active_pane_reset', 'active_tab_reset']);
  });
  it('refuses ambiguous duplicate IDs', () => {
    const input = { ...fixture.preset, panes: fixture.preset.panes.map(pane => ({ ...pane, id: 'duplicate' })) };
    expect(() => recoverWorkspace(input)).toThrow('invalid_document');
  });
});
