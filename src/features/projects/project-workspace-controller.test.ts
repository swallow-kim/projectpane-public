import { deferred } from './test-deferred';
import { expect, it, vi } from 'vitest';
import { projectFixture } from './project-test-fixture';
import { ProjectWorkspaceController } from './project-workspace-controller';
import type { LoadedProject, ProjectClient } from './project-client';

function fixture() {
  const project = projectFixture();
  const loaded: LoadedProject = { project, workspace: project.preset, sessionRevision: 0, readOnly: false, warnings: [] };
  const client: ProjectClient = {
    reorder: vi.fn(async (_before, ids) => ids),
    list: vi.fn(async () => ({ projects: [project], lastProjectId: project.id, warnings: [] })),
    load: vi.fn(async () => loaded), create: vi.fn(async () => loaded),
    edit: vi.fn(async () => loaded), rename: vi.fn(async () => project), duplicate: vi.fn(async () => loaded), remove: vi.fn(async () => {}),
    savePreset: vi.fn(async () => project), deletePreset: vi.fn(async () => project), setColor: vi.fn(async () => project), saveSession: vi.fn(async (_project, revision) => revision + 1),
  };
  const apply = vi.fn();
  return { project, loaded, client, apply, controller: new ProjectWorkspaceController(client, apply, () => {}) };
}
it('loads the initial last project before marking panes ready', async () => {
  const { controller, apply, loaded } = fixture();
  await controller.initialize(false);
  expect(apply).toHaveBeenCalledExactlyOnceWith(loaded);
  expect(controller.state.ready).toBe(true);
});
it('keeps folder startup ephemeral without loading or saving the last project', async () => {
  const { controller, client, apply, loaded } = fixture();
  await controller.initialize(true);
  controller.changed(loaded.workspace);
  expect(client.load).not.toHaveBeenCalled();
  expect(client.saveSession).not.toHaveBeenCalled();
  expect(apply).not.toHaveBeenCalled();
  expect(controller.state.ready).toBe(true);
  controller.dispose();
});
it('writes a session that something else refers to, once', async () => {
  const { controller, client, loaded } = fixture();
  await controller.initialize(false);
  await controller.select(loaded.project.id);
  controller.changed(loaded.workspace);
  await controller.closeWithin(1000);
  expect(client.saveSession).not.toHaveBeenCalled();
  controller.changed(loaded.workspace, true);
  controller.changed(loaded.workspace, true);
  await controller.closeWithin(1000);
  controller.changed(loaded.workspace, true);
  await controller.closeWithin(1000);
  expect(client.saveSession).toHaveBeenCalledExactlyOnceWith(loaded.project, 0, loaded.workspace);
  // There is one already.
  vi.mocked(client.load).mockResolvedValue({ ...loaded, sessionRevision: 4 });
  await controller.select(loaded.project.id);
  controller.changed(loaded.workspace, true);
  await controller.closeWithin(1000);
  expect(client.saveSession).toHaveBeenCalledTimes(1);
  controller.dispose();
});
it('flushes dirty state before loading another project', async () => {
  const { controller, client, loaded } = fixture();
  await controller.initialize(false);
  const pending = deferred<number>();
  client.saveSession = vi.fn(() => pending.promise);
  controller.changed(loaded.workspace);
  const selecting = controller.select('another');
  expect(client.load).toHaveBeenCalledTimes(1);
  pending.resolve(1);
  await selecting;
  expect(client.load).toHaveBeenCalledTimes(2);
  controller.dispose();
});
it('stays on the project on screen without restoring it when a switch is called off', async () => {
  const { project, loaded, client, apply } = fixture();
  const hold = { prepare: vi.fn(() => new Promise<void>(() => {})), commit: vi.fn((change: () => void) => change()), abandon: vi.fn() };
  const controller = new ProjectWorkspaceController(client, apply, () => {}, hold);
  await controller.initialize(false);
  controller.stay();
  expect(client.load).toHaveBeenCalledTimes(1);
  // Called off while the other project is loading, and while its panes are read ahead.
  const pending = deferred<LoadedProject>();
  vi.mocked(client.load).mockReturnValueOnce(pending.promise);
  const loading = controller.select('another');
  await vi.waitFor(() => expect(client.load).toHaveBeenCalledTimes(2));
  controller.stay(); pending.resolve(loaded); await loading;
  expect(hold.prepare).not.toHaveBeenCalled();
  void controller.select('another');
  await vi.waitFor(() => expect(hold.prepare).toHaveBeenCalledTimes(1));
  controller.stay();
  expect(hold.abandon).toHaveBeenCalledTimes(1);
  expect(apply).toHaveBeenCalledTimes(1);
  expect(controller.state).toMatchObject({ selected: project, busy: false, switching: false, error: null });
  // The next start opens the project that stayed.
  await vi.waitFor(() => expect(client.load).toHaveBeenLastCalledWith(project.id, 'session'));
  controller.dispose();
});
it('ignores an older project load after a newer selection', async () => {
  const { controller, client, loaded, apply } = fixture();
  await controller.initialize(true);
  const older = deferred<LoadedProject>();
  client.load = vi.fn().mockReturnValueOnce(older.promise).mockResolvedValueOnce(loaded);
  const first = controller.select('old');
  await vi.waitFor(() => expect(client.load).toHaveBeenCalledTimes(1));
  // Chosen while the first one loads: only the last of them is loaded, and not before the first is over.
  const passed = controller.select('passed'), last = controller.select('new');
  await new Promise(resolve => setTimeout(resolve));
  expect(client.load).toHaveBeenCalledTimes(1);
  older.resolve(loaded);
  await Promise.all([first, passed, last]);
  expect(vi.mocked(client.load).mock.calls.map(([id]) => id)).toEqual(['old', 'new']);
  expect(apply).toHaveBeenCalledTimes(1);
  controller.dispose();
});



