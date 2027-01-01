import { useEffect, useId, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { editFaultMessage, remoteLaunchFaultMessage, toFaultCode } from '../../shared/fault';
import { t, useLanguage } from '../../shared/i18n';
import { discardEdit, finishEdit, reopenEdit, uploadEdit, type EditView } from '../../shared/remote-edit-ipc';
import { readPreference } from '../../shared/preferences';
import { useImeDialog } from '../../shared/use-ime-dialog';
import { useModal } from '../../shared/use-modal';
import { EditConflictDialog } from './EditConflictDialog';
import { editFolder, editName, problemOf, stripText } from './edit-view';
import { onServer, remoteEdits, useEditDialogs, useRemoteEdits } from './remote-edits';

/** All files on servers that are edited on this PC, with what can be done about each. */
function EditsDialog({ edits, close }: { readonly edits: readonly EditView[]; readonly close: () => void }) {
  useLanguage();
  const id = useId(), dialog = useRef<HTMLDialogElement>(null), closes = useRef<HTMLButtonElement>(null);
  useModal(dialog);
  useEffect(() => closes.current?.focus(), []);
  // The copies are only looked at when the list is read.
  useEffect(() => { void remoteEdits.refresh().catch(() => undefined); }, []);
  const ime = useImeDialog(close);
  const [isEnding, setEnding] = useState(false);
  // What the run before had left ends with its upload, and its row goes away with the button that was clicked.
  // Whatever is clicked next takes this back: a row also goes away when its changes are thrown away.
  const [uploaded, setUploaded] = useState<EditView | null>(null);
  const isGone = uploaded !== null && !edits.some(({ id }) => id === uploaded.id);
  useEffect(() => { if (document.activeElement === document.body) closes.current?.focus(); }, [edits.length]);
  const done = edits.filter(edit => edit.state.kind === 'watching' && !edit.unsent);
  const endAll = async () => {
    setEnding(true); setUploaded(null);
    for (const edit of done) await finishEdit(edit.id).catch(() => undefined);
    setEnding(false);
  };
  const isLeft = edits.some(edit => edit.state.kind === 'leftover'), now = Date.now();
  return createPortal(<dialog ref={dialog} className="operation-dialog edits-dialog" aria-labelledby={`${id}-title`} {...ime.props}>
    <h2 id={`${id}-title`}>{t('편집 중인 서버 파일', 'Files on servers being edited')}</h2>
    {isLeft && <p>{t('저장했지만 서버에 올라가지 않은 파일이 있습니다. 올리거나 버리세요.', 'Some files were saved but have not been uploaded to the server. Upload them or discard what you saved.')}</p>}
    {isGone && <p role="status">{t('{name}: 서버에 올렸습니다.', '{name}: uploaded to the server.', { name: editName(uploaded) })}</p>}
    {edits.length ? <ul className="edit-list">{edits.map(edit => <EditRow key={edit.id} edit={edit} now={now} setUploaded={setUploaded} />)}</ul>
      : <p role="status">{t('편집 중인 서버 파일이 없습니다.', 'No files on servers are being edited.')}</p>}
    <div className="operation-dialog__actions">
      {done.length > 0 && <button type="button" aria-disabled={isEnding || undefined} onClick={() => { if (!isEnding) void endAll(); }}>{t('올린 편집 모두 끝내기 ({count}개)', 'End all that are uploaded ({count})', { count: done.length })}</button>}
      <button type="button" ref={closes} onClick={close}>{t('닫기', 'Close')}</button>
    </div>
  </dialog>, document.body);
}

function EditRow({ edit, now, setUploaded }: { readonly edit: EditView; readonly now: number; readonly setUploaded: (edit: EditView | null) => void }) {
  const [isBusy, setBusy] = useState(false);
  const [wrong, setWrong] = useState<string | null>(null);
  // Nothing that was saved goes away without a second click.
  const [isAsked, setAsked] = useState(false);
  const asked = useRef<HTMLButtonElement>(null), row = useRef<HTMLLIElement>(null);
  useEffect(() => { if (isAsked) asked.current?.focus(); }, [isAsked]);
  const run = (action: () => Promise<void>, message = editFaultMessage) => {
    if (isBusy) return;
    setBusy(true); setWrong(null); setUploaded(null);
    action().catch((error: unknown) => setWrong(message(toFaultCode(error)))).finally(() => setBusy(false));
  };
  const { state } = edit, problem = problemOf(edit), name = editName(edit);
  const button = (label: string, act: () => void) => <button type="button" aria-label={`${name}: ${label}`} aria-disabled={isBusy || undefined} onClick={act}>{label}</button>;
  return <li ref={row} data-waiting={problem !== null || undefined}>
    <p className="edit-list__name" title={edit.path}><b>{name}</b> <span>{editFolder(edit)}</span></p>
    <p className="edit-list__state" role="status">{stripText(edit, now)}</p>
    {wrong && <p role="alert">{wrong}</p>}
    {isAsked ? <div className="edit-list__actions" role="group" aria-label={t('{name}의 변경 버리기', 'Discard the changes of {name}', { name })}>
      <p>{edit.broken ? t('서버의 파일이 덜 써진 상태입니다. PC에 저장한 내용을 버리면 온전하게 되돌릴 수 없습니다.', 'The file on the server is incomplete. Once what you saved on this PC is discarded, it cannot be made whole again.')
        : t('PC에 저장한 내용이 사라집니다. 서버의 파일은 그대로 둡니다.', 'What you saved on this PC is removed. The file on the server stays as it is.')}</p>
      <button type="button" className="danger" aria-disabled={isBusy || undefined} onClick={() => run(() => discardEdit(edit.id))}>{t('버리기', 'Discard')}</button>
      <button type="button" ref={asked} onClick={() => { setAsked(false); requestAnimationFrame(() => row.current?.querySelector('button')?.focus()); }}>{t('취소', 'Cancel')}</button>
    </div> : <div className="edit-list__actions">{state.kind === 'opening' ? button(t('열기 취소', 'Cancel opening'), () => run(() => discardEdit(edit.id))) : <>
      {problem === 'ask' ? button(t('확인…', 'Review…'), () => remoteEdits.show({ conflict: edit.id })) : problem !== null && button(t('올리기', 'Upload'), () => run(() => onServer(edit, uploadEdit).then(() => setUploaded(edit))))}
      {button(t('편집기로 열기', 'Open in the editor'), () => run(() => reopenEdit(edit.id, readPreference('remoteEditor')), remoteLaunchFaultMessage))}
      {problem === null ? button(t('편집 끝내기', 'End editing'), () => run(() => finishEdit(edit.id))) : button(t('변경 버리기…', 'Discard changes…'), () => { setWrong(null); setAsked(true); })}
    </>}</div>}
  </li>;
}

/** The dialogs about edits, for the whole window. */
export function EditDialogs() {
  const { list, conflict } = useEditDialogs(), edits = useRemoteEdits();
  const asked = edits.find(({ id }) => id === conflict);
  return <>
    {list && <EditsDialog edits={edits} close={() => remoteEdits.show({ list: false })} />}
    {asked && <EditConflictDialog key={asked.id} edit={asked} close={() => remoteEdits.show({ conflict: null })} />}
  </>;
}
