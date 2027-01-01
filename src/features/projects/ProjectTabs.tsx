import { t, useLanguage } from '../../shared/i18n';
import { useCallback, useEffect, useId, useRef, useState } from 'react';
import type { DragEvent } from 'react';
import { rootKind } from './project-root-kind';
import { useProjectRootKinds } from './use-project-root-kinds';
import { desktop } from '../../shared/ipc';
import { AddIcon } from '../../shared/icons';
import { FileContextMenu, type FileMenuAction } from '../explorer/FileContextMenu';
import { TabScrollbar } from './TabScrollbar';
import { projectActionAllowed, projectActionText, selectedProject, type ProjectAction, type ProjectToolbarProps } from './project-actions';

const PROJECT_DRAG_TYPE = 'application/x-projectpane-project-tab';
const kindLabel = (kind: ReturnType<typeof rootKind> | 'ssh') => kind === 'ssh' ? 'SSH' : kind === 'wsl' ? 'WSL' : kind === 'network' ? t('네트워크', 'Network') : kind === 'windows' ? 'Windows' : t('확인 불가', 'Unknown');
type TabAction = Extract<ProjectAction, 'edit' | 'duplicate' | 'remove'>;

/**
 * The project tabs of the top bar: select, reorder by drag or Ctrl+Shift+arrows,
 * create with the button at the end, and edit, duplicate or remove from a tab's
 * menu (right-click, the Menu key or Shift+F10). `onAction` opens the dialog
 * that confirms an action on the selected project.
 */
