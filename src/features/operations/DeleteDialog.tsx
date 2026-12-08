import { useOperationMessage } from './use-operation-message';
import { locale, t, useLanguage } from '../../shared/i18n';
import { useEffect, useId, useRef, useState } from 'react';
import { IpcFault, toFaultCode } from '../../shared/fault';
import type { FileActionDraft } from '../../shared/operations';
import { beginDeleteJob, describeCapture, discardCopyCapture, stageCopy, type CaptureSummary, type DeleteMode } from './copy-job-client';

// A reply lost after `begin_delete_job` was sent may still have started the job.
const uncertainCodes = ['ipc_error', 'io_error', 'protocol_error', 'timeout'];

/** A refused delete, in the delete flow's own terms: its limits are open selections and jobs, its results live in the job tray. */
export function deleteErrorText(error: unknown): string {
  switch (toFaultCode(error)) {
    case 'busy': return t("다른 복사·삭제 작업이 진행 중입니다. 끝난 뒤 다시 시도하세요.", "Another copy or delete job is running. Try again when it finishes.");
    case 'resource_limit': case 'payload_limit': return t("대기 중인 선택이나 작업이 너무 많습니다. 다른 복사·삭제 창을 닫거나 진행 중인 작업이 끝난 뒤 다시 시도하세요.", "Too many selections or jobs are pending. Close other copy or delete dialogs, or wait for running jobs to finish, then try again.");
    case 'stale_request': return t("선택한 항목이 바뀌었습니다. 목록을 새로 고친 뒤 다시 선택하세요.", "The selected items have changed. Refresh the list and select them again.");
    case 'invalid_request': case 'invalid_path': return t("선택한 항목을 삭제할 수 없습니다. 링크나 드라이브 루트가 들어 있거나 목록이 바뀌었을 수 있습니다. 목록을 새로 고친 뒤 다시 선택하세요.", "The selected items cannot be deleted. The selection may include a link or a drive root, or the list may have changed. Refresh the list and select again.");
    default: return t("삭제를 시작하지 못했습니다. 위쪽의 복사·삭제 작업에서 상태를 확인하세요.", "The delete could not be started. Check Copy and delete jobs at the top.");
  }
}

