import type { Workspace } from '../../shared/projects';
import type { LoadedProject, ProjectClient, ProjectMetadata } from './project-client';
import { SessionWriter, type SaveStatus } from './session-writer';
const reorderError = '프로젝트 순서 저장을 확인하지 못했습니다. 다시 시도하여 저장된 순서를 확인하세요.';
const sessionSaveError = '세션을 저장하지 못했습니다. 다시 시도하세요.';
const noPresetError = '저장된 프리셋이 없습니다.';
export type ProjectState = {
  readonly available: boolean;
  readonly readOnly: boolean;
  readonly ready: boolean;
  readonly busy: boolean;
  /** A project switch is in progress: the screen still shows the project being left, unchanged and without input. */
  readonly switching?: boolean;
  readonly selected: ProjectMetadata | null;
  readonly projects: readonly ProjectMetadata[];
  readonly status: SaveStatus;
  readonly error: string | null;
  readonly warnings: readonly string[];
};
/**
 * How a switch shows the next project. `prepare` starts reading what it will
 * show while the current screen stays (and settles when it can be shown, or
 * when it stops waiting); `commit` runs the change of the screen as one update;
 * `abandon` undoes `prepare` when the switch does not happen.
 */
export type SwitchHold = {
  readonly prepare: (loaded: LoadedProject) => Promise<void>;
  readonly commit: (change: () => void) => void;
  readonly abandon: () => void;
};
const NO_HOLD: SwitchHold = { prepare: async () => {}, commit: change => change(), abandon: () => {} };
export class ProjectWorkspaceController {
  state: ProjectState = { available: false, readOnly: false, ready: false, busy: false, selected: null, projects: [], status: 'saved', error: null, warnings: [] };
  private reordering: Promise<void> | null = null;
  private retryCatalog = false;
  private writer: SessionWriter<Workspace> | null = null;
  private generation = 0;
  private disposed = false;
  private fingerprint = '';
  // The project on screen has no session.
  private isUnsaved = false;
  private workspace: Workspace | null = null;
  private ephemeral = false;
  // The project load that is running. Projects chosen meanwhile wait for it, and only the last one of them is loaded.
  private loading: Promise<unknown> = Promise.resolve();
  // `hold.prepare` ran for a switch that has neither been shown nor undone yet.
  private holding = false;
  private retryLoad: { readonly id: string; readonly source: 'session' | 'preset' } | null = null;
  constructor(readonly client: ProjectClient, readonly apply: (loaded: LoadedProject | null) => void, readonly notify: () => void,
    private readonly hold: SwitchHold = NO_HOLD) {}
  private update(patch: Partial<ProjectState>): void {
    if (this.disposed) return;
    this.state = { ...this.state, ...patch, ...(this.retryCatalog && patch.error === null ? { error: reorderError } : {}) }; this.notify();
  }
  private accept(loaded: LoadedProject, restore = true): void {
    this.writer?.dispose();
    const project = loaded.project;
    this.workspace = loaded.workspace;
    this.fingerprint = JSON.stringify(loaded.workspace);
    this.isUnsaved = loaded.sessionRevision === 0;
    this.writer = loaded.readOnly ? null : new SessionWriter((revision, workspace) => this.client.saveSession(project, revision, workspace), loaded.sessionRevision,
      (status) => {
        if (this.state.selected !== project) return;
        const error = status === 'error' ? sessionSaveError
          : status === 'saved' && this.state.error === sessionSaveError ? null : this.state.error;
        this.update({ status, error });
      });
    this.update({ selected: project, readOnly: loaded.readOnly, status: 'saved', warnings: loaded.warnings });
    if (restore) this.apply(loaded);
  }
  private async refreshList(): Promise<void> {
    const list = await this.client.list();
    this.update({ available: true, projects: list.projects, warnings: list.warnings });
  }
  async initialize(ephemeral: boolean): Promise<void> {
    this.ephemeral = ephemeral;
    const ticket = ++this.generation;
    this.update({ busy: true, error: null });
    try {
      const list = await this.client.list();
      if (ticket !== this.generation || this.disposed) return;
      this.update({ available: true, projects: list.projects, warnings: list.warnings });
      if (!ephemeral && list.lastProjectId) {
        const loaded = await this.client.load(list.lastProjectId, 'session');
        if (ticket !== this.generation || this.disposed) return;
        this.accept(loaded);
      }
    } catch (error) { this.failure(ticket, error); }
    finally { if (ticket === this.generation) this.update({ ready: true, busy: false }); }
  }
  private failure(ticket: number, error: unknown): void {
    if (ticket !== this.generation) return;
    const code = error instanceof Error ? error.message : String(error);
    this.update({ error: code.includes('no_preset') ? noPresetError : code.includes('revision_conflict') ? '다른 저장과 충돌했습니다. 현재 작업을 유지했습니다. 다시 불러오기 전에 변경을 확인하세요.' : '프로젝트 작업에 실패했습니다. 현재 작업을 유지했습니다. 다시 시도하세요.' });
  }
  /** Loads a project once the load before it is over; null when another choice was made by then. */
  private async loadNext(ticket: number, id: string, source: 'session' | 'preset'): Promise<LoadedProject | null> {
    while (true) {
      const before = this.loading;
      await before;
      if (ticket !== this.generation || this.disposed) return null;
      if (before === this.loading) break;
    }
    const load = this.client.load(id, source);
    this.loading = load.catch(() => { /* Told to the one who asked for it. */ });
    const loaded = await load;
    return ticket === this.generation && !this.disposed ? loaded : null;
  }
  /** Ends a switch in progress: the project on screen stays, with nothing in it read or restored again. */
  stay(): void {
    const selected = this.state.selected;
    if (!this.state.switching || !selected || this.disposed) return;
    const ticket = ++this.generation;
    if (this.holding) { this.holding = false; this.hold.abandon(); }
    this.update({ busy: false, switching: false });
    // Loading a project makes it the one the next start opens, so that is set back to this one.
    void this.loadNext(ticket, selected.id, 'session').catch(() => { /* Only the next start would open the other project. */ });
  }
  async select(id: string, source: 'session' | 'preset' = 'session'): Promise<void> {
    this.retryLoad = null;
    let loading = false;
    const ticket = ++this.generation;
    this.update({ busy: true, switching: true, error: null });
    try {
      await this.writer?.flush();
      if (ticket !== this.generation || this.disposed) return;
      loading = true;
      const loaded = await this.loadNext(ticket, id, source);
      if (!loaded) return;
      // The project being left stays on screen until the next one can be shown.
      this.holding = true;
      await this.hold.prepare(loaded);
      if (ticket !== this.generation || this.disposed) return;
      // Project tabs, layout and panes change together, in one frame.
      this.hold.commit(() => {
        this.holding = false;
        this.accept(loaded);
        if (source === 'preset') { this.fingerprint = ''; this.changed(loaded.workspace); }
        this.update({ busy: false, switching: false });
      });
    } catch (error) {
      // A missing preset stays missing: retrying that load cannot succeed.
      if (loading && ticket === this.generation && !(error instanceof Error && error.message.includes('no_preset'))) this.retryLoad = { id, source };
      this.failure(ticket, error);
    }
    finally {
      if (ticket === this.generation) {
        // A prepared switch that did not happen (this one, or an earlier one this one replaced) is undone.
        if (this.holding && !this.disposed) { this.holding = false; this.hold.abandon(); }
        this.update({ busy: false, switching: false });
      }
    }
  }
  /** `isReferredTo` when its tabs are named outside it, so that there has to be a session that has them. */
  changed(workspace: Workspace, isReferredTo = false): void {
    if (!this.writer || this.disposed) return;
    const fingerprint = JSON.stringify(workspace);
    if (fingerprint === this.fingerprint && !(isReferredTo && this.isUnsaved)) return;
    this.isUnsaved = false;
    this.workspace = workspace; this.fingerprint = fingerprint; this.writer.changed(workspace);
  }
  async mutate(action: (project: ProjectMetadata | null) => Promise<LoadedProject | ProjectMetadata | null>, clear = false): Promise<void> {
    if (this.state.busy) return;
    const ticket = ++this.generation;
    this.update({ busy: true, error: null });
    try {
      await this.writer?.flush();
      if (ticket !== this.generation || this.disposed) return;
      const result = await action(this.state.selected);
      if (ticket !== this.generation || this.disposed) return;
      if (result && 'workspace' in result) this.accept(result);
      else if (result) {
        const workspace = this.workspace;
        if (workspace) {
          const revision = this.writer?.savedRevision ?? 0;
          this.accept({ project: result, workspace, sessionRevision: revision, readOnly: false, warnings: [] }, false);
          this.fingerprint = '';
          this.changed(workspace);
          await this.writer?.flush();
        }
      } else if (clear) {
        this.writer?.dispose(); this.writer = null; this.fingerprint = '';
        this.update({ selected: null, readOnly: false, status: 'saved' }); this.apply(null);
      }
      await this.refreshList();
    } catch (error) { this.failure(ticket, error); }
    finally { if (ticket === this.generation) this.update({ busy: false }); }
  }
  reorder(ids: readonly string[]): Promise<void> {
    if (this.disposed || this.state.busy || !this.state.ready || this.state.readOnly) return Promise.resolve();
    const expected: readonly string[] = this.state.projects.map(project => project.id);
    const next = [...ids];
    if (next.length !== expected.length || new Set(next).size !== next.length || next.some(id => !expected.includes(id))) {
      this.update({ error: reorderError }); return Promise.resolve();
    }
    if (next.every((id, index) => id === expected[index])) return Promise.resolve();
    const ticket = ++this.generation;
    this.update({ busy: true, error: null });
    const work = (async () => {
      try {
        await this.writer?.flush();
        if (ticket !== this.generation || this.disposed) return;
        const saved = await this.client.reorder(expected, next);
        if (ticket !== this.generation || this.disposed) return;
        if (saved.length !== next.length || saved.some((id, index) => id !== next[index])) throw new Error('invalid_document');
        const byId = new Map<string, ProjectMetadata>(this.state.projects.map(project => [project.id, project]));
        this.retryCatalog = false;
        this.update({ projects: saved.map(id => byId.get(id)!), error: null });
      } catch {
        if (ticket === this.generation && !this.disposed) {
          // A lost acknowledgement may follow a successful write. Retry reads back
          // the saved catalog; it never blindly sends the move a second time.
          this.retryCatalog = true; this.update({ error: reorderError });
        }
      } finally { if (ticket === this.generation) this.update({ busy: false }); }
    })();
    this.reordering = work;
    void work.finally(() => { if (this.reordering === work) this.reordering = null; });
    return work;
  }
  async retry(): Promise<void> {
    if (this.state.busy) return;
    if (this.retryCatalog) {
      this.update({ busy: true, error: null });
      try { await this.refreshList(); this.retryCatalog = false; this.update({ error: null }); }
      catch { this.update({ error: reorderError }); }
      finally { this.update({ busy: false }); }
      return;
    }
    if (this.retryLoad) return this.select(this.retryLoad.id, this.retryLoad.source);
    if (!this.writer) return this.initialize(this.ephemeral);
    this.update({ error: null });
    try { await this.writer.flush(); } catch (error) { this.failure(this.generation, error); }
  }
  async closeWithin(milliseconds: number): Promise<boolean> {
    const started = performance.now();
    if (this.reordering) {
      let timer: ReturnType<typeof setTimeout> | undefined;
      const completed = await Promise.race([this.reordering.then(() => true), new Promise<boolean>(resolve => { timer = setTimeout(() => resolve(false), milliseconds); })]);
      clearTimeout(timer);
      if (!completed) return false;
    }
    if (this.retryCatalog) return false;
    return this.writer ? this.writer.flushWithin(Math.max(1, milliseconds - (performance.now() - started))) : true;
  }
  dispose(): void { this.disposed = true; ++this.generation; this.writer?.dispose(); }
}
