import { projectErrorText } from './project-error-text';
import { t, useLanguage } from '../../shared/i18n';
import { useCallback, useEffect, useRef, useState } from 'react';
import { flushSync } from 'react-dom';
import { copyTrees, forgetTrees } from '../tree/tree-storage';
import { copyHomeRoot, forgetHomeRoot, homeWorkspace, readHomeRoot, writeHomeRoot } from './home-root';
import { copyRemoteRoot, forgetRemoteRoot, readRemoteRoot, tabsAtRoot, writeRemoteRoot } from './remote-root';
import { copyRemoteTabs, forgetRemoteTabs, saveRemoteTabs } from '../remote/remote-tabs';
import { desktop } from '../../shared/ipc';
import type { StartupConfig } from '../../shared/startup';
import type { LoadedProject } from './project-client';
import type { CapturedWorkspace } from './workspace-adapter';
import { createProjectClient } from './project-ipc-client';
import { ProjectWorkspaceController, type SwitchHold } from './project-workspace-controller';
import { projectCreateOptions, type ProjectSummary, type ProjectToolbarProps } from './project-actions';
import { closesWithoutSaving, listenForProjectClose } from './project-close';

const client = createProjectClient();
/** A root that the project file cannot name. */
function rootBeside({ id, rootPath }: { readonly id: string; readonly rootPath: string }): Pick<ProjectSummary, 'homeRoot' | 'remoteRoot'> {
  if (readHomeRoot(id)) return { homeRoot: true };
  const remoteRoot = readRemoteRoot(id, rootPath);
  return remoteRoot === null ? {} : { remoteRoot };
}
export function useProjectWorkspace(startup: StartupConfig, snapshot: (root: string) => CapturedWorkspace | null,
  apply: (loaded: LoadedProject | null) => void, beforeClose: (milliseconds: number) => Promise<boolean> = async () => true,
  hold?: Omit<SwitchHold, 'commit'>) {
  useLanguage();
  const latest = useRef({ snapshot, apply, beforeClose, hold });
  latest.current = { snapshot, apply, beforeClose, hold };
  const [, render] = useState(0);
  const controller = useRef<ProjectWorkspaceController | null>(null);
  const [localError, setLocalError] = useState<string | null>(null);
  const capture = useCallback((requirePersisted = false) => {
    const current = controller.current;
    const project = current?.state.selected;
    if (!project || current.state.readOnly) return closesWithoutSaving(requirePersisted, current ? current.state.readOnly : null);
    try {
      const captured = latest.current.snapshot(project.rootPath);
      if (captured) { saveRemoteTabs(project.id, captured.remoteTabs); current.changed(captured.workspace, Object.keys(captured.remoteTabs).length > 0); }
      return true;
    } catch (error) {
      if (error instanceof Error) setLocalError('현재 작업 상태를 저장할 수 없습니다. 경로와 탭 수를 확인하세요.');
      return false;
    }
  }, []);
  useEffect(() => {
    if (!desktop) return;
    const current = new ProjectWorkspaceController(client, loaded => latest.current.apply(loaded), () => render(value => value + 1), {
      prepare: loaded => latest.current.hold?.prepare(loaded) ?? Promise.resolve(),
      // Rendered and committed before the browser paints again, effects included, so the old screen is replaced in one frame.
      commit: change => flushSync(change),
      abandon: () => latest.current.hold?.abandon(),
    });
    controller.current = current;
    void current.initialize(startup.folders.length > 0 || startup.error !== null);
    const flush = () => { capture(); void current.closeWithin(1500); };
    window.addEventListener('pagehide', flush);
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listenForProjectClose(capture, async milliseconds => {
      const started = performance.now();
      if (!await latest.current.beforeClose(milliseconds)) return false;
      return current.closeWithin(Math.max(1, milliseconds - (performance.now() - started)));
    },
      () => setLocalError('종료 전 저장을 완료하지 못했습니다. 창을 유지합니다. 저장 재시도 후 다시 닫으세요. 파일 작업은 앱을 다시 실행한 뒤 사용할 수 있습니다.')).then(stop => {
        if (disposed) stop(); else unlisten = stop;
      }).catch((error: unknown) => { if (error instanceof Error && !disposed) setLocalError('종료 전 저장 연결을 준비하지 못했습니다.'); });
    return () => { disposed = true; unlisten?.(); window.removeEventListener('pagehide', flush); current.dispose(); controller.current = null; };
  }, [startup, capture]);
  const state = controller.current?.state;
  const withCapture = (action: (current: ProjectWorkspaceController) => Promise<void>) => {
    const current = controller.current;
    if (!current) return;
    if (!capture()) return; setLocalError(null); void action(current);
  };
  const toolbar: ProjectToolbarProps = {
    projects: (state?.projects ?? []).map(project => ({ ...project, ...rootBeside(project) })), selectedId: state?.selected?.id ?? null,
    // A switch keeps the screen as it is, project tabs and save status included, until the next project is shown.
    saving: (state?.busy ?? true) && !state?.switching, switching: state?.switching, error: projectErrorText(localError ?? state?.error), readOnly: state?.readOnly,
    saveStatusText: !state?.selected ? t("임시 작업 공간 · 자동 저장 안 함", "Temporary workspace · Not saved automatically") : state.readOnly ? t("복구 상태 · 저장 차단됨", "Recovery mode · Saving disabled") : ({ dirty: t("변경 사항 저장 대기", "Changes waiting to be saved"), saving: t("세션 저장 중…", "Saving session…"), saved: t("마지막 작업 상태 저장됨", "Last workspace saved"), error: t("세션 저장 실패", "Session save failed") } as const)[state.status],
    onReorder: ids => withCapture(current => current.reorder(ids)),
    onSelect: id => withCapture(async current => { if (current.state.switching && id === current.state.selected?.id) current.stay(); else await current.select(id); }),
    // A new project starts clean: the backend builds its workspace, so nothing on screen is sent.
    // A chosen color is stored with it in the same write, so the project never exists without it.
    onCreate: draft => withCapture(current => current.mutate(async () => {
      const created = await client.create(draft.name, draft.rootPath, projectCreateOptions(draft));
      const { id, rootPath: fileRoot } = created.project;
      if (draft.homeRoot) writeHomeRoot(id, true);
      else if (draft.remoteRoot) {
        writeRemoteRoot(id, { root: draft.remoteRoot, fileRoot });
        saveRemoteTabs(id, tabsAtRoot(created.workspace, draft.remoteRoot));
      } else return created;
      // The folders of the tabs are kept like those of a session, which it does not have yet.
      return { ...created, source: 'session', workspace: homeWorkspace(created.workspace) };
    })),
    onEdit: (_id, { name, rootPath, homeRoot, remoteRoot }) => withCapture(current => current.mutate(async project => {
      if (!project) return null;
      const edited = await client.edit(project, name, rootPath);
      writeHomeRoot(project.id, homeRoot === true);
      writeRemoteRoot(project.id, remoteRoot ? { root: remoteRoot, fileRoot: edited.project.rootPath } : null);
      return edited;
    })),
    onDuplicate: (_id, name) => withCapture(current => current.mutate(async project => {
      if (!project) return null;
      const copy = await client.duplicate(project, name);
      copyTrees(project.id, copy.project.id);
      copyHomeRoot(project.id, copy.project.id);
      copyRemoteRoot(project.id, copy.project.id);
      copyRemoteTabs(project.id, copy.project.id);
      return copy;
    })),
    onRemoveFromList: () => withCapture(current => current.mutate(async project => { if (project) { await client.remove(project); forgetTrees(project.id); forgetHomeRoot(project.id); forgetRemoteRoot(project.id); forgetRemoteTabs(project.id); } return null; }, true)),
    onSaveCurrentAsPreset: () => withCapture(current => current.mutate(async project => {
      const captured = project && latest.current.snapshot(project.rootPath);
      if (!project || !captured) return null;
      const saved = await client.savePreset(project, captured.workspace);
      saveRemoteTabs(project.id, captured.remoteTabs, 'preset');
      return saved;
    })),
    onDeletePreset: () => withCapture(current => current.mutate(async project => {
      if (!project) return null;
      const changed = await client.deletePreset(project);
      saveRemoteTabs(project.id, {}, 'preset');
      return changed;
    })),
    onRestorePreset: id => withCapture(current => current.select(id, 'preset')),
    onSetColor: (_id, color) => withCapture(current => current.mutate(project => project ? client.setColor(project, color) : Promise.resolve(null))),
    onRetry: () => withCapture(current => current.retry()),
  };
  // The root is "This PC" or a folder on a server: `rootPath` stays what the project file names and is only used to store tab paths.
  const { homeRoot = false, remoteRoot } = state?.selected ? rootBeside(state.selected) : {};
  return { rootPath: state?.selected?.rootPath, homeRoot, remoteRoot, available: state?.available ?? false, ready: !desktop || (state?.ready ?? false), busy: state?.busy ?? false,
    switching: state?.switching ?? false, toolbar, capture,
    // The one creation that sends the screen: the recovered workspace becomes the new project's first session.
    recoverAsNew: () => {
      const project = state?.selected;
      if (project) withCapture(current => current.mutate(async () => {
        const captured = latest.current.snapshot(project.rootPath);
        if (!captured) throw new Error('Workspace not mounted');
        const copy = await client.create(t("복구한 프로젝트", "Recovered project"), project.rootPath, { workspace: captured.workspace });
        copyTrees(project.id, copy.project.id);
        copyHomeRoot(project.id, copy.project.id);
        copyRemoteRoot(project.id, copy.project.id);
        saveRemoteTabs(copy.project.id, captured.remoteTabs);
        return copy;
      }));
    },
    warnings: state?.warnings ?? [], closeWithin: (milliseconds: number) => controller.current?.closeWithin(milliseconds) ?? Promise.resolve(true) };
}