it('preserves the current workspace when a metadata revision changes', async () => {
  const { controller, client, loaded, project, apply } = fixture();
  await controller.initialize(false);
  const current = { ...loaded.workspace, columns: 70 };
  controller.changed(current);
  await controller.mutate(async () => ({ ...project, name: 'Renamed', revision: 1 }));
  expect(apply).toHaveBeenCalledTimes(1);
  expect(client.saveSession).toHaveBeenLastCalledWith(expect.objectContaining({ revision: 1 }), 1, current);
  controller.dispose();
});
it('reflects a saved and a deleted preset in the selected project and the list without reloading the workspace', async () => {
  const { controller, client, project, apply } = fixture();
  await controller.initialize(false);
  const without = { ...project, hasPreset: false, revision: 1 }, saved = { ...project, hasPreset: true, revision: 2 };
  client.list = vi.fn(async () => ({ projects: [without], lastProjectId: project.id, warnings: [] }));
  await controller.mutate(current => client.deletePreset(current!).then(() => without));
  expect(controller.state.selected).toEqual(without);
  expect(controller.state.projects).toEqual([without]);
  client.list = vi.fn(async () => ({ projects: [saved], lastProjectId: project.id, warnings: [] }));
  await controller.mutate(async () => saved);
  expect(controller.state.selected).toEqual(saved);
  expect(controller.state.projects).toEqual([saved]);
  expect(apply).toHaveBeenCalledTimes(1);
  controller.dispose();
});
it('says no preset is saved when restoring one fails for that reason and does not offer a retry of it', async () => {
  const { controller, client, loaded, apply } = fixture();
  await controller.initialize(false);
  client.load = vi.fn().mockRejectedValueOnce(new Error('no_preset')).mockResolvedValue(loaded);
  await controller.select('project-1', 'preset');
  expect(controller.state.error).toBe('저장된 프리셋이 없습니다.');
  expect(apply).toHaveBeenCalledTimes(1);
  await controller.retry();
  expect(client.load).toHaveBeenCalledTimes(1);
  controller.dispose();
});
it('blocks automatic writes to a recovered project', async () => {
  const { controller, client, loaded } = fixture();
  client.load = vi.fn(async () => ({ ...loaded, readOnly: true }));
  await controller.initialize(false);
  controller.changed({ ...loaded.workspace, columns: 70 });
  await controller.closeWithin(100);
  expect(client.saveSession).not.toHaveBeenCalled();
  expect(controller.state.readOnly).toBe(true);
  controller.dispose();
});


it('retries a failed project load without discarding the current workspace', async () => {
  const { controller, client, loaded } = fixture();
  await controller.initialize(false);
  client.load = vi.fn().mockRejectedValueOnce(new Error('busy')).mockResolvedValueOnce(loaded);
  await controller.select('project-1');
  await controller.retry();
  expect(client.load).toHaveBeenCalledTimes(2);
  expect(controller.state.error).toBeNull();
  controller.dispose();
});

