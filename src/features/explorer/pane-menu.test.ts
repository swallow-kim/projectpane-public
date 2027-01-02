import { describe, expect, it, vi } from 'vitest';
import { buildPaneMenu, staticVerbKey, type PaneMenuContext } from './pane-menu';
import { findMenuAction, type FileMenuAction } from './FileContextMenu';

const context = (overrides: Partial<PaneMenuContext> = {}): PaneMenuContext => ({
  selected: 1, focused: { name: 'a.txt', kind: 'file', selected: true }, steady: true,
  transfer: { available: true, busy: false }, path: 'C:\\Work', recycleEligible: true,
  run: { open: vi.fn(), native: vi.fn(), windowsMenu: vi.fn(), transfer: vi.fn(), file: vi.fn(), openFolderIn: vi.fn(), openItemsIn: vi.fn(), staticVerb: vi.fn(), extensionItem: vi.fn(), refresh: vi.fn() },
  ...overrides,
});
const labels = (actions: readonly FileMenuAction[]) => actions.map(action => action.label);
const item = (actions: readonly FileMenuAction[], label: string) => actions.find(action => action.label === label);

describe('pane menu', () => {
  it('groups appear in the fixed order', () => {
    const groups = buildPaneMenu(context()).map(action => action.group);
    expect(groups.filter((group, index) => group !== groups[index - 1])).toEqual(['open', 'clipboard', 'organize', 'create', 'info']);
  });

  it('open with shows for exactly one file', () => {
    expect(labels(buildPaneMenu(context()))).toContain('연결 프로그램…');
    expect(labels(buildPaneMenu(context({ focused: { name: 'dir', kind: 'folder', selected: true } })))).not.toContain('연결 프로그램…');
    expect(labels(buildPaneMenu(context({ selected: 2 })))).not.toContain('연결 프로그램…');
  });

  it('run as administrator shows for exe, bat, cmd and msi only', () => {
    for (const name of ['a.exe', 'A.BAT', 'a.cmd', 'a.msi']) {
      expect(labels(buildPaneMenu(context({ focused: { name, kind: 'file', selected: true } })))).toContain('관리자 권한으로 실행');
    }
    for (const name of ['a.txt', 'exe', 'a.exe.txt']) {
      expect(labels(buildPaneMenu(context({ focused: { name, kind: 'file', selected: true } })))).not.toContain('관리자 권한으로 실행');
    }
  });

  it('the empty-space menu is short', () => {
    expect(labels(buildPaneMenu(context({ selected: 0, focused: undefined })))).toEqual(['탐색기에서 해당 폴더 열기', 'Windows 메뉴 보기', '붙여넣기', '새 폴더', '새 파일', '새로 고침']);
  });

  it('the empty-space menu opens the folder itself and its Windows menu', () => {
    const menu = context({ selected: 0, focused: undefined });
    const actions = buildPaneMenu(menu);
    item(actions, '탐색기에서 해당 폴더 열기')?.run(); item(actions, 'Windows 메뉴 보기')?.run({ x: 1, y: 2 });
    expect(vi.mocked(menu.run.openFolderIn).mock.calls).toEqual([['explorer']]);
    expect(menu.run.windowsMenu).toHaveBeenCalledWith({ x: 1, y: 2 });
    expect(item(actions, 'Windows 메뉴 보기')?.disabled).toBe(false);
    expect(item(actions, 'Windows 메뉴 보기')?.description).not.toContain('Shift');
    // A selection keeps its own "show in Explorer" instead.
    expect(labels(buildPaneMenu(context()))).not.toContain('탐색기에서 해당 폴더 열기');
  });

  it('the empty-space menu opens the folder in the programs that are turned on', () => {
    const menu = context({ selected: 0, focused: undefined, programs: new Set(['visual_studio', 'vscode', 'powershell', 'powershell7']) });
    const actions = buildPaneMenu(menu);
    expect(labels(actions).slice(0, 6)).toEqual(['탐색기에서 해당 폴더 열기', 'PowerShell 7 열기', 'Windows PowerShell 열기', 'VS Code로 열기', 'Visual Studio로 열기', 'Windows 메뉴 보기']);
    for (const action of actions.slice(1, 5)) action.run();
    expect(vi.mocked(menu.run.openFolderIn).mock.calls).toEqual([['powershell7'], ['powershell'], ['vscode'], ['visual_studio']]);
    expect(labels(buildPaneMenu(context({ selected: 0, focused: undefined, programs: new Set(['vscode']) }))).slice(0, 3)).toEqual(['탐색기에서 해당 폴더 열기', 'VS Code로 열기', 'Windows 메뉴 보기']);
  });

  it('the file menu opens the selection in the editors that are turned on', () => {
    const programs = new Set(['vscode', 'visual_studio']);
    const menu = context({ programs });
    const actions = buildPaneMenu(menu);
    expect(labels(actions).slice(0, 5)).toEqual(['열기', '연결 프로그램…', 'VS Code로 열기', 'Visual Studio로 열기', '탐색기에서 선택 항목 보기']);
    item(actions, 'VS Code로 열기')?.run(); item(actions, 'Visual Studio로 열기')?.run();
    expect(vi.mocked(menu.run.openItemsIn).mock.calls).toEqual([['vscode'], ['visual_studio']]);
    expect(menu.run.openFolderIn).not.toHaveBeenCalled();
    const disabled = (selected: number) => ['VS Code로 열기', 'Visual Studio로 열기'].map(label => item(buildPaneMenu(context({ selected, programs })), label)?.disabled);
    expect(disabled(128)).toEqual([false, false]);
    expect(disabled(129)).toEqual([true, true]);
    expect(labels(buildPaneMenu(context()))).not.toContain('VS Code로 열기');
  });

  it('a registered command shows only for its kind of item and while its program is turned on', () => {
    const command = (scope: string, name: string) => ({ id: `${scope}|${name}`, label: `${name} ${scope}`, program: `verb:${name}` });
    const commands = [command('file', 'scan'), command('folder', 'git'), command('background', 'git')];
    const programs = new Set(['verb:git', 'verb:scan']);
    const shown = (overrides: Partial<PaneMenuContext>) => labels(buildPaneMenu(context({ commands, programs, ...overrides })).filter(action => action.group === 'commands'));
    expect(shown({ selected: 0, focused: undefined })).toEqual(['git background']);
    expect(shown({ focused: { name: 'dir', kind: 'folder', selected: true } })).toEqual(['git folder']);
    expect(shown({})).toEqual(['scan file']);
    expect(shown({ selected: 2 })).toEqual([]);
    expect(shown({ programs: new Set(['verb:git']) })).toEqual([]);
    expect(shown({ programs: undefined })).toEqual([]);
  });

  describe('more programs', () => {
    const MORE = '프로그램 더 보기';
    const extension = { program: 'ext:alzip', class: '{4EB37360-49E8-11D3-95B5-004033382980}' };
    const leaf = (label: string, command: number, disabled = false) => ({ label, command, disabled, children: [] });
    const items = [{ ...extension, items: [leaf('Zip', 1), { label: 'Compare Using', command: null, disabled: false, children: [leaf('Text', 2), leaf('Hex', 3, true)] }] }];
    const verbs = [{ id: 'file|convert', label: 'Convert', program: 'verb-type' }];
    const children = (overrides: Partial<PaneMenuContext>) => item(buildPaneMenu(context(overrides)), MORE)?.children;

    it('is one item after the registered commands, whatever the programs have answered', () => {
      const commands = [{ id: 'file|scan', label: 'Scan', program: 'verb:scan' }];
      const programs = new Set(['verb:scan']);
      for (const more of ['waiting', 'failed', { verbs: [], items: [] }, { verbs, items }] as const) {
        expect(labels(buildPaneMenu(context({ commands, programs, more })).filter(action => action.group === 'commands'))).toEqual(['Scan', MORE]);
        expect(labels(buildPaneMenu(context({ selected: 0, focused: undefined, more })))).toContain(MORE);
      }
      expect(labels(buildPaneMenu(context()))).not.toContain(MORE);
    });
    it('says that it waits, failed or has nothing', () => {
      const note = (more: PaneMenuContext['more']) => children({ more })?.map(child => [child.label, child.disabled]);
      expect(note('waiting')).toEqual([['불러오는 중…', true]]);
      expect(note('failed')).toEqual([['항목을 불러오지 못했습니다', true]]);
      expect(note({ verbs: [], items: [] })).toEqual([['표시할 항목이 없습니다', true]]);
    });
    it('lists the commands for the file type and the items of extensions with their submenus', () => {
      const menu = context({ more: { verbs, items } });
      const actions = buildPaneMenu(menu);
      const found = item(actions, MORE)?.children ?? [];
      expect(labels(found)).toEqual(['Convert', 'Zip', 'Compare Using']);
      expect(item(found, 'Compare Using')?.children?.map(child => [child.label, child.disabled])).toEqual([['Text', false], ['Hex', true]]);
      expect(findMenuAction(actions, `ext/${extension.class}/2`)?.label).toBe('Text');
      expect(findMenuAction(actions, 'ext/none/2')).toBeUndefined();
      findMenuAction(actions, `ext/${extension.class}/2`)?.run();
      expect(vi.mocked(menu.run.extensionItem).mock.calls).toEqual([[{ ...extension, command: 2, label: 'Text' }]]);
      item(found, 'Convert')?.run();
      expect(menu.run.staticVerb).toHaveBeenCalledWith('file|convert');
    });
    it('starts each program with a separator, but not each extension of one program', () => {
      const from = (program: string, digit: number, label: string) => ({ program, class: `{4EB37360-49E8-11D3-95B5-00403338298${digit}}`, items: [leaf(label, 1), leaf(`${label} 2`, 2)] });
      const found = children({ more: { verbs, items: [from('ext:acrobat', 1, 'Edit'), from('ext:acrobat', 2, 'Share'), from('ext:alzip', 3, 'Zip')] } }) ?? [];
      expect(found.filter(child => child.separated).map(child => child.label)).toEqual(['Edit', 'Zip']);
      expect(children({ more: { verbs: [], items: [from('ext:alzip', 3, 'Zip')] } })?.some(child => child.separated)).toBe(false);
    });
    it('is disabled while the menu cannot act on the files', () => {
      expect(item(buildPaneMenu(context({ more: 'waiting', steady: false })), MORE)?.disabled).toBe(true);
      expect(item(buildPaneMenu(context({ more: 'waiting' })), MORE)?.disabled).toBe(false);
    });
    it('its items wait for a running file operation, like the Windows menu', () => {
      const busy = children({ more: { verbs: [], items }, transfer: { available: true, busy: true } }) ?? [];
      expect([item(busy, 'Zip')?.disabled, item(busy, 'Compare Using')?.children?.[0]?.disabled]).toEqual([true, true]);
    });
  });

  describe('on a server', () => {
    const onServer = () => ({ beside: 'C:\\Downloads', terminal: vi.fn(), download: vi.fn(), permissions: vi.fn() });
    const server = (overrides: Partial<PaneMenuContext> = {}) => context({ path: 'sftp://test-server/var/www', server: onServer(), recycleEligible: false, ...overrides });
    const folder = { name: 'shop', kind: 'folder', selected: true } as const;
    const some = ['옆 패널로 내려받기', '다른 폴더로 내려받기…', '여기서 SSH 터미널 열기', '복사', '잘라내기', '붙여넣기', '서버 경로 복사', '이름 변경', '권한 바꾸기…', '서버에서 영구 삭제…', '새 폴더', '새 파일', '새로 고침'];
    const refused = (overrides: Partial<PaneMenuContext>) => labels(buildPaneMenu(server(overrides)).filter(action => action.disabled));

    it('has what works there, and nothing of Windows or its programs', () => {
      const windows = { programs: new Set(['vscode', 'visual_studio', 'powershell', 'verb:git']), more: 'waiting', projectRoot: 'C:\\Work',
        commands: [{ id: 'folder|git', label: 'git', program: 'verb:git' }, { id: 'background|git', label: 'git', program: 'verb:git' }] } as const;
      const shown = (overrides: Partial<PaneMenuContext>) => labels(buildPaneMenu(server({ ...windows, ...overrides })));
      expect(shown({ focused: folder })).toEqual(['열기', ...some]);
      expect(shown({ selected: 0, focused: undefined })).toEqual(['여기서 SSH 터미널 열기', '붙여넣기', '새 폴더', '새 파일', '새로 고침']);
      expect(shown({})).toEqual(['편집 (저장하면 올림)', '연결 프로그램…', ...some]);
      // Nothing opens a link that leads nowhere, or several files at once.
      for (const overrides of [{ focused: { name: 'old', kind: 'link', selected: true } }, { selected: 2 }] as const) expect(shown(overrides)).toEqual(some);
    });
    it('opens a file to edit it, with the editor of the settings or another one', () => {
      const menu = server(), actions = buildPaneMenu(menu);
      for (const label of ['편집 (저장하면 올림)', '연결 프로그램…']) { expect(item(actions, label)?.opens, label).toBe(true); item(actions, label)?.run(); }
      expect(vi.mocked(menu.run.open).mock.calls).toEqual([[], ['open_with']]);
    });
    it('has no permissions to change where the server has Windows', () => {
      const two = (path: string) => labels(buildPaneMenu(server({ path, selected: 2 })));
      for (const path of ['sftp://test-server/C:/Users', 'sftp://test-server/d:']) expect(two(path)).toEqual(some.filter(label => label !== '권한 바꾸기…'));
      for (const path of ['sftp://test-server/', 'sftp://test-server/srv/C:/Users', 'sftp://test-server/C:x']) expect(two(path)).toEqual(some);
      // Its drives are at the top.
      const menuFor = (path: string) => labels(buildPaneMenu(server({ path, focused: { name: 'C:', kind: 'folder', selected: true } })));
      expect(menuFor('sftp://test-server/')).toEqual(['열기', ...some.filter(label => label !== '권한 바꾸기…')]);
      expect(menuFor('sftp://test-server/srv')).toEqual(['열기', ...some]);
    });
    it('does each thing in its own way', () => {
      const menu = server();
      const actions = buildPaneMenu(menu);
      expect(refused({})).toEqual([]);
      for (const action of actions) action.run();
      expect(vi.mocked(menu.run.transfer).mock.calls).toEqual([['copy'], ['move'], ['paste']]);
      expect(vi.mocked(menu.run.file).mock.calls).toEqual([['rename'], ['delete'], ['new_folder'], ['new_file']]);
      expect(vi.mocked(menu.server!.download).mock.calls).toEqual([['C:\\Downloads'], []]);
      expect(menu.server!.permissions).toHaveBeenCalledTimes(1);
      expect(menu.run.native).toHaveBeenCalledExactlyOnceWith('absolute_path');
      expect(menu.run.refresh).toHaveBeenCalledTimes(1);
      expect(actions.filter(({ shortcut }) => shortcut).map(({ label, shortcut }) => [label, shortcut])).toEqual([['복사', 'Ctrl+C'], ['잘라내기', 'Ctrl+X'], ['붙여넣기', 'Ctrl+V'], ['서버 경로 복사', 'Ctrl+Shift+C'], ['이름 변경', 'F2'], ['서버에서 영구 삭제…', 'Shift+Delete']]);
    });
    it('downloads beside only to a folder of this PC', () => {
      const beside = (path: string | null) => item(buildPaneMenu(server({ server: { ...onServer(), beside: path } })), '옆 패널로 내려받기');
      expect([beside('C:\\Downloads')?.disabled, beside('C:\\Downloads')?.description]).toEqual([false, 'C:\\Downloads 폴더에 내려받습니다.']);
      expect([beside(null)?.disabled, beside(null)?.description]).toEqual([true, '옆 패널에 이 PC의 폴더를 열면 쓸 수 있습니다.']);
    });
    it('waits for a transfer that is being prepared, and for the list', () => {
      const transfers = ['옆 패널로 내려받기', '다른 폴더로 내려받기…', '복사', '잘라내기', '붙여넣기'];
      expect(refused({ transfer: { available: true, busy: true } })).toEqual(transfers);
      expect(refused({ transfer: { available: false, busy: false } })).toEqual(transfers);
      expect(refused({ steady: false })).toEqual(['편집 (저장하면 올림)', '연결 프로그램…', ...some].filter(label => !['여기서 SSH 터미널 열기', '새로 고침'].includes(label)));
      expect(refused({ selected: 2 })).toEqual(['이름 변경']);
    });
    it('opens the terminal in the shown folder, whatever is selected', () => {
      const menu = server({ focused: folder });
      const terminal = item(buildPaneMenu(menu), '여기서 SSH 터미널 열기');
      expect(terminal?.onFolder).toBe(true);
      terminal?.run();
      expect(menu.server!.terminal).toHaveBeenCalledTimes(1);
      expect(menu.run.open).not.toHaveBeenCalled();
    });
    it('copies paths with the shortcut of the PC', () => {
      const menu = server({ selected: 128 });
      const copy = item(buildPaneMenu(menu), '서버 경로 복사');
      expect([copy?.shortcut, copy?.id, copy?.disabled]).toEqual(['Ctrl+Shift+C', 'absolute-path', false]);
      copy?.run();
      expect(menu.run.native).toHaveBeenCalledWith('absolute_path');
      expect(item(buildPaneMenu(server({ selected: 129 })), '서버 경로 복사')?.disabled).toBe(true);
      expect(item(buildPaneMenu(server({ steady: false })), '서버 경로 복사')?.disabled).toBe(true);
    });
    it('copies paths from the root of the project on while it shows a folder in there', () => {
      const LABEL = '상대경로 복사 (프로젝트 루트 기준)', root = 'sftp://test-server/var';
      const menu = server({ projectRoot: root, selected: 2 }), actions = buildPaneMenu(menu);
      expect(labels(actions)).toEqual(some.flatMap(label => label === '서버 경로 복사' ? [label, LABEL] : [label]));
      expect(item(actions, LABEL)).toMatchObject({ id: 'relative-path', disabled: false, description: `프로젝트 루트 기준: ${root} · 여러 항목은 한 줄씩 복사합니다.` });
      item(actions, LABEL)?.run();
      expect(vi.mocked(menu.run.native).mock.calls).toEqual([['relative_path']]);
      const relative = (overrides: Partial<PaneMenuContext>) => item(buildPaneMenu(server({ projectRoot: root, ...overrides })), LABEL);
      for (const overrides of [{ selected: 129 }, { steady: false }]) expect(relative(overrides)?.disabled).toBe(true);
      // No path can hold that name, and the others are not in the root.
      for (const overrides of [{ focused: { name: 'a\\xFFb', kind: 'folder', selected: true, locked: true } }, { path: 'sftp://test-server/srv' }, { path: 'sftp://nas/var/www' }, { projectRoot: undefined }] as const) expect(relative(overrides)).toBeUndefined();
    });
    it('only copies a name that no path can hold', () => {
      const locked = { name: 'a\\xFFb', kind: 'folder', selected: true, locked: true } as const;
      const alone = buildPaneMenu(server({ focused: locked }));
      expect(labels(alone)).toEqual(some.map(label => label === '서버 경로 복사' ? '이름 복사' : label));
      expect(labels(alone.filter(({ disabled }) => !disabled))).toEqual(['여기서 SSH 터미널 열기', '붙여넣기', '이름 복사', '새 폴더', '새 파일', '새로 고침']);
      // The others of the selection may have good names.
      expect(labels(buildPaneMenu(server({ focused: locked, selected: 2 })))).toEqual(some);
      expect(refused({ focused: locked, selected: 2 })).toEqual(['이름 변경']);
    });
  });

  it('shortcuts keep their actions', () => {
    const menu = context();
    const actions = buildPaneMenu(menu);
    const shortcut = (key: FileMenuAction['shortcut']) => actions.find(action => action.shortcut === key);
    expect(shortcut('F2')?.label).toBe('이름 변경');
    expect(shortcut('Delete')?.label).toBe('휴지통으로 이동');
    expect(shortcut('Alt+Enter')?.label).toBe('Windows 속성');
    shortcut('F2')?.run(); shortcut('Delete')?.run(); shortcut('Alt+Enter')?.run();
    expect(menu.run.file).toHaveBeenNthCalledWith(1, 'rename');
    expect(menu.run.file).toHaveBeenNthCalledWith(2, 'recycle');
    expect(menu.run.native).toHaveBeenCalledWith('properties');
  });

  it('the permanent delete item sits under recycle with Shift+Delete', () => {
    const menu = context();
    const organize = buildPaneMenu(menu).filter(action => action.group === 'organize');
    const recycle = organize.findIndex(action => action.label === '휴지통으로 이동');
    const permanent = organize[recycle + 1];
    expect(recycle).toBeGreaterThanOrEqual(0);
    expect(permanent?.label).toBe('영구 삭제');
    expect(permanent?.shortcut).toBe('Shift+Delete');
    expect(permanent?.disabled).toBe(false);
    permanent?.run();
    expect(menu.run.file).toHaveBeenCalledWith('delete');
    const link = buildPaneMenu(context({ focused: { name: 'a.lnk', kind: 'link', selected: true }, recycleEligible: false }));
    expect(item(link, '휴지통으로 이동')?.disabled).toBe(true);
    expect(item(link, '영구 삭제')?.disabled).toBe(true);
  });

  it('open, open with and run as administrator pass their launch verb', () => {
    const menu = context({ focused: { name: 'setup.exe', kind: 'file', selected: true } });
    const actions = buildPaneMenu(menu);
    item(actions, '열기')?.run(); item(actions, '연결 프로그램…')?.run(); item(actions, '관리자 권한으로 실행')?.run();
    expect(vi.mocked(menu.run.open).mock.calls).toEqual([[], ['open_with'], ['run_as']]);
  });

  it('registered commands are listed in the menu itself, in a group of their own', () => {
    const menu = context({ commands: [{ id: 'file|code', label: 'Code로 열기', program: 'verb:code' }, { id: 'file|scan', label: 'Scan', program: 'verb:scan' }], programs: new Set(['verb:code', 'verb:scan']) });
    const actions = buildPaneMenu(menu);
    expect(actions.filter(action => action.group === 'commands').map(action => action.label)).toEqual(['Code로 열기', 'Scan']);
    const groups = actions.map(action => action.group);
    expect(groups.filter((group, index) => group !== groups[index - 1])).toEqual(['open', 'commands', 'clipboard', 'organize', 'create', 'info']);
    const code = item(actions, 'Code로 열기');
    expect(code?.description).toContain('Windows에 등록된 명령입니다. 앱 작업 기록과 복구 기능은 적용되지 않습니다.');
    code?.run();
    expect(menu.run.staticVerb).toHaveBeenCalledWith('file|code');
    expect(buildPaneMenu(context({ commands: [] })).some(action => action.group === 'commands')).toBe(false);
  });

  it('the empty-space menu lists the folder background commands between the folder items and paste', () => {
    const actions = buildPaneMenu(context({ selected: 0, focused: undefined, commands: [{ id: 'background|git_shell', label: 'Open Git Bash here', program: 'verb:git_shell' }], programs: new Set(['powershell7', 'verb:git_shell']) }));
    expect(labels(actions)).toEqual(['탐색기에서 해당 폴더 열기', 'PowerShell 7 열기', 'Windows 메뉴 보기', 'Open Git Bash here', '붙여넣기', '새 폴더', '새 파일', '새로 고침']);
    expect(actions.map(action => action.group)).toEqual(['open', 'open', 'open', 'commands', 'clipboard', 'create', 'create', 'info']);
  });

  it('the clipboard group is copy, cut, paste and the two path copies', () => {
    const ids = buildPaneMenu(context({ selected: 1 })).filter(item => item.group === 'clipboard').map(item => item.id);
    expect(ids).toEqual(['copy', 'cut', 'paste', 'absolute-path', 'relative-path']);
  });

  it('empty space keeps paste and drops the Windows paste item', () => {
    expect(buildPaneMenu(context({ selected: 0 })).map(item => item.id)).toEqual(['folder-explorer', 'windows-menu', 'paste', 'new-folder', 'new-file', 'refresh']);
  });

  it('paste stays enabled without an app record', () => {
    expect(buildPaneMenu(context({ selected: 0 })).find(item => item.id === 'paste')?.disabled).toBe(false);
  });

  it('clipboard items show their shortcuts', () => {
    const byId = new Map(buildPaneMenu(context({ selected: 1 })).map(item => [item.id, item.shortcut]));
    expect([byId.get('copy'), byId.get('cut'), byId.get('paste'), byId.get('absolute-path')]).toEqual(['Ctrl+C', 'Ctrl+X', 'Ctrl+V', 'Ctrl+Shift+C']);
  });

  it('every action has a unique id', () => {
    const actions = buildPaneMenu(context({ focused: { name: 'a.zip', kind: 'file', selected: true }, commands: [{ id: 'file|code', label: 'Code', program: 'verb:code' }, { id: 'file|copy', label: 'Copy', program: 'verb:copy' }], programs: new Set(['vscode', 'visual_studio', 'verb:code', 'verb:copy']) }));
    const ids = actions.map(action => action.id);
    expect(new Set(ids).size).toBe(ids.length);
  });
});

describe('static verb key', () => {
  it('names the folder background, a folder, or a file extension', () => {
    expect(staticVerbKey(0, undefined)).toBe('background');
    expect(staticVerbKey(1, { name: 'dir', kind: 'folder', selected: true })).toBe('folder');
    expect(staticVerbKey(1, { name: 'A.TXT', kind: 'file', selected: true })).toBe('file:txt');
    expect(staticVerbKey(1, { name: '.gitignore', kind: 'file', selected: true })).toBe('file:gitignore');
    expect(staticVerbKey(1, { name: 'README', kind: 'file', selected: true })).toBe('file:');
  });
  it('has no key for several items, links or an unselected focus', () => {
    expect(staticVerbKey(2, { name: 'a.txt', kind: 'file', selected: true })).toBeNull();
    expect(staticVerbKey(1, { name: 'a.lnk', kind: 'link', selected: true })).toBeNull();
    expect(staticVerbKey(1, { name: 'a.txt', kind: 'file', selected: false })).toBeNull();
    expect(staticVerbKey(1, undefined)).toBeNull();
  });
});
