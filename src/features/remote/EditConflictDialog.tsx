import { useEffect, useId, useRef } from 'react';
import { createPortal } from 'react-dom';
import { editFaultMessage, type FaultCode } from '../../shared/fault';
import { t, useLanguage } from '../../shared/i18n';
import { compareEdit, resolveEdit, type EditView, type RemoteStamp } from '../../shared/remote-edit-ipc';
import { useMenuPrograms } from '../explorer/menu-programs';
import { formatModifiedAt, formatSize } from '../explorer/metadata';
import { editFolder, editName } from './edit-view';
import { onServer, useRemoteEdits } from './remote-edits';
import { useServerDialog } from './use-server-dialog';

const modified = (stamp: RemoteStamp) => formatModifiedAt(stamp.mtime === null ? null : stamp.mtime * 1000);

function resolveFaultMessage(code: FaultCode): string {
  switch (code) {
    case 'remote_changed': return t('그사이 서버의 파일이 또 바뀌었습니다. 바뀐 내용을 보고 다시 고르세요.', 'The file on the server has changed once more. Look at it and choose again.');
    case 'stale_request': return t('이미 처리된 질문입니다.', 'This question has been answered already.');
    default: return editFaultMessage(code);
  }
}

/** Asks what should become of a saved file when the one on the server is not the one that was opened any more. */
export function EditConflictDialog({ edit, close }: { readonly edit: EditView; readonly close: () => void }) {
  useLanguage();
  const id = useId(), dialog = useServerDialog(close, { folder: editFolder(edit), message: resolveFaultMessage });
  const first = useRef<HTMLButtonElement>(null);
  useEffect(() => first.current?.focus(), []);
  const hasCode = useMenuPrograms().programs?.some(({ id }) => id === 'vscode') ?? false;
  const now = useRemoteEdits().find(other => other.id === edit.id);
  // What was asked about stays there while the answer is carried out.
  const asked = useRef(edit);
  if (now?.state.kind === 'conflict') asked.current = now;
  const { state, mine, opened } = asked.current, server = state.kind === 'conflict' ? state.server : null, isBlocked = state.kind === 'conflict' && state.blocked;
  // Somebody has ended it in the list, or it was uploaded elsewhere.
  const isOver = now?.state.kind !== 'conflict';
  useEffect(() => { if (isOver && !dialog.isBusy) close(); }, [isOver, dialog.isBusy]);
  const resolve = (answer: 'new_name' | 'overwrite') => dialog.run(() => onServer(edit, id => resolveEdit(id, answer)));
  const rows = [
    { what: t('내가 저장한 파일', 'The file you saved'), size: mine?.size ?? null, time: formatModifiedAt(mine?.modifiedMs ?? null) },
    ...(server ? [{ what: t('서버의 현재 파일', 'The file on the server now'), size: server.size, time: modified(server), isNew: true }] : []),
    { what: t('열었을 때의 파일', 'The file when it was opened'), size: opened.size, time: modified(opened) },
  ];
  return createPortal(<dialog {...dialog.props} className="operation-dialog edit-conflict" aria-labelledby={`${id}-title`} aria-describedby={`${id}-body`}>
    <h2 id={`${id}-title`}>{isBlocked ? t('서버의 그 자리에 파일이 아닌 것이 있습니다', 'Something that is not a file is in its place') : server ? t('서버의 파일이 그사이 바뀌었습니다', 'The file on the server has changed') : t('서버에 이 파일이 없습니다', 'The file is not on the server any more')}</h2>
    <p className="operation-path">{edit.path}</p>
    <p id={`${id}-body`}>{isBlocked ? t('이 파일이 있던 자리에 지금은 폴더처럼 파일이 아닌 것이 있습니다. 저장한 내용은 아직 올리지 않았습니다.', 'There is something else now where this file was, such as a folder. What you saved has not been uploaded yet.')
      : server ? t('이 파일을 연 뒤에 서버의 파일이 바뀌었습니다. 저장한 내용은 아직 올리지 않았습니다.', 'The file on the server is not the one you opened any more. What you saved has not been uploaded yet.')
      : t('이 파일을 연 뒤에 서버에서 지워졌거나 이름이 바뀌었습니다. 저장한 내용은 아직 올리지 않았습니다.', 'It was deleted or renamed there after you opened it. What you saved has not been uploaded yet.')}</p>
    <table className="edit-versions">
      <thead><tr><td /><th scope="col">{t('크기', 'Size')}</th><th scope="col">{t('수정한 날짜', 'Date modified')}</th></tr></thead>
      <tbody>{rows.map(({ what, size, time, isNew }) => <tr key={what} data-new={isNew}><th scope="row">{what}</th><td>{formatSize(size)}</td><td>{time}</td></tr>)}</tbody>
    </table>
    {dialog.alert}
    <div className="operation-dialog__actions">
      {hasCode && server && <button type="button" aria-disabled={dialog.isBusy || undefined} onClick={() => dialog.run(() => onServer(edit, compareEdit), () => undefined)}>{t('VS Code로 비교', 'Compare in VS Code')}</button>}
      <button type="button" ref={first} className="primary" aria-disabled={dialog.isBusy || undefined} title={t('{name} 옆에 새 이름으로 올립니다. 그다음에 저장하는 내용도 그 파일에 올라갑니다.', 'Uploads it beside {name} with a new name. What you save after that goes into the new file, too.', { name: editName(edit) })}
        onClick={() => resolve('new_name')}>{t('새 이름으로 올리기', 'Upload with a new name')}</button>
      {!isBlocked && <button type="button" aria-disabled={dialog.isBusy || undefined} onClick={() => resolve('overwrite')}>{server ? t('서버 파일 덮어쓰기', 'Replace the file on the server') : t('원래 이름으로 올리기', 'Upload with the same name')}</button>}
      <button type="button" onClick={dialog.leave}>{t('나중에', 'Later')}</button>
    </div>
  </dialog>, document.body);
}
