import { t } from '../../shared/i18n';
import { MAX_ITEMS_AT_ONCE, type ChosenExtensionItem, type Entry, type ExtensionItem, type FolderProgram, type ItemProgram, type LaunchVerb, type ProgramItems, type StaticVerb } from '../../shared/contracts';
import { namesBelow } from '../../shared/folder-path';
import { hasDrive, joinRemote } from '../../shared/remote-path';
import type { FileMenuAction } from './FileContextMenu';
import { DOWNLOAD_BESIDE, shortcutLabel } from './list-keys';

/** What the menu knows about the focused row. `locked`: no path can hold its name, so nothing on the server can be done with it. */
export type PaneMenuEntry = { readonly name: string; readonly kind: Entry['kind']; readonly selected: boolean; readonly locked?: boolean };
export type NativeMenuAction = 'reveal' | 'properties' | 'absolute_path' | 'relative_path';
/**
 * What can only be asked for once the menu is open: the commands registered for
 * the file's type and the items extensions offer for the selection. They have a
 * submenu of their own, so the menu keeps its length whenever they answer.
 */
export type MorePrograms = 'waiting' | 'failed' | { readonly verbs: readonly StaticVerb[]; readonly items: readonly ProgramItems[] };
export type PaneMenuContext = {
  /** How many rows are selected; none means the folder's empty space. */
  readonly selected: number;
  readonly focused?: PaneMenuEntry;
  /** Items stay enabled over retained rows; the list runs a chosen item after the swap. */
  readonly steady: boolean;
  readonly transfer: { readonly available: boolean; readonly busy: boolean };
  readonly path: string;
  /** The folder is on a server, where these can be done too. */
  readonly server?: {
    /** The folder of this PC that the pane beside shows. */
    readonly beside: string | null;
    /** Opens a terminal on the server, in the shown folder. */
    readonly terminal: () => void;
    /** Copies the selection to a folder of this PC; without one the person picks it. */
    readonly download: (folder?: string) => void;
    readonly permissions: () => void;
  };
  /** The root of the project, when it is on this PC or the server as the folder is. */
  readonly projectRoot?: string;
  readonly recycleEligible: boolean;
  /** The commands registered for every file, for folders and for the empty space. */
  readonly commands?: readonly StaticVerb[];
  /** What the "more programs" submenu holds; without it the menu has no such item. */
  readonly more?: MorePrograms;
  /** The ids of the programs turned on for this menu; `commands` of any other program are left out. */
  readonly programs?: ReadonlySet<string>;
  readonly run: {
    readonly open: (verb?: Exclude<LaunchVerb, 'default'>) => void;
    readonly native: (action: NativeMenuAction) => void;
    /** The selection's Windows menu, or the folder's own with nothing selected. */
    readonly windowsMenu: (at?: { x: number; y: number }) => void;
    readonly transfer: (action: 'copy' | 'move' | 'paste') => void;
    readonly file: (kind: 'compress' | 'extract' | 'rename' | 'recycle' | 'delete' | 'new_folder' | 'new_file' | 'copy' | 'move') => void;
    /** Opens the current folder itself, whatever is selected. */
    readonly openFolderIn: (program: FolderProgram) => void;
    /** Opens the selection together. */
    readonly openItemsIn: (program: ItemProgram) => void;
    readonly staticVerb: (id: string) => void;
    /** Runs an extension's item in `more`. */
    readonly extensionItem: (item: ChosenExtensionItem) => void;
    readonly refresh: () => void;
  };
};

// What the menu of the folder's empty space keeps, besides the registered commands.
const EMPTY_SPACE = new Set(['folder-explorer', 'folder-powershell7', 'folder-powershell', 'vscode', 'visual-studio', 'windows-menu', 'more-programs', 'server-terminal', 'paste', 'new-folder', 'new-file', 'refresh']);
// The id prefix of a command Windows registers.
const COMMAND = 'command/';
// The id prefix of an extension's item.
const EXTENSION = 'ext/';
const ARCHIVE = /\.(zip|7z|rar|tar|gz|bz2|xz|tgz|egg|alz)$/i;
const ELEVATABLE = /\.(exe|bat|cmd|msi)$/i;
const MAX_FILE_ACTION_ITEMS = 1024;

