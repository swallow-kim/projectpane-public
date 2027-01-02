import { t, useLanguage } from '../../shared/i18n';
import { useEffect, useId, useRef, useState } from 'react';
import type { KeyboardEvent } from 'react';
import { createPortal } from 'react-dom';
import { PROJECT_COLORS, type ProjectColor } from '../../shared/projects';
import { accentName } from '../../shared/theme';
import { useModal } from '../../shared/use-modal';
import { BrowseFolderButton } from '../../shared/BrowseFolderButton';
import { serverFaultMessage } from '../../shared/fault';
import { REMOTE_SERVERS } from '../../shared/features';
import { desktop } from '../../shared/ipc';
import { isRemotePath, parseRemotePath, showRemotePath, typedRemotePath } from '../../shared/remote-path';
import { isDrive, listPlaces } from '../places/places';
import { rowOf, useServers } from '../remote/server-list';
import { ServerFolderButton } from '../remote/ServerFolderButton';
import { projectActionAllowed, projectActionText, projectColorText, projectDraft, selectedProject, type ProjectAction, type ProjectCreation, type ProjectToolbarProps } from './project-actions';

/** Confirms one project action: a form for creating, editing and duplicating, a plain confirmation for the rest. */
export function ProjectActionDialog({ action, close, serverFolders, notStored, ...props }: ProjectToolbarProps & {
  readonly action: ProjectAction; readonly close: () => void;
  /** The folders on servers that tabs show when the dialog opens. */
  readonly serverFolders: () => readonly string[];
  /** Windows did not keep the password of a server that was connected from here. */
  readonly notStored: () => void;
}) {
  useLanguage();
  const actions = projectActionText();
  const id = useId();
  const [openFolders] = useState(serverFolders);
  const dialog = useRef<HTMLDialogElement>(null);
  useModal(dialog);
  const selected = selectedProject(props);
  const enabled = projectActionAllowed(props, action);
  const [name, setName] = useState(action === 'create' ? '' : action === 'duplicate' ? t('{name} 복사본', '{name} copy', { name: selected?.name ?? '' }) : selected?.name ?? '');
  // A project rooted at "This PC" or on a server keeps a drive in its file (see home-root.ts, remote-root.ts); the path box does not show it.
  const namesDrive = action === 'edit' && (selected?.homeRoot === true || selected?.remoteRoot !== undefined);
  const [homeRoot, setHomeRoot] = useState(action === 'edit' && selected?.homeRoot === true);
  // A path that nobody has typed is taken as it is.
  const [given, setGiven] = useState(action === 'edit' && !selected?.homeRoot ? selected?.remoteRoot ?? selected?.rootPath ?? '' : '');
  const [rootPath, setRootPath] = useState(given);
  const give = (path: string) => { setGiven(path); setRootPath(path); };
  // The drive the file of such a project names: the one it has, or the first fixed drive.
  const [homeDrive, setHomeDrive] = useState(selected && namesDrive ? selected.rootPath : 'C:\\');
  const rooted = action === 'create' || action === 'edit';
  useEffect(() => {
    if (!desktop || !rooted || namesDrive) return;
    let live = true;
    void listPlaces().then(places => {
      const drive = places.find(place => place.kind === 'fixed' && isDrive(place));
      if (live && drive) setHomeDrive(drive.path);
    }, () => { /* C:\ stays the choice. */ });
    return () => { live = false; };
  }, []);
  // A new project's color is only held here until it is created; null follows the Windows accent color.
  const [color, setColor] = useState<ProjectColor | null>(null);
  const input = useRef<HTMLInputElement | null>(null);
  const cancel = useRef<HTMLButtonElement | null>(null);
  const composing = useRef(false);
  const settling = useRef(false);
  const named = action === 'create' || action === 'edit' || action === 'duplicate';
  // The folder on a server; `null` when that is no address, and `undefined` for a folder of this PC.
  const remote = !REMOTE_SERVERS || !isRemotePath(rootPath.trim()) ? undefined : rootPath === given ? parseRemotePath(rootPath) : typedRemotePath(rootPath.trim());
  // Nobody else asks about servers from here.
  const servers = useServers(remote != null);
  const isUnknown = remote != null && servers.list !== null && servers.list.fault === null && !rowOf(servers, remote.server);
  // The server of the folder that was chosen: until it is connected the field holds what was there before.
  const [connecting, setConnecting] = useState<string | null>(null);
  const valid = !named || (connecting === null && name.trim().length > 0 && (!rooted || homeRoot || (rootPath.trim().length > 0 && remote !== null)));
  useEffect(() => { (input.current ?? cancel.current)?.focus(); }, []);
  const keyDown = (event: KeyboardEvent<HTMLElement>) => {
    event.stopPropagation();
    const commitKey = event.key === 'Enter' || event.key === 'Escape';
    if (commitKey && (composing.current || settling.current || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229)) {
      event.preventDefault();
      return;
    }
    if (!commitKey) settling.current = false;
    if (event.key === 'Escape') { event.preventDefault(); close(); }
  };
  const submit = () => {
    if (!enabled || !valid || composing.current || settling.current) return;
    const draft: ProjectCreation = projectDraft(action, name, homeRoot || remote ? homeDrive : rootPath, color, homeRoot, remote ? showRemotePath(remote) : undefined);
    switch (action) {
      case 'create': props.onCreate(draft); break;
      case 'edit': if (selected) props.onEdit(selected.id, draft); break;
      case 'duplicate': if (selected) props.onDuplicate(selected.id, draft.name); break;
      case 'remove': if (selected) props.onRemoveFromList(selected.id); break;
      case 'savePreset': if (selected) props.onSaveCurrentAsPreset(selected.id); break;
      case 'restorePreset': if (selected) props.onRestorePreset(selected.id); break;
      case 'deletePreset': if (selected) props.onDeletePreset(selected.id); break;
      default: { const exhaustive: never = action; return exhaustive; }
    }
    close();
  };
  return createPortal(<dialog ref={dialog} className="operation-dialog project-dialog" aria-labelledby={`${id}-title`} aria-describedby={`${id}-hint`}
    onCancel={event => { event.preventDefault(); if (!composing.current && !settling.current) close(); }} onKeyDown={keyDown}
    onKeyUp={() => { if (!composing.current) settling.current = false; }}
    onCompositionStart={() => { composing.current = true; }}
    onCompositionEnd={() => { composing.current = false; settling.current = true; }}
    onPointerDown={() => { if (!composing.current) settling.current = false; }}>
    <form className="project-editor" onSubmit={event => { event.preventDefault(); submit(); }}>
      <h2 id={`${id}-title`}>{actions[action].label}</h2>
      {selected && action !== 'create' && <p className="project-editor__target" title={selected.name}>{selected.name}</p>}
      <p id={`${id}-hint`}>{actions[action].hint}</p>
      {named && <div className="project-editor__fields">
        <label htmlFor={`${id}-name`}>{t("프로젝트 이름", "Project name")}
          <input id={`${id}-name`} ref={input} value={name} required disabled={!enabled} autoComplete="off"
            onChange={event => setName(event.currentTarget.value)} />
        </label>
        {(action === 'create' || action === 'edit') && <div className="path-field">
          <label htmlFor={`${id}-root`}>{t("루트 경로", "Root path")}</label>
          <div className="path-field__row">
            <input id={`${id}-root`} value={homeRoot ? '' : rootPath} required={!homeRoot} disabled={!enabled || homeRoot} autoComplete="off" spellCheck={false}
              placeholder={homeRoot ? t("내 PC (모든 드라이브)", "This PC (all drives)") : REMOTE_SERVERS ? t("D:\\작업 폴더 또는 sftp://서버/경로", "D:\\Work folder or sftp://server/path") : t("D:\\작업 폴더", "D:\\Work folder")} onChange={event => setRootPath(event.currentTarget.value)} />
            <BrowseFolderButton start={remote === undefined ? rootPath : ''} choose={give} disabled={!enabled || homeRoot} />
            {REMOTE_SERVERS && desktop && <ServerFolderButton current={rootPath} folders={openFolders} choose={give} connecting={connecting} setConnecting={setConnecting} notStored={notStored} disabled={!enabled || homeRoot} />}
            {!homeRoot && (remote === null || isUnknown) && <span className="browse-folder__failed" role="status">{remote === null
              ? t("서버의 폴더는 sftp://서버/경로 로 적으세요.", "Write a folder on a server as sftp://server/path.") : serverFaultMessage('not_found')}</span>}
          </div>
          <label className="path-field__home"><input type="checkbox" checked={homeRoot} disabled={!enabled} onChange={event => setHomeRoot(event.currentTarget.checked)} />
            {t("내 PC를 루트로 사용 (모든 드라이브, 네트워크 위치, WSL)", "Use This PC as the root (all drives, network locations, WSL)")}</label>
        </div>}
      </div>}
      {action === 'create' && <ColorChoices name={`${id}-color`} shown={color} disabled={!enabled} pick={setColor}
        hint={t("새 프로젝트의 색이 탭, 활성 패널, 선택한 항목에 쓰입니다.", "The new project’s color marks its tab, the active pane and selected items.")} />}
      {action === 'edit' && selected && props.onSetColor && <ColorSwatches name={`${id}-color`} color={accentName(selected.color) === 'windows' ? null : accentName(selected.color) as ProjectColor}
        busy={Boolean(props.saving)} disabled={Boolean(props.readOnly)} change={color => props.onSetColor?.(selected.id, color)}
        hint={t("선택한 프로젝트의 색이 탭, 활성 패널, 선택한 항목에 쓰입니다.", "The selected project’s color marks its tab, the active pane and selected items.")} />}
      <div className="operation-dialog__actions">
        <button type="submit" className="primary" disabled={!enabled || !valid}>{actions[action].submit}</button>
        <button type="button" ref={cancel} onClick={close}>{t("취소", "Cancel")}</button>
      </div>
    </form>
  </dialog>, document.body);
}

