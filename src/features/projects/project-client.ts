import type { Project, ProjectColor, Workspace } from '../../shared/projects';

/** `hasPreset` says whether a preset is saved; restoring or deleting one needs it. */
export type ProjectMetadata = Omit<Project, 'preset' | 'schemaVersion'> & { readonly hasPreset: boolean };
export type ProjectCreateOptions = {
  readonly color?: ProjectColor | null;
  /** Only for saving a recovered workspace as a new project: it becomes the first session, never a preset. */
  readonly workspace?: Workspace;
};
export type LoadedProject = {
  readonly project: ProjectMetadata;
  readonly workspace: Workspace;
  /** Where `workspace` comes from: a project that has no session yet opens as its preset. */
  readonly source?: 'session' | 'preset';
  readonly sessionRevision: number;
  readonly readOnly: boolean;
  readonly warnings: readonly string[];
};
export type ProjectList = {
  readonly projects: readonly ProjectMetadata[];
  readonly lastProjectId: string | null;
  readonly warnings: readonly string[];
};
/** UI-facing seam; only the IPC adapter knows backend request envelopes. */
export interface ProjectClient {
  list(): Promise<ProjectList>;
  reorder(expectedOrder: readonly string[], projectIds: readonly string[]): Promise<readonly string[]>;
  load(id: string, source: 'session' | 'preset'): Promise<LoadedProject>;
  /** Without a workspace the backend opens the project with a clean two-pane workspace at its root. */
  create(name: string, rootPath: string, options?: ProjectCreateOptions): Promise<LoadedProject>;
  edit(project: ProjectMetadata, name: string, rootPath: string): Promise<LoadedProject>;
  rename(project: ProjectMetadata, name: string): Promise<ProjectMetadata>;
  duplicate(project: ProjectMetadata, name: string): Promise<LoadedProject>;
  remove(project: ProjectMetadata): Promise<void>;
  savePreset(project: ProjectMetadata, workspace: Workspace): Promise<ProjectMetadata>;
  deletePreset(project: ProjectMetadata): Promise<ProjectMetadata>;
  setColor(project: ProjectMetadata, color: ProjectColor | null): Promise<ProjectMetadata>;
  saveSession(project: ProjectMetadata, revision: number, workspace: Workspace): Promise<number>;
}
