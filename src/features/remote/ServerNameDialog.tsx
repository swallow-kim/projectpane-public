import { useEffect, useId, useRef, useState } from 'react';
import { serverNameFaultMessage } from '../../shared/fault';
import { t, useLanguage } from '../../shared/i18n';
import { splitRenameName } from '../operations/rename-name';
import { useServerDialog } from './use-server-dialog';
import type { ServerAction, ServerTransfers } from './use-server-transfers';

/** Asks for the name of a new file or folder on a server, or for another name of an item there. The core knows which names can be used. */
export function ServerNameDialog({ action, servers, close }: { readonly action: Extract<ServerAction, { ask: 'create' | 'rename' }>; readonly servers: ServerTransfers; readonly close: () => void }) {
  useLanguage();
  const { folder, kind } = action, renames = action.ask === 'rename', isFile = kind === 'file';
  const [name, setName] = useState(() => renames ? action.name : isFile ? t('새 텍스트 문서.txt', 'New Text Document.txt') : '');
  const id = useId(), dialog = useServerDialog(close, { folder, message: serverNameFaultMessage });
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    input.current?.focus();
    // The extension stays when the name is typed over.
    input.current?.setSelectionRange(0, splitRenameName(name, !isFile).stem.length);
  }, []);
  const submit = () => {
    if (name) dialog.run(() => renames ? servers.rename({ folder, old: action.name }, name).then(tell => tell()) : servers.create(folder, name, kind));
  };
  return <dialog {...dialog.props} aria-labelledby={`${id}-title`}>
    <h2 id={`${id}-title`}>{renames ? t('이름 변경', 'Rename') : isFile ? t('새 파일', 'New file') : t('새 폴더', 'New folder')}</h2>
    <form onSubmit={event => { event.preventDefault(); submit(); }}>
      <p className="operation-path">{t('현재 폴더: ', 'Current folder: ')}{folder}</p>
      <label className="operation-field">{isFile && !renames ? t('파일 이름', 'Filename') : t('새 이름', 'New name')}
        <input ref={input} value={name} readOnly={dialog.isBusy} maxLength={255} autoComplete="off" spellCheck={false} onChange={event => { setName(event.target.value); dialog.forget(); }} /></label>
      {dialog.alert}
      <div className="operation-dialog__actions">
        <button type="submit" aria-disabled={!name || dialog.isBusy || undefined}>{renames ? t('이름 변경', 'Rename') : t('만들기', 'Create')}</button>
        <button type="button" onClick={dialog.leave}>{t('취소', 'Cancel')}</button>
      </div>
    </form>
  </dialog>;
}
