import { useEffect, useId, useRef } from 'react';
import { locale, t, useLanguage } from '../../shared/i18n';
import type { ServerItems } from '../../shared/remote-files-ipc';
import { ModeDialog } from './ModeDialog';
import { ServerNameDialog } from './ServerNameDialog';
import { TransferConflictDialog } from './TransferConflictDialog';
import { useServerDialog } from './use-server-dialog';
import type { ServerAction, ServerTransfers } from './use-server-transfers';

/** The dialog for what `action` asks. */
export function ServerActionDialog({ action, servers, close }: { readonly action: ServerAction; readonly servers: ServerTransfers; readonly close: () => void }) {
  switch (action.ask) {
    case 'conflicts': return <TransferConflictDialog planned={action.planned} servers={servers} close={close} />;
    case 'move': return <MoveDialog action={action} servers={servers} close={close} />;
    case 'delete': return <DeleteDialog items={action.items} servers={servers} close={close} />;
    case 'mode': return <ModeDialog action={action} servers={servers} close={close} />;
    case 'create': case 'rename': return <ServerNameDialog action={action} servers={servers} close={close} />;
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
function MoveDialog({ action: { items, target, isAnother }, servers, close }: { readonly action: ServerAction & { readonly ask: 'move' }; readonly servers: ServerTransfers; readonly close: () => void }) {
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
      <button type="button" ref={move} aria-disabled={dialog.isBusy || undefined} onClick={() => dialog.runJob(left => servers.move(items, target, isAnother, left))}>{t('이동', 'Move')}</button>
      <button type="button" onClick={dialog.leave}>{t('취소', 'Cancel')}</button>
    </div>
  </dialog>;
}

/** Always asks, as a server has no Recycle Bin. */
function DeleteDialog({ items, servers, close }: { readonly items: ServerItems; readonly servers: ServerTransfers; readonly close: () => void }) {
  useLanguage();
  const id = useId(), dialog = useServerDialog(close, items);
  const cancel = useRef<HTMLButtonElement>(null);
  useEffect(() => cancel.current?.focus(), []);
  return <dialog {...dialog.props} aria-labelledby={`${id}-title`} aria-describedby={`${id}-body`}>
    <h2 id={`${id}-title`}>{t('서버에서 영구 삭제', 'Delete from the server')}</h2>
    <p id={`${id}-body`}>{t('선택한 {count}개 항목과 폴더 안의 모든 항목을 지웁니다. 서버에는 휴지통이 없습니다. 지운 항목은 되돌릴 수 없습니다.', 'Deletes the {count} selected items and everything in the folders. The server has no Recycle Bin, and what is deleted cannot be restored.', { count: number(items.names.length) })}</p>
    <p className="operation-path">{items.folder}</p>
    <dl className="operation-paths" tabIndex={0}><ItemNames names={items.names} /></dl>
    {dialog.alert}
    <div className="operation-dialog__actions">
      <button type="button" aria-disabled={dialog.isBusy || undefined} onClick={() => dialog.runJob(left => servers.remove(items, left))}>{t('영구 삭제', 'Delete permanently')}</button>
      <button type="button" ref={cancel} onClick={dialog.leave}>{t('취소', 'Cancel')}</button>
    </div>
  </dialog>;
}
