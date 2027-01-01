import { useEffect, useId, useRef } from 'react';
import { locale, t, useLanguage } from '../../shared/i18n';
import type { TransferChoice } from '../../shared/remote-files-ipc';
import { choicesFor } from './transfer-plan';
import { useServerDialog } from './use-server-dialog';
import type { PlannedTransfer, ServerTransfers } from './use-server-transfers';

const labels: Readonly<Record<TransferChoice, () => string>> = {
  skip: () => t('건너뛰기', 'Skip'),
  new_name: () => t('새 이름으로 복사', 'Copy with new names'),
  overwrite: () => t('덮어쓰기', 'Overwrite'),
};

/** Asks once, before anything is copied, what to do with all names that are taken. */
export function TransferConflictDialog({ planned, servers, close }: { readonly planned: PlannedTransfer; readonly servers: ServerTransfers; readonly close: () => void }) {
  useLanguage();
  const { plan, kind, target } = planned;
  const id = useId(), dialog = useServerDialog(close);
  const first = useRef<HTMLButtonElement>(null);
  useEffect(() => first.current?.focus(), []);
  // Without a choice the plan is of no use, also when another project takes the dialog away.
  const chosen = useRef(false);
  useEffect(() => () => { if (!chosen.current) servers.giveUp(plan.id); }, []);
  const choose = (choice: TransferChoice) => dialog.run(async () => {
    chosen.current = true;
    try { await servers.start(planned, choice); } catch (error) { chosen.current = false; throw error; }
  });
  const choices = choicesFor(kind), canOverwrite = choices.includes('overwrite'), number = (value: number) => value.toLocaleString(locale());
  return <dialog {...dialog.props} aria-labelledby={`${id}-title`} aria-describedby={`${id}-body`}>
    <h2 id={`${id}-title`}>{t('이름이 같은 항목이 있습니다', 'Some names are taken')}</h2>
    <p id={`${id}-body`}>{t('이름이 같은 항목 {count}개가 이미 있습니다. 어떻게 할까요?', 'Names that are taken already: {count}. What should be done with them?', { count: number(plan.conflictCount) })}</p>
    <p className="operation-path">{target}</p>
    <ul className="transfer-conflicts" tabIndex={0} aria-labelledby={`${id}-title`}>
      {plan.conflicts.map(({ name }, index) => <li key={index}>{name}</li>)}
      {plan.conflictCount > plan.conflicts.length && <li>{t('외 {rest}개', 'and {rest} more', { rest: number(plan.conflictCount - plan.conflicts.length) })}</li>}
    </ul>
    {plan.conflicts.some(({ folder }) => folder) && <p>{t('‘건너뛰기’를 고르면 이름이 같은 폴더는 안에 있는 항목까지 모두 건너뜁니다.', 'With ‘Skip’, a folder whose name is taken is left out with everything in it.')}
      {canOverwrite && ` ${t('‘덮어쓰기’를 고르면 이름이 같은 폴더를 하나로 합칩니다.', 'With ‘Overwrite’, folders with the same name become one.')}`}</p>}
    {canOverwrite && <p>{t('덮어쓴 파일은 되돌릴 수 없습니다.', 'Files that are overwritten cannot be restored.')}</p>}
    {dialog.alert}
    <div className="operation-dialog__actions">
      {choices.map((choice, index) => <button type="button" key={choice} ref={index === 0 ? first : undefined} aria-disabled={dialog.isBusy || undefined} onClick={() => choose(choice)}>{labels[choice]()}</button>)}
      <button type="button" onClick={dialog.leave}>{t('취소', 'Cancel')}</button>
    </div>
  </dialog>;
}
