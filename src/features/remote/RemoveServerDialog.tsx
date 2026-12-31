import { useEffect, useId, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { serverFaultMessage, toFaultCode, type FaultCode } from '../../shared/fault';
import { t, useLanguage } from '../../shared/i18n';
import { removeServer } from '../../shared/remote-ipc';
import { useImeDialog } from '../../shared/use-ime-dialog';
import { useModal } from '../../shared/use-modal';
import { tellServerChange } from './server-changes';
import { rowOf, servers } from './server-list';

/** Asks before a server that was added in the app leaves the list. */
export function RemoveServerDialog({ name, close }: { readonly name: string; readonly close: () => void }) {
  useLanguage();
  const id = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  useModal(dialog);
  const cancel = useRef<HTMLButtonElement>(null);
  useEffect(() => cancel.current?.focus(), []);
  const [isBusy, setBusy] = useState(false);
  const [fault, setFault] = useState<FaultCode | null>(null);
  const ime = useImeDialog(close);
  const remove = () => {
    if (isBusy) return;
    setBusy(true); setFault(null);
    removeServer(name).then(() => { tellServerChange(name); close(); }, async (error: unknown) => {
      setFault(toFaultCode(error)); setBusy(false);
      // It is gone all the same when only its stored password could not be removed.
      await servers.refresh();
      if (!rowOf(servers.current(), name)?.saved) tellServerChange(name);
    });
  };
  return createPortal(<dialog ref={dialog} className="operation-dialog" aria-labelledby={`${id}-title`} aria-describedby={`${id}-hint`} {...ime.props}>
    <h2 id={`${id}-title`}>{t('서버를 목록에서 제거', 'Remove the server from the list')}</h2>
    <p className="project-editor__target" title={name}>{name}</p>
    <p id={`${id}-hint`}>{t('서버에 있는 파일은 지우지 않습니다. 이 서버의 즐겨찾기와 저장한 비밀번호는 함께 지웁니다.', 'The files on the server are not deleted. Its favorites and stored password are removed with it.')}</p>
    {fault && <p role="alert">{serverFaultMessage(fault)}</p>}
    <div className="operation-dialog__actions">
      <button type="button" className="danger" onClick={remove} aria-disabled={isBusy || undefined}>{t('제거', 'Remove')}</button>
      <button type="button" ref={cancel} onClick={close}>{t('취소', 'Cancel')}</button>
    </div>
  </dialog>, document.body);
}
