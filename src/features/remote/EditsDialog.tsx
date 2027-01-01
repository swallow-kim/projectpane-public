import { useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { editFaultMessage, editListFaultMessage, remoteLaunchFaultMessage, toFaultCode, type FaultCode } from '../../shared/fault';
import { t, useLanguage } from '../../shared/i18n';
import { cancelEditOpening, discardEdit, finishEdit, reopenEdit, uploadEdit, type EditView, type LostEdit } from '../../shared/remote-edit-ipc';
import { readPreference } from '../../shared/preferences';
import { useImeDialog } from '../../shared/use-ime-dialog';
import { useModal } from '../../shared/use-modal';
import { EditConflictDialog } from './EditConflictDialog';
import { editFolder, editName, needsSomebody, problemOf, stripText } from './edit-view';
import { onServer, remoteEdits, useEditDialogs, useEditListFault, useLostEdits, useRemoteEdits } from './remote-edits';

/** All files on servers that are edited on this PC, with what can be done about each. */
function EditsDialog({ edits, close }: { readonly edits: readonly EditView[]; readonly close: () => void }) {
  useLanguage();
  const id = useId(), dialog = useRef<HTMLDialogElement>(null), closes = useRef<HTMLButtonElement>(null);
  const lost = useLostEdits(), fault = useEditListFault(), count = edits.length + lost.length;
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
  useEffect(() => { if (document.activeElement === document.body) closes.current?.focus(); }, [count]);
  const done = edits.filter(edit => edit.state.kind === 'watching' && !edit.unsent);
  const endAll = async () => {
    setEnding(true); setUploaded(null);
    for (const edit of done) await finishEdit(edit.id).catch(() => undefined);
    setEnding(false);
  };
  const isLeft = edits.some(edit => edit.leftover), now = Date.now();
  return createPortal(<dialog ref={dialog} className="operation-dialog edits-dialog" aria-labelledby={`${id}-title`} {...ime.props}>
    <h2 id={`${id}-title`}>{t('편집 중인 서버 파일', 'Files on servers being edited')}</h2>
    {fault && <p role="alert">{editListFaultMessage(fault)}</p>}
    {isLeft && <p>{t('저장했지만 서버에 올라가지 않은 파일이 있습니다. 올리거나 버리세요.', 'Some files were saved but have not been uploaded to the server. Upload them or discard what you saved.')}</p>}
    {isGone && <p role="status">{t('{name}: 서버에 올렸습니다.', '{name}: uploaded to the server.', { name: editName(uploaded) })}</p>}
    {count ? <ul className="edit-list">
      {edits.map(edit => <EditRow key={edit.id} edit={edit} now={now} setUploaded={setUploaded} />)}
      {lost.map(file => <LostRow key={file.id} file={file} begin={() => setUploaded(null)} />)}
    </ul> : !fault && <p role="status">{t('편집 중인 서버 파일이 없습니다.', 'No files on servers are being edited.')}</p>}
    <div className="operation-dialog__actions">
      {done.length > 0 && <button type="button" aria-disabled={isEnding || undefined} onClick={() => { if (!isEnding) void endAll(); }}>{t('올린 편집 모두 끝내기 ({count}개)', 'End all that are uploaded ({count})', { count: done.length })}</button>}
      <button type="button" ref={closes} onClick={close}>{t('닫기', 'Close')}</button>
    </div>
  </dialog>, document.body);
}

interface RowTools {
  readonly run: (action: () => Promise<void>, message?: (code: FaultCode) => string) => void;
  readonly button: (label: string, act: () => void) => ReactNode;
  /** What every file has: a button that opens the copy, and one that throws it away. */
  readonly open: ReactNode;
  readonly discard: (label: string) => ReactNode;
}

const discardFaultMessage = (code: FaultCode): string => code === 'stale_request' ? t('그사이 이 파일이 다시 저장되어 버리지 않았습니다.', 'It was not discarded, because this file was saved again meanwhile.') : editFaultMessage(code);
const cancelFaultMessage = (code: FaultCode): string => code === 'stale_request' ? t('이미 열린 파일입니다.', 'This file is open already.') : editFaultMessage(code);

/** One file of the list. What was saved in it only goes away after a second click, and only as it was at the first one. */
function Row({ file, name, folder, state, isWaiting, loss, begin, children }: {
  readonly file: EditView | LostEdit;
  readonly name: string;
  readonly folder?: string;
  readonly state: string;
  readonly isWaiting: boolean;
  /** What the person loses with the copy. */
  readonly loss: string;
  /** Called before anything is done. */
  readonly begin: () => void;
  readonly children: (tools: RowTools) => ReactNode;
}) {
  const [isBusy, setBusy] = useState(false);
  const [wrong, setWrong] = useState<string | null>(null);
  // The version that is asked about.
  const [asked, setAsked] = useState<string | null>(null);
  const cancel = useRef<HTMLButtonElement>(null), row = useRef<HTMLLIElement>(null), wasAsked = useRef(false);
  useEffect(() => {
    if (asked !== null) cancel.current?.focus();
    // The button that was clicked is gone.
    else if (wasAsked.current) row.current?.querySelector('button')?.focus();
    wasAsked.current = asked !== null;
  }, [asked]);
  const run: RowTools['run'] = (action, message = editFaultMessage) => {
    if (isBusy) return;
    setBusy(true); setWrong(null); begin();
    action().catch(async (error: unknown) => {
      // Something can be another than the window knows.
      await remoteEdits.refresh().catch(() => undefined);
      setWrong(message(toFaultCode(error))); setAsked(null);
    }).finally(() => setBusy(false));
  };
  const button: RowTools['button'] = (label, act) => <button type="button" aria-label={`${name}: ${label}`} aria-disabled={isBusy || undefined} onClick={act}>{label}</button>;
  return <li ref={row} data-waiting={isWaiting || undefined}>
    <p className="edit-list__name" title={'path' in file ? file.path : undefined}><b>{name}</b>{folder !== undefined && <> <span>{folder}</span></>}</p>
    <p className="edit-list__state" role="status">{state}</p>
    {wrong && <p role="alert">{wrong}</p>}
    {asked !== null ? <div className="edit-list__actions" role="group" aria-label={t('{name}의 변경 버리기', 'Discard the changes of {name}', { name })}>
      <p>{loss}</p>
      <button type="button" className="danger" aria-disabled={isBusy || undefined} onClick={() => run(() => discardEdit(file.id, asked), discardFaultMessage)}>{t('버리기', 'Discard')}</button>
      <button type="button" ref={cancel} onClick={() => setAsked(null)}>{t('취소', 'Cancel')}</button>
    </div> : <div className="edit-list__actions">{children({
      run, button,
      open: button(t('편집기로 열기', 'Open in the editor'), () => run(() => reopenEdit(file.id, readPreference('remoteEditor')), remoteLaunchFaultMessage)),
      discard: label => button(label, () => { setWrong(null); setAsked(file.version); }),
    })}</div>}
  </li>;
}

function EditRow({ edit, now, setUploaded }: { readonly edit: EditView; readonly now: number; readonly setUploaded: (edit: EditView | null) => void }) {
  const problem = problemOf(edit);
  return <Row file={edit} name={editName(edit)} folder={editFolder(edit)} state={stripText(edit, now)} isWaiting={needsSomebody(edit)} begin={() => setUploaded(null)}
    loss={edit.broken ? t('서버의 파일이 덜 써진 상태입니다. PC에 저장한 내용을 버리면 온전하게 되돌릴 수 없습니다.', 'The file on the server is incomplete. Once what you saved on this PC is discarded, it cannot be made whole again.')
      : t('PC에 저장한 내용이 사라집니다. 서버의 파일은 그대로 둡니다.', 'What you saved on this PC is removed. The file on the server stays as it is.')}>
    {({ run, button, open, discard }) => edit.state.kind === 'opening' ? button(t('열기 취소', 'Cancel opening'), () => run(() => cancelEditOpening(edit.id), cancelFaultMessage)) : <>
      {problem === 'ask' ? button(t('확인…', 'Review…'), () => remoteEdits.show({ conflict: edit.id }))
        : (problem === 'connect' || problem === 'upload') && button(t('올리기', 'Upload'), () => run(() => onServer(edit, uploadEdit).then(() => setUploaded(edit))))}
      {open}
      {problem === null ? button(t('편집 끝내기', 'End editing'), () => run(() => finishEdit(edit.id))) : discard(t('변경 버리기…', 'Discard changes…'))}
    </>}
  </Row>;
}

/** Nobody knows where it belongs, so it only stays here until the person has looked at it. */
function LostRow({ file, begin }: { readonly file: LostEdit; readonly begin: () => void }) {
  return <Row file={file} name={file.name} isWaiting begin={begin} loss={t('이 파일이 PC에서 사라집니다.', 'This file is removed from this PC.')}
    state={t('기록이 없어 어느 서버의 파일인지 알 수 없습니다. 열어서 필요한 내용을 다른 곳에 저장하거나 버리세요.', 'The app has no record of this file, so its server is not known. Open it and save what you need somewhere else, or discard it.')}>
    {({ open, discard }) => <>{open}{discard(t('버리기…', 'Discard…'))}</>}
  </Row>;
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
