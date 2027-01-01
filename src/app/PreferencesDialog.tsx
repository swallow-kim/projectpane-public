import { t, useLanguage } from '../shared/i18n';
import { useEffect, useId, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { usePreference, writePreference, type Preferences } from '../shared/preferences';
import { LanguageControl } from '../shared/LanguageControl';
import { logLocation, openLogFolder } from '../shared/client-log';
import { desktop } from '../shared/ipc';
import { REMOTE_SERVERS } from '../shared/features';
import { MenuProgramSettings } from './MenuProgramSettings';

/** App settings that take effect at once, without a reload. */
export function PreferencesDialog({ close, version }: { readonly close: () => void; /** The running version and its release date, as the status bar shows them. */ readonly version?: string | null }) {
  useLanguage();
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  const theme = usePreference('theme');
  const contextMenu = usePreference('contextMenu');
  const typing = usePreference('typing');
  const rename = usePreference('rename');
  const remoteEditor = usePreference('remoteEditor');
  const shellMenuPrebuild = usePreference('shellMenuPrebuild');
  const incrementalWatch = usePreference('incrementalWatch');
  const diagnostics = usePreference('diagnostics');
  const [saveFailed, setSaveFailed] = useState(false);
  const [logDirectory, setLogDirectory] = useState<string | null>(null);
  const [openFailed, setOpenFailed] = useState(false);
  useEffect(() => {
    let live = true;
    void logLocation().then(location => { if (live) setLogDirectory(location?.directory ?? null); });
    return () => { live = false; };
  }, []);
  useEffect(() => {
    // Closing returns focus to the control that opened the dialog.
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    dialog.current?.showModal();
    return () => { if (opener?.isConnected) opener.focus({ preventScroll: true }); };
  }, []);
  const save = <K extends keyof Preferences>(key: K, value: Preferences[K]) => setSaveFailed(!writePreference(key, value));
  return createPortal(<dialog ref={dialog} className="operation-dialog preferences-dialog" aria-labelledby={`${id}-title`}
    onCancel={event => { event.preventDefault(); close(); }} onKeyDown={event => event.stopPropagation()}>
    <h2 id={`${id}-title`}>{t("설정", "Settings")}</h2>
    {saveFailed && <p role="alert">{t("설정을 저장하지 못했습니다. 다시 시도하세요.", "The setting could not be saved. Try again.")}</p>}
    <fieldset className="preferences-group">
      <legend>{t("테마", "Theme")}</legend>
      <label><input type="radio" name={`${id}-theme`} checked={theme === 'system'} onChange={() => save('theme', 'system')} />{t("시스템", "System")}</label>
      <label><input type="radio" name={`${id}-theme`} checked={theme === 'light'} onChange={() => save('theme', 'light')} />{t("밝게", "Light")}</label>
      <label><input type="radio" name={`${id}-theme`} checked={theme === 'dark'} onChange={() => save('theme', 'dark')} />{t("어둡게", "Dark")}</label>
      <p>{t("시스템을 고르면 Windows의 밝은 모드와 어두운 모드를 따릅니다.", "System follows the light or dark mode of Windows.")}</p>
    </fieldset>
    <LanguageControl />
    <fieldset className="preferences-group">
      <legend>{t("기본 우클릭 메뉴", "Default right-click menu")}</legend>
      <label><input type="radio" name={`${id}-context-menu`} checked={contextMenu === 'app'} onChange={() => save('contextMenu', 'app')} />ProjectPane</label>
      <label><input type="radio" name={`${id}-context-menu`} checked={contextMenu === 'windows'} onChange={() => save('contextMenu', 'windows')} />Windows</label>
      <p>{t("Windows를 고르면 항목을 우클릭할 때 Windows 메뉴가 열리고, Shift+우클릭으로 ProjectPane 메뉴가 열립니다.", "With Windows, right-clicking an item opens the Windows menu and Shift+right-click opens the ProjectPane menu.")}</p>
    </fieldset>
    {desktop && <MenuProgramSettings save={choices => save('menuPrograms', choices)} />}
    <fieldset className="preferences-group">
      <legend>{t("목록에서 글자를 치면", "When you type in the list")}</legend>
      <label><input type="radio" name={`${id}-typing`} checked={typing === 'filter'} onChange={() => save('typing', 'filter')} />{t("필터 시작", "Start a filter")}</label>
      <label><input type="radio" name={`${id}-typing`} checked={typing === 'jump'} onChange={() => save('typing', 'jump')} />{t("해당 항목으로 이동", "Go to the matching item")}</label>
      <p>{t("이동을 고르면 1초 안에 친 글자로 이름이 시작하는 항목으로 이동하고, 같은 글자를 거듭 치면 다음 항목으로 넘어갑니다.", "When set to go to the matching item, the list moves to the first name that starts with the characters typed within a second; typing the same letter again moves to the next one.")}</p>
    </fieldset>
    <fieldset className="preferences-group">
      <legend>{t("이름 변경", "Rename")}</legend>
      <label><input type="radio" name={`${id}-rename`} checked={rename === 'list'} onChange={() => save('rename', 'list')} />{t("목록에서 바로", "In the list")}</label>
      <label><input type="radio" name={`${id}-rename`} checked={rename === 'dialog'} onChange={() => save('rename', 'dialog')} />{t("창에서", "In a dialog")}</label>
      <p>{t("목록에서는 Enter를 누르거나 다른 곳을 클릭하면 적용되고 Esc를 누르면 취소됩니다. 확장자를 바꾸면 확인 창이 열립니다.", "In the list, Enter or a click elsewhere applies the name and Esc cancels. A changed extension opens a confirmation.")}</p>
    </fieldset>
    {REMOTE_SERVERS && <fieldset className="preferences-group">
      <legend>{t('서버 파일을 여는 편집기', 'Editor for files on servers')}</legend>
      {([['auto', t('자동', 'Automatic')], ['vscode', 'VS Code'], ['notepad', t('메모장', 'Notepad')], ['windows', t('Windows 기본 앱', 'The default app of Windows')]] as const)
        .map(([editor, label]) => <label key={editor}><input type="radio" name={`${id}-remote-editor`} checked={remoteEditor === editor} onChange={() => save('remoteEditor', editor)} />{label}</label>)}
      <p>{t('자동은 VS Code로 열고, VS Code가 없으면 메모장으로 엽니다. 그림이나 문서처럼 텍스트가 아닌 파일은 항상 Windows 기본 앱으로 엽니다.', 'Automatic opens VS Code, or Notepad without it. What is not text, such as a picture or a document, always opens in the default app of Windows.')}</p>
    </fieldset>}
    <label className="preferences-check"><input type="checkbox" checked={shellMenuPrebuild} onChange={event => save('shellMenuPrebuild', event.target.checked)} />{t('앱 메뉴를 열 때 Windows 메뉴를 미리 준비(우클릭마다 Windows 확장이 실행됩니다)', 'Prepare the Windows menu when the app menu opens (Windows extensions run on every right-click)')}</label>
    <label className="preferences-check"><input type="checkbox" checked={incrementalWatch} onChange={event => save('incrementalWatch', event.target.checked)} />{t('폴더 변경을 바뀐 항목만 반영 (실험 기능, 로컬 드라이브만)', 'Apply folder changes item by item (experimental, local drives only)')}</label>
    <p>{t('켜면 감시 중인 폴더가 바뀔 때 전체를 다시 읽지 않고 바뀐 항목만 목록에 넣거나 뺍니다. 변경이 많거나 네트워크 경로이면 지금처럼 전체를 다시 읽습니다.', 'When on, a watched folder that changes is not read again in full; only the changed items are added to or removed from the list. Many changes at once and network paths are still read in full.')}</p>
    <label className="preferences-check"><input type="checkbox" checked={diagnostics} onChange={event => save('diagnostics', event.target.checked)} />{t("상태 표시줄에 탐색 시간 표시 (진단)", "Show navigation times in the status bar (diagnostics)")}</label>
    {logDirectory && <fieldset className="preferences-group preferences-report">
      <legend>{t("문제 보고", "Reporting a problem")}</legend>
      <p>{t("ProjectPane은 이 컴퓨터에 진단 로그를 남깁니다. 문제가 생기면 이 폴더의 파일 세 개(current.jsonl, 1.jsonl, 2.jsonl)와 버전, 한 일의 순서를 전달해 주세요. 로그에는 파일 이름과 경로를 적지 않으며 어디로도 보내지 않습니다.", "ProjectPane keeps a diagnostic log on this computer. To report a problem, send the three files in this folder (current.jsonl, 1.jsonl, 2.jsonl) with the version and the steps you took. The log does not record file names or paths and is not sent anywhere.")}</p>
      <code className="preferences-path">{logDirectory}</code>
      <div><button type="button" onClick={() => { setOpenFailed(false); void openLogFolder().catch(() => setOpenFailed(true)); }}>{t("로그 폴더 열기", "Open log folder")}</button></div>
      {openFailed && <p role="alert">{t("로그 폴더를 열지 못했습니다. 위 경로를 탐색기 주소창에 붙여 넣으세요.", "The log folder could not be opened. Paste the path above into the File Explorer address bar.")}</p>}
    </fieldset>}
    <div className="operation-dialog__actions">{version && <span className="preferences-version">ProjectPane <span className="sr-only">{t("버전", "Version")} </span><span className="app-version">{version}</span></span>}<button type="button" onClick={close}>{t("닫기", "Close")}</button></div>
  </dialog>, document.body);
}
