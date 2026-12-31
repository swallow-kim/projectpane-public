import { useEffect, useId, useRef } from 'react';
import { locale, t, useLanguage } from '../../shared/i18n';
import type { ServerItems } from '../../shared/remote-files-ipc';
import { TransferConflictDialog } from './TransferConflictDialog';
import { useServerDialog } from './use-server-dialog';
import type { ServerAction, ServerTransfers } from './use-server-transfers';

/** The dialog for what `action` asks. */
export function ServerActionDialog({ action, servers, close }: { readonly action: ServerAction; readonly servers: ServerTransfers; readonly close: () => void }) {
  switch (action.ask) {
    case 'conflicts': return <TransferConflictDialog planned={action.planned} servers={servers} close={close} />;
    case 'move': return <MoveDialog items={action.items} target={action.target} servers={servers} close={close} />;
  }
}

/** How many names a dialog shows. */
const SHOWN = 16;
const number = (value: number) => value.toLocaleString(locale());
function ItemNames({ names }: { readonly names: readonly string[] }) {
  return <><dt>{t('원본 ', 'Sources: ')}{number(names.length)}{t('개', ' items')}</dt>
    <dd>{names.slice(0, SHOWN).map(name => <div key={name}>{name}</div>)}
      {names.length > SHOWN && <div>{t('외 {rest}개', 'and {rest} more', { rest: number(names.length - SHOWN) })}</div>}</dd></>;
}

/** Asks before items that were dragged move within their server. */
function MoveDialog({ items, target, servers, close }: { readonly items: ServerItems; readonly target: string; readonly servers: ServerTransfers; readonly close: () => void }) {
  useLanguage();
  const id = useId(), dialog = useServerDialog(close);
  const move = useRef<HTMLButtonElement>(null);
  useEffect(() => move.current?.focus(), []);
  return <dialog {...dialog.props} aria-labelledby={`${id}-title`} aria-describedby={`${id}-body`}>
    <h2 id={`${id}-title`}>{t('파일 이동', 'Move files')}</h2>
    <p id={`${id}-body`}>{t('선택한 {count}개 항목을 아래 폴더로 옮깁니다. 같은 이름이 이미 있는 항목은 옮기지 않습니다.', 'Moves the {count} selected items to the folder below. Items whose name is taken there are not moved.', { count: number(items.names.length) })}</p>
    <dl className="operation-paths" tabIndex={0}><ItemNames names={items.names} /><dt>{t('대상', 'Destination')}</dt><dd>{target}</dd></dl>
    {dialog.alert}
    <div className="operation-dialog__actions">
      <button type="button" ref={move} aria-disabled={dialog.isBusy || undefined} onClick={() => dialog.run(() => servers.move(items, target))}>{t('이동', 'Move')}</button>
      <button type="button" onClick={dialog.leave}>{t('취소', 'Cancel')}</button>
    </div>
  </dialog>;
}
