import { expect, it, vi } from 'vitest';
import { PROJECT_COLORS } from '../../shared/projects';
import { projectCreateOptions, projectDraft } from './project-actions';
import { createProjectClient, type ProjectInvoke } from './project-ipc-client';
import { projectFixture } from './project-test-fixture';

const { preset: workspace, schemaVersion: _schemaVersion, ...metadata } = projectFixture();
const loaded = (color: string | null) => ({ project: { ...metadata, hasPreset: false, color }, workspace, sessionRevision: 0, source: 'preset', readOnly: false, warnings: [] });

it('a create draft carries the chosen color, and edit and duplicate drafts carry none', () => {
  expect(projectDraft('create', '  New  ', ' D:\\New ', 'violet')).toEqual({ name: 'New', rootPath: 'D:\\New', color: 'violet' });
  expect(projectDraft('create', 'New', 'D:\\New', null)).toEqual({ name: 'New', rootPath: 'D:\\New', color: null });
  for (const action of ['edit', 'duplicate'] as const) {
    const draft = projectDraft(action, ' Copy ', ' D:\\New ', 'violet');
    expect(draft).toEqual({ name: 'Copy', rootPath: 'D:\\New' });
    expect('color' in draft).toBe(false);
  }
});

it('a chosen color goes with the create request and the Windows accent sends none', () => {
  for (const color of PROJECT_COLORS) expect(projectCreateOptions({ name: 'New', rootPath: 'D:\\New', color })).toEqual({ color });
  expect(projectCreateOptions({ name: 'New', rootPath: 'D:\\New', color: null })).toEqual({});
  expect(projectCreateOptions({ name: 'New', rootPath: 'D:\\New' })).toEqual({});
});

it('creating with a draft sends one create request that holds the color', async () => {
  const invoke = vi.fn<ProjectInvoke>().mockResolvedValue(loaded('green'));
  const client = createProjectClient(invoke);
  const draft = projectDraft('create', 'New', 'D:\\New', 'green');
  const created = await client.create(draft.name, draft.rootPath, projectCreateOptions(draft));
  expect(created.project.color).toBe('green');
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(invoke).toHaveBeenLastCalledWith('create_project', { request: { name: 'New', rootPath: 'D:\\New', color: 'green' } });

  invoke.mockResolvedValue(loaded(null));
  const plain = projectDraft('create', 'New', 'D:\\New', null);
  await client.create(plain.name, plain.rootPath, projectCreateOptions(plain));
  expect(invoke).toHaveBeenLastCalledWith('create_project', { request: { name: 'New', rootPath: 'D:\\New' } });
});
