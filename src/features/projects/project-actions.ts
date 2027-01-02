import { t } from '../../shared/i18n';
import type { ProjectColor } from '../../shared/projects';

export type ProjectSummary = { readonly id: string; readonly name: string; readonly rootPath: string; readonly hasPreset: boolean; readonly color?: string | null;
  /** The project's root is "This PC"; `rootPath` is then only the drive its file names. */
  readonly homeRoot?: boolean;
  /** The project's root is this folder on a server; `rootPath` is then only the drive its file names. */
  readonly remoteRoot?: string };
/** `color` is only read when creating: null or absent follows the Windows accent color. */
export type ProjectCreation = { readonly name: string; readonly rootPath: string; readonly color?: ProjectColor | null;
  /** Creating and editing: the root is "This PC", above every drive. */
  readonly homeRoot?: boolean;
  /** Creating and editing: the root is this folder on a server. */
  readonly remoteRoot?: string };
export type ProjectToolbarCapabilities = {
  readonly select?: boolean;
  readonly create?: boolean;
  readonly edit?: boolean;
  readonly duplicate?: boolean;
  readonly remove?: boolean;
  readonly savePreset?: boolean;
  readonly restorePreset?: boolean;
  readonly deletePreset?: boolean;
  readonly retry?: boolean;
  readonly reorder?: boolean;
};
/** Callbacks dispatch intent; the parent owns validation, persistence, and async errors. */
export interface ProjectToolbarProps {
  readonly projects: readonly ProjectSummary[];
  readonly selectedId: string | null;
  readonly saving?: boolean;
  /** Another project is being loaded; the selected one stays on screen and can be chosen again to stay on it. */
  readonly switching?: boolean;
  readonly error?: string | null;
  readonly readOnly?: boolean;
  readonly saveStatusText?: string;
  readonly capabilities?: ProjectToolbarCapabilities;
  readonly onSelect: (id: string) => void;
  readonly onReorder?: (ids: readonly string[]) => void;
  readonly onCreate: (project: ProjectCreation) => void;
  readonly onEdit: (id: string, project: ProjectCreation) => void;
  readonly onDuplicate: (id: string, name: string) => void;
  readonly onRemoveFromList: (id: string) => void;
  readonly onSaveCurrentAsPreset: (id: string) => void;
  readonly onRestorePreset: (id: string) => void;
  readonly onDeletePreset: (id: string) => void;
  /** Null follows the Windows accent color. */
  readonly onSetColor?: (id: string, color: ProjectColor | null) => void;
  readonly onRetry: () => void;
}

export const projectActionText = () => ({
  create: { label: t("새 프로젝트", "New project"), submit: t("만들기", "Create"), hint: t("이름과 루트 폴더 경로를 입력하고, 원하면 색을 고르세요.", "Enter a name and root folder path, and pick a color if you like.") },
  edit: { label: t("프로젝트 편집", "Edit project"), submit: t("변경하기", "Apply"), hint: t("이름과 루트 경로를 변경합니다. 열려 있는 폴더와 실제 파일은 이동하지 않습니다.", "Change the name and root path. Open folders and files will not be moved.") },
  duplicate: { label: t("복제", "Duplicate"), submit: t("복제하기", "Duplicate"), hint: t("프로젝트 설정을 복제합니다. 파일과 폴더는 복사하지 않습니다.", "Duplicate the project settings. Files and folders will not be copied.") },
  remove: { label: t("목록에서 제거", "Remove from list"), submit: t("제거하기", "Remove"), hint: t("파일과 폴더는 삭제되지 않습니다.", "Files and folders will not be deleted.") },
  savePreset: { label: t("현재 상태를 프리셋으로 저장", "Save current layout as preset"), submit: t("프리셋 저장하기", "Save preset"), hint: t("현재 작업 상태를 이 프로젝트의 프리셋으로 저장합니다. 기존 프리셋은 대체됩니다.", "Save the current workspace as this project’s preset. This replaces the existing preset.") },
  restorePreset: { label: t("프리셋 복원", "Restore preset"), submit: t("복원하기", "Restore"), hint: t("현재 작업 상태를 저장된 프리셋으로 바꿉니다.", "Replace the current workspace with the saved preset.") },
  deletePreset: { label: t("프리셋 삭제", "Delete preset"), submit: t("프리셋 삭제하기", "Delete preset"), hint: t("이 프로젝트의 저장된 프리셋을 삭제합니다. 현재 작업 상태와 파일은 바뀌지 않습니다.", "Delete this project’s saved preset. The current workspace and files are not changed.") },
} as const);
export type ProjectAction = keyof ReturnType<typeof projectActionText>;

const needsPreset = (action: ProjectAction) => action === 'restorePreset' || action === 'deletePreset';
export const selectedProject = (props: ProjectToolbarProps) => props.projects.find(project => project.id === props.selectedId);

/** Whether the action can run now; all but creating act on the selected project. */
export function projectActionAllowed(props: ProjectToolbarProps, action: ProjectAction): boolean {
  const selected = selectedProject(props);
  return !props.saving && !props.readOnly && props.capabilities?.[action] !== false
    && (action === 'create' || selected !== undefined) && (!needsPreset(action) || selected?.hasPreset === true);
}
/** Restoring and deleting need a saved preset; true when that alone disables them. */
export function projectPresetMissing(props: ProjectToolbarProps, action: ProjectAction): boolean {
  const selected = selectedProject(props);
  return needsPreset(action) && selected !== undefined && !selected.hasPreset;
}

export const projectColorText = (color: ProjectColor | null): string => color === null ? t("Windows 강조색", "Windows accent") : ({
  teal: t("청록", "Teal"), blue: t("파랑", "Blue"), violet: t("보라", "Violet"), pink: t("분홍", "Pink"),
  red: t("빨강", "Red"), amber: t("호박색", "Amber"), green: t("초록", "Green"), slate: t("청회색", "Slate"),
} as const)[color];

/**
 * The project the create dialog asks for: the trimmed name and root path and the chosen color.
 * Editing and duplicating carry no color; editing changes it on its own, and a copy keeps the original's.
 */
export function projectDraft(action: ProjectAction, name: string, rootPath: string, color: ProjectColor | null, homeRoot = false, remoteRoot?: string): ProjectCreation {
  const kind = action !== 'create' && action !== 'edit' ? {} : homeRoot ? { homeRoot } : remoteRoot ? { remoteRoot } : {};
  const draft = { name: name.trim(), rootPath: rootPath.trim(), ...kind };
  return action === 'create' ? { ...draft, color } : draft;
}
/** Create options for a draft: a chosen color goes with the create request; the Windows accent sends none, as before. */
export const projectCreateOptions = (draft: ProjectCreation): { readonly color?: ProjectColor } => draft.color ? { color: draft.color } : {};
