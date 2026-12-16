import { useId, useRef } from 'react';
import { createPortal } from 'react-dom';
import { t, useLanguage } from '../shared/i18n';
import { desktop } from '../shared/ipc';
import { useModal } from '../shared/use-modal';

export function HelpDialog({ close }: { readonly close: () => void }) {
  useLanguage();
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  useModal(dialog);
  return createPortal(<dialog ref={dialog} className="operation-dialog app-help" aria-labelledby={`${id}-title`}
    onCancel={event => { event.preventDefault(); close(); }} onKeyDown={event => event.stopPropagation()}>
    <h2 id={`${id}-title`}>{t("도움말", "Help")}</h2>
    <p>{t("복사·잘라내기·붙여넣기: Ctrl+C / X / V · 절대경로 복사: Ctrl+Shift+C · 잘라낸 항목은 앱 안에서만 붙여넣기 · 외부 끌기: 복사만", "Copy, cut, paste: Ctrl+C / X / V · Copy absolute path: Ctrl+Shift+C · Cut items paste only inside the app · External drag: copy only")}</p>
    <p>{t("프로젝트, 폴더, 명령 찾기: Ctrl+Shift+P · 주소 입력: Ctrl+L · 열 제목을 누르면 정렬, 열 제목을 우클릭하면 폴더 우선을 바꿉니다. · 폴더 트리 표시/숨기기: Ctrl+Shift+E", "Find projects, folders and commands: Ctrl+Shift+P · Edit the address: Ctrl+L · Click a column title to sort; right-click the titles to change Folders first. · Show or hide the folder tree: Ctrl+Shift+E")}</p>
    <p>{t("WSL·네트워크는 복사, 파일 이동은 로컬 고정 드라이브를 지원합니다. 다른 드라이브의 폴더 이동은 로컬 NTFS의 일반 폴더에 한정합니다. 휴지통은 고정 드라이브의 파일과 폴더를 지원합니다.", "Copy is supported for WSL and network locations. File moves require local fixed drives. Cross-drive folder moves require regular folders on local NTFS drives. Recycling supports files and folders on fixed drives.")}</p>
    <p>{t("라이선스·제3자 고지와 MPL 소스 안내: 앱 실행 파일 옆 licenses 폴더. 설치형 기본 위치는 %LOCALAPPDATA%\\ProjectPane\\licenses입니다.", "Licenses, third-party notices and MPL source information are in the licenses folder beside the app. The default installed location is %LOCALAPPDATA%\\ProjectPane\\licenses.")}</p>
    {!desktop && <p>{t("브라우저 미리 보기입니다. 실제 파일 조회는 데스크톱 앱에서 실행하세요.", "This is a browser preview. Use the desktop app to browse actual files.")}</p>}
    <div className="operation-dialog__actions"><button type="button" onClick={close}>{t("닫기", "Close")}</button></div>
  </dialog>, document.body);
}
