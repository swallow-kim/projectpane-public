import { projectSchema, snapshotWorkspace } from '../../shared/projects';
import { createPane } from '../explorer/navigation';
/** A project with a saved preset: its metadata fields plus the preset workspace. */
export function projectFixture() {
  const preset = snapshotWorkspace('C:\\Example', { layout: 4, columns: 50, rows: 50, activePane: 0,
    panes: [0, 1, 2, 3].map(() => createPane('C:\\Example')) }).workspace;
  const project = projectSchema.parse({ schemaVersion: 2, id: 'project-1', revision: 0, name: 'Example', rootPath: 'C:\\Example', preset, color: null });
  return { ...project, preset, hasPreset: true };
}