it('clears a failed autosave alert after a later automatic save succeeds', async () => {
  vi.useFakeTimers();
  const { controller, client, loaded } = fixture();
  try {
    client.saveSession = vi.fn().mockRejectedValueOnce(new Error('io_error')).mockResolvedValue(1);
    await controller.initialize(false);
    controller.changed({ ...loaded.workspace, columns: 60 });
    await vi.advanceTimersByTimeAsync(750);
    expect(controller.state.status).toBe('error');
    expect(controller.state.error).not.toBeNull();
    controller.changed({ ...loaded.workspace, columns: 70 });
    await vi.advanceTimersByTimeAsync(750);
    expect(controller.state.status).toBe('saved');
    expect(controller.state.error).toBeNull();
  } finally { controller.dispose(); vi.useRealTimers(); }
});

it('does not hide an unrelated project load failure when autosave succeeds', async () => {
  const { controller, client, loaded } = fixture();
  await controller.initialize(false);
  client.load = vi.fn().mockRejectedValue(new Error('not_found'));
  await controller.select('missing');
  const error = controller.state.error;
  controller.changed({ ...loaded.workspace, columns: 60 });
  expect(await controller.closeWithin(100)).toBe(true);
  expect(controller.state.error).toBe(error);
  expect(error).not.toBeNull();
  controller.dispose();
});

it('flushes the old-root session before accepting an edited root and uses new metadata for future saves', async () => {
  const { controller, client, loaded } = fixture();
  await controller.initialize(false);
  const pending = deferred<number>();
  client.saveSession = vi.fn(() => pending.promise);
  controller.changed({ ...loaded.workspace, columns: 61 });
  const edited = { ...loaded, project: { ...loaded.project, rootPath: 'D:\\New', revision: 1 }, sessionRevision: 2 };
  client.edit = vi.fn(async () => edited);
  const editing = controller.mutate(project => client.edit(project!, 'Edited', 'D:\\New'));
  await Promise.resolve();
  expect(client.edit).not.toHaveBeenCalled();
  expect(controller.state.selected?.rootPath).toBe(loaded.project.rootPath);
  pending.resolve(1);
  await editing;
  expect(controller.state.selected).toEqual(edited.project);
  client.saveSession = vi.fn(async (_project, revision) => revision + 1);
  controller.changed({ ...edited.workspace, columns: 62 });
  await controller.closeWithin(100);
  expect(client.saveSession).toHaveBeenCalledWith(edited.project, 2, expect.anything());
  controller.dispose();
});
it('keeps the project being left selected until the next one is prepared, then shows it in one commit', async () => {
  const { client, apply, loaded } = fixture();
  const ready = deferred<void>();
  const order: string[] = [];
  const hold = { prepare: vi.fn(() => { order.push('prepare'); return ready.promise; }), abandon: vi.fn(),
    commit: vi.fn((change: () => void) => { order.push('commit'); change(); order.push('committed'); }) };
  const controller = new ProjectWorkspaceController(client, loaded => { order.push('apply'); apply(loaded); }, () => {}, hold);
  await controller.initialize(true);
  const selecting = controller.select(loaded.project.id);
  await vi.waitFor(() => expect(hold.prepare).toHaveBeenCalledExactlyOnceWith(loaded));
  // Still the screen being left: nothing selected yet, nothing applied, input held.
  expect(controller.state).toMatchObject({ selected: null, busy: true, switching: true });
  expect(apply).not.toHaveBeenCalled();
  ready.resolve();
  await selecting;
  expect(order).toEqual(['prepare', 'commit', 'apply', 'committed']);
  expect(controller.state).toMatchObject({ selected: loaded.project, busy: false, switching: false });
  expect(hold.abandon).not.toHaveBeenCalled();
  controller.dispose();
});
it('undoes a prepared switch that a failing newer selection replaced', async () => {
  const { client, loaded } = fixture();
  const ready = deferred<void>();
  const hold = { prepare: vi.fn(() => ready.promise), abandon: vi.fn(), commit: vi.fn((change: () => void) => change()) };
  const controller = new ProjectWorkspaceController(client, () => {}, () => {}, hold);
  await controller.initialize(true);
  const first = controller.select(loaded.project.id);
  await vi.waitFor(() => expect(hold.prepare).toHaveBeenCalledOnce());
  client.load = vi.fn(async () => { throw new Error('io_error'); });
  await controller.select('other');
  ready.resolve();
  await first;
  expect(hold.commit).not.toHaveBeenCalled();
  expect(hold.abandon).toHaveBeenCalledOnce();
  expect(controller.state).toMatchObject({ busy: false, switching: false, selected: null });
  controller.dispose();
});