export function ProjectTabs({ onAction, ...props }: ProjectToolbarProps & { readonly onAction: (action: ProjectAction) => void }) {
  useLanguage();
  const actions = projectActionText();
  const getRootKind = useProjectRootKinds(props.projects.map(project => project.rootPath));
  const id = useId();
  const tabs = useRef<HTMLDivElement | null>(null);
  const [focusedId, setFocusedId] = useState<string | null>(props.selectedId);
  const dragId = useRef<string | null>(null);
  const suppressClick = useRef(false);
  const pointerDrag = useRef<{ id: string; x: number; y: number; active: boolean } | null>(null);
  const [dropTarget, setDropTarget] = useState<{ id: string; after: boolean } | null>(null);
  const [menu, setMenu] = useState<{ readonly id: string; readonly x: number; readonly y: number } | null>(null);
  // An action chosen on a tab that is not selected: it opens once that project is.
  const [pending, setPending] = useState<{ readonly id: string; readonly action: TabAction } | null>(null);
  const canReorder = !props.saving && !props.readOnly && props.capabilities?.reorder !== false && !!props.onReorder && props.projects.length > 1;
  const clearDrag = () => { dragId.current = null; pointerDrag.current = null; setDropTarget(null); };
  useEffect(() => { if (!canReorder) clearDrag(); }, [canReorder]);
  const reorder = (source: string, target: string, after: boolean) => {
    if (!canReorder || source === target) return;
    const ids = props.projects.map(project => project.id);
    if (!ids.includes(source) || !ids.includes(target)) return;
    const next = ids.filter(id => id !== source);
    next.splice(next.indexOf(target) + (after ? 1 : 0), 0, source);
    if (next.some((id, index) => id !== ids[index])) props.onReorder?.(next);
  };
  const accepts = (event: DragEvent) => canReorder && dragId.current !== null && event.dataTransfer.types.includes(PROJECT_DRAG_TYPE);
  const dragOver = (event: DragEvent<HTMLButtonElement>, projectId: string) => {
    if (!accepts(event)) return;
    event.preventDefault(); event.dataTransfer.dropEffect = 'move';
    const bounds = event.currentTarget.getBoundingClientRect();
    setDropTarget({ id: projectId, after: event.clientX >= bounds.left + bounds.width / 2 });
    const strip = tabs.current;
    if (strip) { const rect = strip.getBoundingClientRect(); if (event.clientX < rect.left + 28) strip.scrollLeft -= 24; else if (event.clientX > rect.right - 28) strip.scrollLeft += 24; }
  };
  const selected = selectedProject(props);
  const canSelect = !props.saving && props.capabilities?.select !== false;
  const focusId = props.projects.some(project => project.id === focusedId) ? focusedId : selected?.id ?? props.projects[0]?.id;
  useEffect(() => {
    setFocusedId(props.selectedId);
    tabs.current?.querySelector<HTMLButtonElement>('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    // A new project is selected before the list holds it: run again once its tab is drawn.
  }, [props.selectedId, selected?.id]);
  useEffect(() => {
    if (!pending || props.saving) return;
    setPending(null);
    if (props.selectedId === pending.id) onAction(pending.action);
  }, [pending, props.saving, props.selectedId, onAction]);
  const closeMenu = useCallback(() => {
    setMenu(current => {
      if (current) tabs.current?.querySelector<HTMLButtonElement>(`[data-project-id="${CSS.escape(current.id)}"]`)?.focus({ preventScroll: true });
      return null;
    });
  }, []);
  const tabAction = (projectId: string, action: TabAction) => {
    if (projectId === props.selectedId) { onAction(action); return; }
    if (!canSelect) return;
    setPending({ id: projectId, action }); props.onSelect(projectId);
  };
  const writable = !props.saving && !props.readOnly;
  const menuItems = (projectId: string): FileMenuAction[] => (['edit', 'duplicate', 'remove'] as const).map(action => ({
    id: action, group: action === 'remove' ? 'organize' : 'open', label: action === 'edit' ? t("편집", "Edit") : actions[action].label,
    disabled: projectId === props.selectedId ? !projectActionAllowed(props, action) : !writable || !canSelect || props.capabilities?.[action] === false,
    run: () => tabAction(projectId, action),
  }));
  // Empty parts of the bar and of the tab strip drag the window (the row is its title bar); the tabs themselves do not.
  const dragRegion = desktop ? { 'data-tauri-drag-region': '' } : {};
  return <div className="project-bar" {...dragRegion} onKeyDown={event => { event.stopPropagation(); if (event.key === 'Escape') clearDrag(); }}>
    <div className="project-strip">
    <div className="project-tabs" role="tablist" aria-label={t("프로젝트", "Projects")} ref={tabs} {...dragRegion} onDragLeave={event => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDropTarget(null); }}>
      {props.projects.length === 0 && <span className="project-empty" {...dragRegion}>{t("프로젝트 없음", "No projects")}</span>}
      {props.projects.map((project, index) => {
        const kind = project.remoteRoot === undefined ? getRootKind(project.rootPath) : 'ssh';
        const root = `${kindLabel(kind)} · ${project.homeRoot ? t("내 PC", "This PC") : project.remoteRoot ?? project.rootPath}`;
        return <button type="button" role="tab" key={project.id}
        data-project-id={project.id} aria-selected={project.id === selected?.id} aria-controls="project-workspace"
        tabIndex={project.id === focusId ? 0 : -1} title={`${project.name}\n${root}`} disabled={!canSelect}
        aria-label={project.name} aria-describedby={`${id}-root-${index} ${id}-tab-help`} aria-keyshortcuts={canReorder ? 'Control+Shift+ArrowLeft Control+Shift+ArrowRight' : undefined}
        aria-haspopup="menu"
        draggable={!desktop && canReorder} data-root-kind={kind} data-project-color={project.color ?? undefined}
        data-drop-position={dropTarget?.id === project.id ? (dropTarget.after ? 'after' : 'before') : undefined}
        onContextMenu={event => { event.preventDefault(); clearDrag(); setMenu({ id: project.id, x: event.clientX, y: event.clientY }); }}
        onDragStart={event => {
          if (!canReorder) { event.preventDefault(); return; }
          dragId.current = project.id; suppressClick.current = true;
          event.dataTransfer.setData(PROJECT_DRAG_TYPE, project.id); event.dataTransfer.effectAllowed = 'move';
        }}
        onDragOver={event => dragOver(event, project.id)}
        onDrop={event => {
          if (!accepts(event)) return;
          event.preventDefault(); event.stopPropagation();
          const source = dragId.current;
          const bounds = event.currentTarget.getBoundingClientRect();
          if (source && event.dataTransfer.getData(PROJECT_DRAG_TYPE) === source) reorder(source, project.id, event.clientX >= bounds.left + bounds.width / 2);
          clearDrag();
        }}
        onDragEnd={clearDrag}
        onPointerDown={event => {
          suppressClick.current = false;
          if (!desktop || !canReorder || event.button !== 0) return;
          pointerDrag.current = { id: project.id, x: event.clientX, y: event.clientY, active: false };
          event.currentTarget.setPointerCapture(event.pointerId);
        }}
        onPointerMove={event => {
          const pointer = pointerDrag.current;
          if (!pointer || !canReorder) return;
          if (!pointer.active && Math.hypot(event.clientX - pointer.x, event.clientY - pointer.y) < 6) return;
          pointer.active = true; suppressClick.current = true;
          const target = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLButtonElement>('[data-project-id]');
          if (!target || !tabs.current?.contains(target)) { setDropTarget(null); return; }
          const rect = target.getBoundingClientRect();
          setDropTarget({ id: target.dataset.projectId!, after: event.clientX >= rect.left + rect.width / 2 });
          const strip = tabs.current.getBoundingClientRect();
          if (event.clientX < strip.left + 28) tabs.current.scrollLeft -= 24; else if (event.clientX > strip.right - 28) tabs.current.scrollLeft += 24;
        }}
        onPointerUp={event => {
          const pointer = pointerDrag.current;
          if (pointer?.active) {
            const target = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLButtonElement>('[data-project-id]');
            if (target && tabs.current?.contains(target)) {
              const rect = target.getBoundingClientRect();
              reorder(pointer.id, target.dataset.projectId!, event.clientX >= rect.left + rect.width / 2);
            }
          }
          clearDrag();
          if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId);
        }}
        onPointerCancel={clearDrag}
        onLostPointerCapture={clearDrag}
        onFocus={() => setFocusedId(project.id)}
        onClick={() => { if (suppressClick.current) { suppressClick.current = false; return; } if (project.id !== props.selectedId || props.switching) props.onSelect(project.id); }}
        onKeyDown={event => {
          if (event.key === 'Enter' || event.key === ' ') suppressClick.current = false;
          if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
          if (!event.altKey && !event.ctrlKey && !event.metaKey && (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10'))) {
            event.preventDefault();
            const bounds = event.currentTarget.getBoundingClientRect();
            setMenu({ id: project.id, x: bounds.left, y: bounds.bottom + 2 });
            return;
          }
          if (event.ctrlKey && event.shiftKey && !event.altKey && !event.metaKey && (event.key === 'ArrowLeft' || event.key === 'ArrowRight')) {
            event.preventDefault();
            const target = props.projects[index + (event.key === 'ArrowLeft' ? -1 : 1)];
            if (target) reorder(project.id, target.id, event.key === 'ArrowRight');
            return;
          }
          if (event.ctrlKey || event.altKey || event.metaKey) return;
          const next = event.key === 'Home' ? 0 : event.key === 'End' ? props.projects.length - 1
            : event.key === 'ArrowRight' ? (index + 1) % props.projects.length
            : event.key === 'ArrowLeft' ? (index + props.projects.length - 1) % props.projects.length : null;
          if (next !== null) {
            event.preventDefault();
            tabs.current?.querySelectorAll<HTMLButtonElement>('[role="tab"]')[next]?.focus();
          }
        }}><span className="project-dot" aria-hidden="true" /><span className="project-tab-name">{project.name}</span><span className="project-tab-kind" aria-hidden="true" hidden={kind === 'windows'}>{kindLabel(kind)}</span><span id={`${id}-root-${index}`} className="sr-only">{root}</span></button>; })}
    </div>
    <TabScrollbar strip={tabs} />
    </div>
    <span id={`${id}-tab-help`} className="sr-only">{t('좌우 화살표로 탭 탐색. Ctrl+Shift+좌우 화살표 또는 드래그로 순서 변경. 메뉴 키 또는 우클릭으로 편집, 복제, 목록에서 제거.', 'Arrow keys navigate tabs. Ctrl+Shift+Left/Right or drag to reorder. The Menu key or a right-click opens Edit, Duplicate and Remove from list.')}</span>
    <button type="button" className="icon-button project-add" aria-label={actions.create.label} title={actions.create.label} disabled={!projectActionAllowed(props, 'create')} onClick={() => onAction('create')}><AddIcon /></button>
    {menu && <FileContextMenu x={menu.x} y={menu.y} label={t('{name} 프로젝트 메뉴', '{name} project menu', { name: props.projects.find(project => project.id === menu.id)?.name ?? '' })} actions={menuItems(menu.id)} close={closeMenu} />}
  </div>;
}
