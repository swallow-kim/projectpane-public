import { t, useLanguage } from '../shared/i18n';
import { useEffect, useId, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { usePreference, writePreference, type Preferences } from '../shared/preferences';

/** App settings that take effect at once, without a reload. */
export function PreferencesDialog({ close }: { readonly close: () => void }) {
  useLanguage();
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  const contextMenu = usePreference('contextMenu');
  const diagnostics = usePreference('diagnostics');
  const [saveFailed, setSaveFailed] = useState(false);
  useEffect(() => { dialog.current?.showModal(); }, []);
  const save = <K extends keyof Preferences>(key: K, value: Preferences[K]) => setSaveFailed(!writePreference(key, value));
  return createPortal(<dialog ref={dialog} className="operation-dialog preferences-dialog" aria-labelledby={`${id}-title`}
    onCancel={event => { event.preventDefault(); close(); }} onKeyDown={event => event.stopPropagation()}>
    <h2 id={`${id}-title`}>{t("설정", "Settings")}</h2>
    {saveFailed && <p role="alert">{t("설정을 저장하지 못했습니다. 다시 시도하세요.", "The setting could not be saved. Try again.")}</p>}
    <fieldset className="preferences-group">
      <legend>{t("기본 우클릭 메뉴", "Default right-click menu")}</legend>
      <label><input type="radio" name={`${id}-context-menu`} checked={contextMenu === 'app'} onChange={() => save('contextMenu', 'app')} />ProjectPane</label>
      <label><input type="radio" name={`${id}-context-menu`} checked={contextMenu === 'windows'} onChange={() => save('contextMenu', 'windows')} />Windows</label>
      <p>{t("Windows를 고르면 항목을 우클릭할 때 Windows 메뉴가 열리고, Shift+우클릭으로 ProjectPane 메뉴가 열립니다.", "With Windows, right-clicking an item opens the Windows menu and Shift+right-click opens the ProjectPane menu.")}</p>
    </fieldset>
    <label className="preferences-check"><input type="checkbox" checked={diagnostics} onChange={event => save('diagnostics', event.target.checked)} />{t("상태 표시줄에 탐색 시간 표시 (진단)", "Show navigation times in the status bar (diagnostics)")}</label>
    <div className="operation-dialog__actions"><button type="button" onClick={close}>{t("닫기", "Close")}</button></div>
  </dialog>, document.body);
}