/** Copies paths from the root of the project on, or else from the shown folder. */
const relativePath = (projectRoot: string | undefined, folder: string, disabled: boolean, run: PaneMenuContext['run']): FileMenuAction => ({ id: 'relative-path', group: 'clipboard',
  label: projectRoot ? t("상대경로 복사 (프로젝트 루트 기준)", "Copy relative path (project root)") : t("상대경로 복사 (현재 폴더 기준)", "Copy relative path (current folder)"),
  description: t('{base} 기준: {path} · 여러 항목은 한 줄씩 복사합니다.', 'Relative to {base}: {path} · One item per line.', { base: projectRoot ? t('프로젝트 루트', 'project root') : t('현재 패널 폴더', 'current pane folder'), path: projectRoot ?? folder }),
  disabled, run: () => run.native('relative_path') });

/** The menu on a server. Windows, its programs and its shell cannot reach such a folder. */
function buildServerMenu({ selected, focused, steady, transfer, path, projectRoot, run }: PaneMenuContext, server: NonNullable<PaneMenuContext['server']>): readonly FileMenuAction[] {
  const only = selected === 1 && focused?.selected ? focused : undefined;
  const { beside } = server;
  const cannotCopy = !steady || !transfer.available || transfer.busy;
  const cannotAct = !steady || only?.locked === true;
  const items: FileMenuAction[] = [
    ...(only?.kind === 'folder' && !only.locked ? [{ id: 'open', group: 'open' as const, label: t("열기", "Open"), opens: true, disabled: !steady, run: () => run.open() }] : []),
    ...(only?.kind === 'file' && !only.locked ? [
      { id: 'open', group: 'open' as const, label: t("편집 (저장하면 올림)", "Edit (uploads when saved)"), opens: true, disabled: !steady, run: () => run.open() },
      { id: 'open-with', group: 'open' as const, label: t("연결 프로그램…", "Open with…"), opens: true, disabled: !steady, run: () => run.open('open_with') },
    ] : []),
    // One that has waited for the list only goes to the folder that it was chosen for.
    { id: `${DOWNLOAD_BESIDE}${beside ?? ''}`, group: 'open', label: t("옆 패널로 내려받기", "Download to the other pane"),
      description: beside ? t('{path} 폴더에 내려받습니다.', 'Downloads to the folder {path}.', { path: beside }) : t("옆 패널에 이 PC의 폴더를 열면 쓸 수 있습니다.", "Open a folder of this PC in the other pane to use this."),
      disabled: cannotCopy || cannotAct || beside === null, run: () => { if (beside !== null) server.download(beside); } },
    { id: 'download-to', group: 'open', label: t("다른 폴더로 내려받기…", "Download to another folder…"), disabled: cannotCopy || cannotAct, run: () => server.download() },
    { id: 'server-terminal', group: 'commands', label: t("여기서 SSH 터미널 열기", "Open an SSH terminal here"), onFolder: true, run: () => server.terminal() },
    { id: 'copy', group: 'clipboard', label: shortcutLabel('copy'), shortcut: 'Ctrl+C', disabled: cannotCopy || cannotAct, run: () => run.transfer('copy') },
    { id: 'cut', group: 'clipboard', label: shortcutLabel('cut'), shortcut: 'Ctrl+X', disabled: cannotCopy || cannotAct, run: () => run.transfer('move') },
    { id: 'paste', group: 'clipboard', label: shortcutLabel('paste'), shortcut: 'Ctrl+V', onFolder: true, disabled: cannotCopy, run: () => run.transfer('paste') },
    { id: 'absolute-path', group: 'clipboard', label: only?.locked ? t("이름 복사", "Copy name") : t("서버 경로 복사", "Copy server path"), shortcut: 'Ctrl+Shift+C',
      description: only?.locked ? t("이름에 경로로 쓸 수 없는 글자가 있어 이름만 복사합니다.", "The name has characters no path can hold, so only the name is copied.")
        : t("선택 항목의 서버 안 경로를 텍스트로 복사합니다. 여러 항목은 한 줄씩 복사합니다.", "Copy the paths of selected items on the server as text, one item per line."),
      disabled: !steady || selected > MAX_ITEMS_AT_ONCE, run: () => run.native('absolute_path') },
    ...(projectRoot && namesBelow(projectRoot, path) && !only?.locked ? [relativePath(projectRoot, path, !steady || selected > MAX_ITEMS_AT_ONCE, run)] : []),
    { id: 'rename', group: 'organize', label: shortcutLabel('rename'), shortcut: 'F2', disabled: cannotAct || selected !== 1, run: () => run.file('rename') },
    // OpenSSH for Windows only knows whether a file can be written to. Its drives are at the top.
    ...(hasDrive(only?.kind === 'folder' && !only.locked ? joinRemote(path, only.name) : path) ? [] : [{ id: 'permissions', group: 'organize' as const, label: t("권한 바꾸기…", "Change permissions…"), disabled: cannotAct, run: () => server.permissions() }]),
    { id: 'delete', group: 'organize', label: t("서버에서 영구 삭제…", "Delete from the server…"), shortcut: 'Shift+Delete', disabled: cannotAct, run: () => run.file('delete') },
    { id: 'new-folder', group: 'create', label: t("새 폴더", "New folder"), disabled: !steady, run: () => run.file('new_folder') },
    { id: 'new-file', group: 'create', label: t("새 파일", "New file"), description: t("이름과 확장자를 정해 빈 파일을 만듭니다.", "Creates an empty file with the name and extension you choose."), disabled: !steady, run: () => run.file('new_file') },
    { id: 'refresh', group: 'info', label: t("새로 고침", "Refresh"), run: () => run.refresh() },
  ];
  return selected ? items : items.filter(({ id }) => EMPTY_SPACE.has(id));
}

