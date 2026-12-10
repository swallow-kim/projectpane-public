import { expect, it, vi } from 'vitest';
import { createProjectClient, type ProjectInvoke } from './project-ipc-client';
import { projectFixture } from './project-test-fixture';
const project = projectFixture();
const { preset: workspace, schemaVersion: _schemaVersion, ...metadata } = project;
const loaded = { project: metadata, workspace, sessionRevision: 0, source: 'session', readOnly: false, warnings: [] };

it('uses the frozen request envelope and validates session revision replies', async () => {
  const invoke = vi.fn<ProjectInvoke>().mockResolvedValue({ projectId: project.id, projectRevision: 0, sessionRevision: 3 });
  const client = createProjectClient(invoke);
  expect(await client.saveSession(project, 2, workspace)).toBe(3);
  expect(invoke).toHaveBeenCalledExactlyOnceWith('save_project_session', { request: { projectId: project.id, expectedProjectRevision: 0, expectedSessionRevision: 2, workspace } });
});
it('rejects a mismatched project in a load response', async () => {
  const client = createProjectClient(vi.fn<ProjectInvoke>().mockResolvedValue(loaded));
  await expect(client.load('other', 'session')).rejects.toThrow('invalid_document');
});
it('preserves read-only recovery warnings from the backend', async () => {
  const client = createProjectClient(vi.fn<ProjectInvoke>().mockResolvedValue({ ...loaded, readOnly: true, warnings: [{ code: 'session_recovered_read_only', projectId: project.id }] }));
  expect(await client.load(project.id, 'session')).toMatchObject({ readOnly: true, warnings: ['session_recovered_read_only'] });
});
it('rejects stale session acknowledgements', async () => {
  const client = createProjectClient(vi.fn<ProjectInvoke>().mockResolvedValue({ projectId: project.id, projectRevision: 0, sessionRevision: 2 }));
  await expect(client.saveSession(project, 2, workspace)).rejects.toThrow('invalid_document');
});
it('converts IPC faults into stable error codes without untrusted text', async () => {
  const client = createProjectClient(vi.fn<ProjectInvoke>().mockRejectedValue({ code: 'revision_conflict' }));
  await expect(client.load(project.id, 'session')).rejects.toThrow('revision_conflict');
});

it('edits name and root with revision checking and validates the returned project', async () => {
  const invoke = vi.fn<ProjectInvoke>().mockResolvedValue({ ...loaded, project: { ...metadata, name: 'Edited', rootPath: 'D:\\New', revision: 1 } });
  const client = createProjectClient(invoke);
  expect((await client.edit(metadata, 'Edited', 'D:\\New')).project.rootPath).toBe('D:\\New');
  expect(invoke).toHaveBeenCalledExactlyOnceWith('edit_project', { request: { projectId: metadata.id, expectedRevision: metadata.revision, name: 'Edited', rootPath: 'D:\\New' } });
  invoke.mockResolvedValue({ ...loaded, project: { ...metadata, id: 'wrong' } });
  await expect(client.edit(metadata, 'Edited', 'D:\\New')).rejects.toThrow('invalid_document');
});
it('creates a clean project with only name and root, and sends a workspace only when one is given', async () => {
  const invoke = vi.fn<ProjectInvoke>().mockResolvedValue({ ...loaded, project: { ...metadata, hasPreset: false } });
  const client = createProjectClient(invoke);
  expect((await client.create('New', 'D:\\New')).project.hasPreset).toBe(false);
  expect(invoke).toHaveBeenLastCalledWith('create_project', { request: { name: 'New', rootPath: 'D:\\New' } });
  await client.create('Recovered', 'D:\\New', { workspace, color: 'teal' });
  expect(invoke).toHaveBeenLastCalledWith('create_project', { request: { name: 'Recovered', rootPath: 'D:\\New', color: 'teal', workspace } });
});
it('deletes a preset and sets a color with revision checking, and reports a missing preset by code', async () => {
  const invoke = vi.fn<ProjectInvoke>().mockResolvedValue({ ...metadata, revision: 1, hasPreset: false, color: 'violet' });
  const client = createProjectClient(invoke);
  expect(await client.deletePreset(metadata)).toMatchObject({ revision: 1, hasPreset: false });
  expect(invoke).toHaveBeenLastCalledWith('delete_project_preset', { request: { projectId: metadata.id, expectedRevision: metadata.revision } });
  expect((await client.setColor(metadata, 'violet')).color).toBe('violet');
  expect(invoke).toHaveBeenLastCalledWith('set_project_color', { request: { projectId: metadata.id, expectedRevision: metadata.revision, color: 'violet' } });
  await client.setColor(metadata, null);
  expect(invoke).toHaveBeenLastCalledWith('set_project_color', { request: { projectId: metadata.id, expectedRevision: metadata.revision, color: null } });
  invoke.mockRejectedValue({ code: 'no_preset' });
  await expect(client.deletePreset(metadata)).rejects.toThrow('no_preset');
  await expect(client.load(metadata.id, 'preset')).rejects.toThrow('no_preset');
});
it('requires the preset flag and a known color in project metadata', async () => {
  const { hasPreset: _hasPreset, ...flagless } = metadata;
  await expect(createProjectClient(vi.fn<ProjectInvoke>().mockResolvedValue({ ...loaded, project: flagless })).load(metadata.id, 'session')).rejects.toThrow('invalid_document');
  await expect(createProjectClient(vi.fn<ProjectInvoke>().mockResolvedValue({ ...loaded, project: { ...metadata, color: 'orange' } })).load(metadata.id, 'session')).rejects.toThrow('invalid_document');
});
it('rejects a relative project root before invoking the backend', async () => {
  const invoke = vi.fn<ProjectInvoke>();
  await expect(createProjectClient(invoke).edit(metadata, 'Edited', 'relative')).rejects.toThrow();
  expect(invoke).not.toHaveBeenCalled();
});

it('validates exact reorder request and acknowledgement without changing selected project', async () => {
  const invoke = vi.fn<ProjectInvoke>().mockResolvedValue({ projectIds: ['b', 'a'] });
  expect(await createProjectClient(invoke).reorder(['a', 'b'], ['b', 'a'])).toEqual(['b', 'a']);
  expect(invoke).toHaveBeenCalledExactlyOnceWith('reorder_projects', { request: { expectedOrder: ['a', 'b'], projectIds: ['b', 'a'] } });
  invoke.mockResolvedValue({ projectIds: ['a', 'b'] });
  await expect(createProjectClient(invoke).reorder(['a', 'b'], ['b', 'a'])).rejects.toThrow('invalid_document');
});
it('rejects duplicate, missing and unknown reorder ids before IPC', async () => {
  const invoke = vi.fn<ProjectInvoke>();
  const client = createProjectClient(invoke);
  for (const ids of [['a'], ['a', 'a'], ['a', 'c']]) await expect(client.reorder(['a', 'b'], ids)).rejects.toThrow('invalid_document');
  expect(invoke).not.toHaveBeenCalled();
});
