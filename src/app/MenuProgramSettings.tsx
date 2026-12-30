import { useEffect, useId } from 'react';
import { t } from '../shared/i18n';
import type { MenuProgram } from '../shared/contracts';
import { usePreference, type MenuPlace, type MenuProgramChoices } from '../shared/preferences';
import { forgetStaticVerbs } from '../features/explorer/pane-menu';
import { EXTENSION_PROGRAM, TYPE_COMMANDS, chooseProgram, programEnabled, refreshMenuPrograms, useMenuPrograms } from '../features/explorer/menu-programs';

const PLACES: readonly MenuPlace[] = ['space', 'items'];

/** Which installed programs join the right-click menu, for empty space and for files and folders. */
export function MenuProgramSettings({ save }: { readonly save: (choices: MenuProgramChoices) => void }) {
  const id = useId();
  const choices = usePreference('menuPrograms');
  const { programs, failed } = useMenuPrograms();
  // Read again each time the settings open: a program may have come or gone,
  // and the menus ask for its commands again too.
  const read = () => { forgetStaticVerbs(); void refreshMenuPrograms().catch(() => { /* Shown through `failed`. */ }); };
  useEffect(read, []);
  const placeName = (place: MenuPlace) => place === 'space' ? t("빈 공간", "Empty space") : t("파일·폴더", "Files and folders");
  const programName = (program: MenuProgram) => program.id === TYPE_COMMANDS ? t("파일 형식별 명령", "Commands for one file type") : program.name;
  return <fieldset className="preferences-group">
    <legend id={id}>{t("우클릭 메뉴에 표시할 프로그램", "Programs in the right-click menu")}</legend>
    {failed && <div className="menu-programs-failed"><p role="alert">{t("설치된 프로그램을 읽지 못했습니다.", "The installed programs could not be read.")}</p>
      <button type="button" onClick={read}>{t("다시 시도", "Try again")}</button></div>}
    {!programs && !failed && <p>{t("설치된 프로그램을 찾는 중입니다…", "Looking for installed programs…")}</p>}
    {programs && <table className="menu-programs" aria-labelledby={id}>
      <thead><tr><th scope="col">{t("프로그램", "Program")}</th>{PLACES.map(place => <th key={place} scope="col">{placeName(place)}</th>)}</tr></thead>
      <tbody>{programs.map(program => <tr key={program.id}>
        <th scope="row">{programName(program)}</th>
        {PLACES.map(place => <td key={place}>{program[place]
          ? <input type="checkbox" aria-label={`${programName(program)}, ${placeName(place)}`} checked={programEnabled(program, place, choices, programs)} onChange={event => save(chooseProgram(choices, program.id, place, event.target.checked))} />
          : <span aria-hidden="true">–</span>}</td>)}
      </tr>)}</tbody>
    </table>}
    {programs?.some(program => program.id.startsWith(EXTENSION_PROGRAM)) && <p>{t("알집처럼 메뉴를 직접 만드는 프로그램을 켜면 우클릭할 때마다 그 프로그램의 코드가 실행됩니다. 그 항목과 파일 형식별 명령은 우클릭 메뉴의 ‘프로그램 더 보기’에 모입니다.", "Turning on a program that builds its own menu, such as ALZip, runs that program's code at every right-click. Its items and the commands for one file type are under “More programs” in the right-click menu.")}</p>}
    <p>{t("이 컴퓨터에 설치된 프로그램만 나옵니다. 여기에 없는 프로그램은 ‘Windows 메뉴 보기’에서 쓸 수 있습니다.", "Only programs installed on this computer are listed. Use “Show Windows menu” for any other program.")}</p>
  </fieldset>;
}