/** The pane's file menu, grouped and ordered as the menu draws it. */
export function buildPaneMenu(context: PaneMenuContext): readonly FileMenuAction[] {
  if (context.server) return buildServerMenu(context, context.server);
  const { selected, focused, steady, transfer, run } = context;
  const empty = selected === 0;
  const one = selected === 1;
  // Shell actions, programs and path copies take a limited number of items at once.
  const nativeLimit = !selected || selected > MAX_ITEMS_AT_ONCE;
  const oneFile = one && focused?.kind === 'file' && focused.selected;
  const shown = (program: string) => context.programs?.has(program) ?? false;
  // The scope is the first part of a command's id, as in `staticVerbKey`.
  const scope = staticVerbKey(selected, focused)?.split(':')[0];
  const verbs = (context.commands ?? []).filter(verb => verb.id.startsWith(`${scope}|`) && shown(verb.program));
  const verbAction = (verb: StaticVerb): FileMenuAction => ({ id: `${COMMAND}${verb.id}`, group: 'commands', label: verb.label,
    description: t("Windows에 등록된 명령입니다. 앱 작업 기록과 복구 기능은 적용되지 않습니다.", "A command registered in Windows. App operation history and recovery do not apply."),
    disabled: !steady, run: () => run.staticVerb(verb.id) });
  // An extension's items as they are in the Windows menu, submenus included. A
  // submenu has no number to go by, so its id is its place among its neighbours.
  const extensionActions = (found: ProgramItems, items: readonly ExtensionItem[], place: string): FileMenuAction[] => items.map((item, index) => {
    const { command, label } = item;
    const common = { group: 'commands' as const, label,
      description: t("다른 프로그램이 만든 항목입니다. 앱 작업 기록과 복구 기능은 적용되지 않습니다.", "An item another program adds. App operation history and recovery do not apply."),
      disabled: !steady || !transfer.available || transfer.busy || item.disabled };
    if (command === null) return { ...common, id: `${place}/menu-${index}`, children: extensionActions(found, item.children, `${place}/menu-${index}`), run: () => {} };
    return { ...common, id: `${EXTENSION}${found.class}/${command}`, run: () => run.extensionItem({ program: found.program, class: found.class, command, label }) };
  });
  const moreActions = (more: MorePrograms): readonly FileMenuAction[] => {
    const found = typeof more === 'string' ? [] : more.verbs.map(verbAction);
    if (typeof more !== 'string') more.items.forEach((from, index) => {
      const [first, ...rest] = extensionActions(from, from.items, `${EXTENSION}${from.class}`);
      // A line between programs; the extensions of one program stay together.
      if (first) found.push(found.length && more.items[index - 1]?.program !== from.program ? { ...first, separated: true } : first, ...rest);
    });
    return found.length ? found : [{ id: 'more-note', group: 'commands', disabled: true, run: () => {},
      label: more === 'waiting' ? t("불러오는 중…", "Loading…") : more === 'failed' ? t("항목을 불러오지 못했습니다", "The items could not be loaded") : t("표시할 항목이 없습니다", "Nothing for this selection") }];
  };
  // The current folder from its empty space, the selection otherwise.
  const editor = (id: string, program: ItemProgram, label: string): FileMenuAction => ({ id, group: 'open', label,
    disabled: !steady || (!empty && nativeLimit), run: () => empty ? run.openFolderIn(program) : run.openItemsIn(program) });
  // Top to bottom as drawn; a separator falls between neighbouring groups.
  const items: FileMenuAction[] = [
    { id: 'open', group: 'open', label: t("열기", "Open"), opens: true, disabled: !steady || !one, run: () => run.open() },
    ...(oneFile ? [{ id: 'open-with', group: 'open' as const, label: t("연결 프로그램…", "Open with…"), opens: true, disabled: !steady, run: () => run.open('open_with') }] : []),
    ...(oneFile && ELEVATABLE.test(focused.name) ? [{ id: 'run-as', group: 'open' as const, label: t("관리자 권한으로 실행", "Run as administrator"), opens: true, disabled: !steady, run: () => run.open('run_as') }] : []),
    ...(empty ? [
      { id: 'folder-explorer', group: 'open' as const, label: t("탐색기에서 해당 폴더 열기", "Open this folder in Explorer"), disabled: !steady, run: () => run.openFolderIn('explorer') },
      ...(shown('powershell7') ? [{ id: 'folder-powershell7', group: 'open' as const, label: t("PowerShell 7 열기", "Open PowerShell 7"), description: t("현재 폴더에서 따로 설치한 PowerShell 7(pwsh)을 엽니다.", "Opens the separately installed PowerShell 7 (pwsh) in the current folder."), disabled: !steady, run: () => run.openFolderIn('powershell7') }] : []),
      ...(shown('powershell') ? [{ id: 'folder-powershell', group: 'open' as const, label: t("Windows PowerShell 열기", "Open Windows PowerShell"), description: t("현재 폴더에서 Windows에 포함된 PowerShell 5.1을 엽니다.", "Opens PowerShell 5.1, which comes with Windows, in the current folder."), disabled: !steady, run: () => run.openFolderIn('powershell') }] : []),
    ] : []),
    ...(shown('vscode') ? [editor('vscode', 'vscode', t("VS Code로 열기", "Open in VS Code"))] : []),
    ...(shown('visual_studio') ? [editor('visual-studio', 'visual_studio', t("Visual Studio로 열기", "Open in Visual Studio"))] : []),
    { id: 'reveal', group: 'open', label: t("탐색기에서 선택 항목 보기", "Show selected items in Explorer"), disabled: !steady || nativeLimit, run: () => run.native('reveal') },
    { id: 'windows-menu', group: 'open', label: t("Windows 메뉴 보기", "Show Windows menu"),
      description: t("Windows가 처리하는 메뉴입니다. 앱 작업 기록과 복구 기능은 적용되지 않습니다.", "Windows handles these actions. App operation history and recovery do not apply.") + (empty ? '' : t(" Shift+우클릭으로 바로 열 수 있습니다.", " Shift+right-click opens it directly.")),
      disabled: !steady || transfer.busy || (empty ? !transfer.available : nativeLimit), run: at => run.windowsMenu(at) },
    ...verbs.map(verbAction),
    ...(context.more === undefined ? [] : [{ id: 'more-programs', group: 'commands' as const, label: t("프로그램 더 보기", "More programs"), children: moreActions(context.more), disabled: !steady, run: () => {} }]),
    { id: 'copy', group: 'clipboard', label: shortcutLabel('copy'), shortcut: 'Ctrl+C', disabled: !steady || !transfer.available || transfer.busy || !selected, run: () => run.transfer('copy') },
    { id: 'cut', group: 'clipboard', label: shortcutLabel('cut'), shortcut: 'Ctrl+X', disabled: !steady || !transfer.available || transfer.busy || !selected, run: () => run.transfer('move') },
    { id: 'paste', group: 'clipboard', label: shortcutLabel('paste'), shortcut: 'Ctrl+V', onFolder: true, disabled: !steady || !transfer.available || transfer.busy, run: () => run.transfer('paste') },
    { id: 'absolute-path', group: 'clipboard', label: shortcutLabel('absolute-path'), shortcut: 'Ctrl+Shift+C',
      description: t("선택 항목의 전체 경로를 텍스트로 복사합니다. 여러 항목은 한 줄씩 복사합니다.", "Copy the full paths of selected items as text, one item per line."),
      disabled: !steady || !transfer.available || transfer.busy || nativeLimit, run: () => run.native('absolute_path') },
    relativePath(context.projectRoot, context.path, !steady || !context.path || !transfer.available || transfer.busy || nativeLimit, run),
    { id: 'copy-to', group: 'organize', label: t("복사...", "Copy to..."), description: t("대상 폴더를 정해 복사합니다.", "Copy to a folder you choose."), disabled: !steady || !selected, run: () => run.file('copy') },
    { id: 'move-to', group: 'organize', label: t("이동...", "Move to..."), description: t("대상 폴더를 정해 이동합니다.", "Move to a folder you choose."), disabled: !steady || !selected, run: () => run.file('move') },
    { id: 'rename', group: 'organize', label: shortcutLabel('rename'), shortcut: 'F2', disabled: !steady || !one, run: () => run.file('rename') },
    { id: 'recycle', group: 'organize', label: shortcutLabel('recycle'), shortcut: 'Delete', disabled: !steady || !context.recycleEligible || !selected, run: () => run.file('recycle') },
    { id: 'delete', group: 'organize', label: shortcutLabel('delete'), shortcut: 'Shift+Delete', disabled: !steady || !context.recycleEligible || !selected, run: () => run.file('delete') },
    { id: 'compress', group: 'organize', label: t("압축하기…", "Compress…"), disabled: !steady || !selected || selected > MAX_FILE_ACTION_ITEMS, run: () => run.file('compress') },
    ...(one && ARCHIVE.test(focused?.name ?? '') ? [{ id: 'extract', group: 'organize' as const, label: t("압축 해제…", "Extract…"), disabled: !steady, run: () => run.file('extract') }] : []),
    { id: 'new-folder', group: 'create', label: t("새 폴더", "New folder"), disabled: !steady, run: () => run.file('new_folder') },
    { id: 'new-file', group: 'create', label: t("새 파일", "New file"), description: t("이름과 확장자를 정해 빈 파일을 만듭니다.", "Creates an empty file with the name and extension you choose."), disabled: !steady, run: () => run.file('new_file') },
    { id: 'properties', group: 'info', label: shortcutLabel('properties'), shortcut: 'Alt+Enter', disabled: !steady || !one, run: () => run.native('properties') },
    { id: 'refresh', group: 'info', label: t("새로 고침", "Refresh"), run: () => run.refresh() },
  ];
  return empty ? items.filter(item => EMPTY_SPACE.has(item.id) || item.id.startsWith(COMMAND)) : items;
}

/**
 * Which registered commands a menu shows: the folder background's with nothing
 * selected, the folders' or one file name extension's for a single selected
 * item, and none for several items or a link.
 */
export function staticVerbKey(selected: number, focused: PaneMenuEntry | undefined): string | null {
  if (selected === 0) return 'background';
  if (selected !== 1 || !focused?.selected) return null;
  if (focused.kind === 'folder') return 'folder';
  if (focused.kind !== 'file') return null;
  const dot = focused.name.lastIndexOf('.');
  return `file:${dot < 0 ? '' : focused.name.slice(dot + 1).toLowerCase()}`;
}

// The commands registered for one file type rarely change while the app runs; ask
// Windows once per file name extension in each session.
const staticVerbCache = new Map<string, readonly StaticVerb[]>();
export const cachedStaticVerbs = (key: string) => staticVerbCache.get(key);
export const rememberStaticVerbs = (key: string, verbs: readonly StaticVerb[]) => { staticVerbCache.set(key, verbs); };
/** Asks Windows again for the commands of `key`, or for all of them without one. */
export const forgetStaticVerbs = (key?: string) => { if (key === undefined) staticVerbCache.clear(); else staticVerbCache.delete(key); };