export function DeleteDialog({ draft, mode, projectId, close, submitted }: {
  readonly draft: FileActionDraft; readonly mode: DeleteMode; readonly projectId: string | null; readonly close: () => void; readonly submitted: () => void;
}) {
  useLanguage();
  const [summary, setSummary] = useState<CaptureSummary | null>(null);
  const [working, setWorking] = useState(true);
  const [stopped, setStopped] = useState(false);
  const [error, setError] = useOperationMessage();
  const dialog = useRef<HTMLDialogElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const capture = useRef<string | null>(null);
  const sending = useRef(false);
  const composing = useRef(false);
  const settling = useRef(false);
  const id = useId();
  useEffect(() => {
    let disposed = false;
    dialog.current?.showModal(); cancel.current?.focus();
    void (async () => {
      if (!draft.selection) throw new IpcFault('invalid_request');
      const staged = await stageCopy(draft.selection, () => !disposed);
      if (disposed) { await discardCopyCapture(staged.id).catch(() => {}); return; }
      capture.current = staged.id;
      const value = await describeCapture(staged.id);
      if (value.count !== staged.count) throw new IpcFault('protocol_error');
      if (!disposed) setSummary(value);
    })().catch(error => { if (!disposed) setError(() => deleteErrorText(error)); })
      .finally(() => { if (!disposed) setWorking(false); });
    return () => {
      disposed = true;
      // While a start is in flight, `execute` releases the capture when it returns.
      const staged = capture.current;
      capture.current = null;
      if (staged && !sending.current) void discardCopyCapture(staged).catch(() => {
        // The dialog is gone; the service frees the capture when the app closes.
      });
    };
  }, [draft, projectId]);
  const dismiss = () => { if (!sending.current && !composing.current && !settling.current) close(); };
  const execute = async () => {
    const captureId = capture.current;
    if (!summary || !captureId || working || stopped || sending.current || composing.current || settling.current) return;
    if (mode === 'recycle' && !summary.fixedLocal) return;
    sending.current = true; setWorking(true); setError(null);
    let release = false;
    try {
      const job = await beginDeleteJob(captureId, mode, projectId);
      release = true;
      if (job.rootsTotal !== summary.count) throw new IpcFault('protocol_error');
      submitted(); close();
    } catch (error) {
      const code = toFaultCode(error);
      if (release || uncertainCodes.includes(code)) {
        // The job may be running. Never start a second one for the same selection.
        release = true; setStopped(true); submitted();
        setError(() => t("삭제 실행 상태를 확인하지 못했습니다. 복사·삭제 작업에서 결과를 확인하세요. 자동으로 다시 실행하지 않습니다.", "The delete execution status could not be confirmed. Check Copy and delete jobs for results. It will not run again automatically."));
      } else setError(() => deleteErrorText(error));
    } finally {
      sending.current = false;
      // Released once: after a (possible) start, or here when the dialog closed
      // during the request and its cleanup left the capture to this call.
      if (release || capture.current !== captureId) {
        if (capture.current === captureId) capture.current = null;
        void discardCopyCapture(captureId).catch(() => {
          // A started job keeps its own copy of the source list.
        });
      }
      setWorking(false);
    }
  };
  const number = (value: number) => new Intl.NumberFormat(locale()).format(value);
  const counts = summary ? { count: number(summary.count), folders: number(summary.folders), files: number(summary.files) } : null;
  const noRecycleBin = mode === 'recycle' && summary !== null && !summary.fixedLocal;
  return <dialog ref={dialog} className="operation-dialog" aria-labelledby={`${id}-title`} aria-describedby={summary ? `${id}-body` : undefined}
    onCancel={event => { event.preventDefault(); dismiss(); }}
    onKeyDown={event => {
      event.stopPropagation();
      const guarded = composing.current || settling.current || event.repeat || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229;
      if ((['Enter', 'Escape', ' '].includes(event.key) && guarded)
        || (event.key === 'Enter' && !(event.target instanceof HTMLButtonElement))) event.preventDefault();
    }}
    onKeyUp={() => { if (!composing.current) settling.current = false; }}
    onPointerDown={() => { if (!composing.current) settling.current = false; }}
    onCompositionStart={() => { composing.current = true; }}
    onCompositionEnd={() => { composing.current = false; settling.current = true; }}>
    <h2 id={`${id}-title`}>{mode === 'recycle' ? t("휴지통으로 이동", "Move to Recycle Bin") : t("영구 삭제", "Delete permanently")}</h2>
    {summary && counts ? <>
      <p id={`${id}-body`}>{mode === 'recycle'
        ? t("선택한 {count}개 항목(폴더 {folders}개, 파일 {files}개)을 휴지통으로 보냅니다. 폴더 안의 항목도 함께 이동합니다.", "Sends the {count} selected items ({folders} folders, {files} files) to the Recycle Bin, including everything inside the folders.", counts)
        : t("선택한 {count}개 항목(폴더 {folders}개, 파일 {files}개)을 영구 삭제합니다. 폴더 안의 모든 항목이 함께 지워지며 되돌릴 수 없습니다.", "Permanently deletes the {count} selected items ({folders} folders, {files} files). Everything inside the folders is deleted too. This cannot be undone.", counts)}</p>
      <dl className="operation-paths" tabIndex={0}><dt>{t("원본 ", "Sources: ")}{counts.count}{t("개", " items")}</dt>
        <dd>{summary.sample.map(source => <div key={source}>{source}</div>)}
          {summary.count > summary.sample.length && <div>{t("외 {rest}개", "and {rest} more", { rest: number(summary.count - summary.sample.length) })}</div>}</dd></dl>
      {noRecycleBin && <p role="alert">{t("이 드라이브에서는 휴지통을 쓸 수 없습니다. 영구 삭제하려면 Shift+Delete를 누르세요.", "The Recycle Bin is not available on this drive. Press Shift+Delete to delete permanently.")}</p>}
    </> : working && <p role="status">{t("원본 확인 중…", "Checking sources…")}</p>}
    {error && <p role="alert">{error()}</p>}
    <div className="operation-dialog__actions">
      <button type="button" disabled={working || stopped || !summary || noRecycleBin} onClick={() => void execute()}>{mode === 'recycle' ? t("휴지통으로 보내기", "Send to Recycle Bin") : t("영구 삭제", "Delete permanently")}</button>
      <button ref={cancel} type="button" disabled={sending.current} onClick={dismiss}>{t("취소", "Cancel")}</button>
    </div>
  </dialog>;
}