/**
 * The project color while editing: a choice is saved at once, so the window
 * shows it while the dialog is still open; one made during a save is sent when
 * that save ends.
 */
function ColorSwatches({ name, color, busy, disabled, change, hint }: {
  readonly name: string; readonly color: ProjectColor | null; readonly busy: boolean; readonly disabled: boolean;
  readonly change: (color: ProjectColor | null) => void; readonly hint: string;
}) {
  const [wanted, setWanted] = useState<ProjectColor | null | undefined>(undefined);
  const sent = useRef<ProjectColor | null | undefined>(undefined);
  const latestChange = useRef(change);
  latestChange.current = change;
  useEffect(() => {
    if (wanted === undefined || busy) return;
    // Saved, or the save that carried it failed: show the stored color again.
    if (wanted === color || sent.current === wanted) { sent.current = undefined; setWanted(undefined); return; }
    sent.current = wanted;
    latestChange.current(wanted);
  }, [wanted, busy, color]);
  return <ColorChoices name={name} shown={wanted === undefined ? color : wanted} disabled={disabled} pick={setWanted} hint={hint} />;
}

/**
 * Nine choices as one radio group: the eight project colors and the Windows
 * accent color (null). Creating keeps the choice for the create request.
 */
function ColorChoices({ name, shown, disabled, pick, hint }: {
  readonly name: string; readonly shown: ProjectColor | null; readonly disabled: boolean;
  readonly pick: (color: ProjectColor | null) => void; readonly hint: string;
}) {
  return <fieldset className="color-swatches">
    <legend>{t("프로젝트 색", "Project color")}</legend>
    <div role="radiogroup" aria-label={t("프로젝트 색", "Project color")}>
      {([...PROJECT_COLORS, null] as const).map(choice => <label key={choice ?? 'windows'} className="color-swatch" data-project-color={choice ?? 'windows'} title={projectColorText(choice)}>
        <input type="radio" name={name} aria-label={projectColorText(choice)} checked={shown === choice} disabled={disabled} onChange={() => pick(choice)} />
        <span className="color-swatch__dot" aria-hidden="true" />
      </label>)}
    </div>
    <p>{hint}</p>
  </fieldset>;
}
