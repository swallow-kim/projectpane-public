import { t, useLanguage } from '../../shared/i18n';
import { useEffect, useId, useRef, useState } from 'react';
import { invoke } from '../../shared/client-log';
import { listen } from '@tauri-apps/api/event';
import { closeNoticeSchema, parseOperationState, type CloseChoice, type OperationCloseState } from '../../shared/operations';
import { editName, editServer, holdsUpTheEnd, problemOf, stripText } from '../remote/edit-view';
import { connect } from '../remote/remote-client';
import { remoteEdits, useRemoteEdits } from '../remote/remote-edits';

// The core says what comes after an upload: the end, or the same question.
const afterChoice = { wait: 'waiting', cancel: 'waiting', continue: 'open', exit_without_results: 'stopping', upload_edits: 'edits_unsent', leave_edits: 'stopping' } as const satisfies Record<CloseChoice, OperationCloseState>;

export function OperationCloseDialog({ updating = false, showResults, showEdits }: {
  readonly updating?: boolean;
  /** Shows which files are not whole after a transfer. The window stays open for that. */
  readonly showResults: () => void;
  /** Shows which files on servers are edited. The window stays open for that as well. */
  readonly showEdits: () => void;
}) {
  useLanguage();
  const [state, setState] = useState<OperationCloseState>('open');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  const keep = useRef<HTMLButtonElement>(null);
  const revision = useRef(0);
  const id = useId();
  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    void listen<unknown>('projectpane-operation-close', event => {
      const parsed = closeNoticeSchema.safeParse(event.payload);
      if (!disposed && parsed.success) { revision.current += 1; setState(parsed.data.closeState); }
    }, { target: { kind: 'WebviewWindow', label: 'main' } }).then(async unlisten => {
      if (disposed) { unlisten(); return; }
      stop = unlisten;
      const expected = revision.current;
      const result = parseOperationState(await invoke<unknown>('get_operation_state'));
      if (!disposed && revision.current === expected) setState(result.closeState);
    }).catch(() => { /* Unsupported operation service leaves browsing available. */ });
    return () => { disposed = true; stop?.(); };
  }, []);
  const visible = state !== 'open' && state !== 'stopped';
  useEffect(() => {
    if (visible && !dialog.current?.open) { dialog.current?.showModal(); keep.current?.focus(); }
    if (!visible && dialog.current?.open) dialog.current.close();
  }, [visible]);
  const choose = async (choice: CloseChoice, then?: () => void) => {
    if (busy) return;
    const expected = revision.current;
    setBusy(true); setError(false);
    try {
      await invoke('operation_close_choice', { choice });
      if (revision.current === expected) {
        revision.current += 1;
        setState(afterChoice[choice]);
      }
      then?.();
    } catch { setError(true); }
    finally { setBusy(false); }
  };
  const deciding = state === 'deciding', unclear = state === 'servers_unclear', unsent = state === 'edits_unsent';
  const edits = useRemoteEdits();
  // The core has just looked at the copies, and the window does not know yet what it has found.
  useEffect(() => { if (unsent) void remoteEdits.refresh().catch(() => { /* What is known stays. */ }); }, [unsent]);
  // One that is uploaded meanwhile stays in the question until the window closes.
  const asked = useRef(new Set<string>());
  if (!unsent) asked.current.clear();
  else for (const edit of edits) if (holdsUpTheEnd(edit)) asked.current.add(edit.id);
  const askedEdits = edits.filter(edit => asked.current.has(edit.id)), now = Date.now();
  const upload = () => {
    void choose('upload_edits');
    // The core goes on with these when somebody has logged in.
    const cut = askedEdits.filter(edit => problemOf(edit) === 'connect').map(editServer);
    for (const server of new Set(cut)) void connect(server, 'ask').catch(() => undefined);
  };
  return <dialog ref={dialog} className="operation-dialog" aria-labelledby={`${id}-title`} aria-describedby={`${id}-hint`}
    onKeyDown={event => event.stopPropagation()} onCancel={event => { event.preventDefault(); if (!busy && state !== 'stopping') void choose('continue'); }}>
    <h2 id={`${id}-title`}>{unsent ? t('서버에 올리지 않은 변경이 있습니다', 'Some changes are not on a server yet') : t("파일 작업을 마친 뒤 닫기", "Close after file operations finish")}</h2>
    {unsent && <ul className="operation-dialog__edits">{askedEdits.map(edit => <li key={edit.id} title={edit.path}><b>{editName(edit)}</b> {stripText(edit, now)}</li>)}</ul>}
    <p id={`${id}-hint`}>{state === 'blocked'
      ? t("파일 작업 종료 또는 결과 저장을 확인하지 못했습니다. 창을 유지하고 작업 결과와 저장 상태를 확인하세요.", "Operation completion or result storage could not be confirmed. Keep the window open and check the results and storage status.")
      : state === 'results_unsaved' ? t("실행 중인 파일 작업은 없습니다. 결과 일부를 저장하지 못했습니다. 기록 없이 닫으면 다음 실행에서 실제 변경 여부를 확인해야 합니다. 남은 작업은 자동으로 실행하지 않습니다.", "No file operations are running, but some results could not be saved. If you close without records, check the actual changes next time you open the app. Remaining operations will not run automatically.")
      : unclear ? t('덜 써진 파일이 남았거나 어떻게 되었는지 알 수 없는 항목이 있습니다. 어느 것인지는 작업 결과에 나오며, 앱을 닫으면 볼 수 없습니다.', 'Some files are not whole, or it is not known what became of some items. The job results tell which ones, and they cannot be viewed any more once the app is closed.')
      : unsent ? t('이 파일들에 저장한 내용은 이 PC에만 있습니다. 그대로 두고 종료하면 다음에 앱을 켤 때 목록이 나오고, 거기서 올리거나 버릴 수 있습니다.', 'What was saved in these files is only on this PC. If you leave it and close, the app lists them at its next start, and you can upload or discard them there.')
      : deciding ? t("접수된 파일 작업이 남아 있습니다. 어떻게 진행할까요?", "Accepted file operations are still pending. How would you like to proceed?")
      : t("작업 종료를 기다리고 있습니다. 취소 요청 후에도 확인이 끝날 때까지 창을 유지합니다.", "Waiting for operations to stop. The window stays open until this is confirmed, even after a cancellation request.")}</p>
    {error && <p role="alert">{t("종료 선택을 적용하지 못했습니다. 작업 상태를 확인한 뒤 다시 시도하세요.", "Your close option could not be applied. Check the operation status and try again.")}</p>}
    <div className="operation-dialog__actions">
      {deciding && <button disabled={busy} onClick={() => void choose('wait')}>{t("완료까지 대기", "Wait until complete")}</button>}
      {(deciding || state === 'waiting') && <button disabled={busy} onClick={() => void choose('cancel')}>{t("취소 요청 후 닫기", "Cancel operations, then close")}</button>}
      {(state === 'results_unsaved' || unclear) && !updating && <button disabled={busy} onClick={() => void choose('exit_without_results')}>{unclear ? t('그대로 닫기', 'Close anyway') : t("기록 미저장 상태로 닫기", "Close without saving records")}</button>}
      {unsent && <>
        <button disabled={busy || askedEdits.some(edit => edit.state.kind === 'uploading' || problemOf(edit) === 'restart')} onClick={upload}>{t('올리고 종료', 'Upload and close')}</button>
        <button disabled={busy} onClick={() => void choose('leave_edits')}>{t('그대로 두고 종료', 'Leave them and close')}</button>
      </>}
      <button ref={keep} disabled={busy || state === 'stopping'} onClick={() => void choose('continue', unclear ? showResults : unsent ? showEdits : undefined)}>{unclear ? t('결과 보기', 'View results') : unsent ? t('편집 목록 보기', 'Show the list') : t("창 유지", "Keep window open")}</button>
    </div>
  </dialog>;
}
