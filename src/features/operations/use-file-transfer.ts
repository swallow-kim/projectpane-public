import { useOperationMessage } from './use-operation-message';
import { t, locale, useLanguage } from '../../shared/i18n';
import { beginCopyJob, captureCopyClipboard, copyJobActive, discardCopyCapture, exportCopyCapture, stageCopy, type StartedCopy } from './copy-job-client';
import { listServerJobs } from './server-job-client';
import { useEffect, useRef, useState } from 'react';
import type { FileActionDraft, OperationSelection, TransferMode, TransferPreview } from '../../shared/operations';
import type { ChosenExtensionItem, Identity } from '../../shared/contracts';
import { runExtensionItem } from '../../shared/ipc';
import { captureTransfer, exportToExplorer, fileActionNow, operationError, showFolderMenu, type ExplorerExportAction } from './operation-client';
import { clipboardSequence, markCutClipboard, newClipboardMarker, publishCopyCapture, readClipboardState, type ClipboardState } from './clipboard-client';
import { choosePasteSource, type ClipboardRecord } from './clipboard-record';
import { trackPointerTransfer } from './pointer-transfer';
import { canFallbackToCopy } from './cut-fallback';
import { faultMessage, IpcFault, serverFileFaultMessage, toFaultCode, type FaultCode } from '../../shared/fault';
import { readPreference, writePreference } from '../../shared/preferences';
import { isRemotePath, parseRemotePath } from '../../shared/remote-path';
import { noteServers, onServerChange } from '../remote/server-changes';
import { transferKind } from '../remote/transfer-plan';
import { alreadyHere, cannotMoveAcross, folderOf, PLANNING, refusesDrop, useServerTransfers, type Naming, type PaneItems, type ServerAction } from '../remote/use-server-transfers';
import { pickFolder } from '../../shared/BrowseFolderButton';
import type { ServerItems } from '../../shared/remote-files-ipc';

// The Windows menu command never ran when the host failed before it, so these codes need no "check whether it ran" hint.
const hostFailureCodes: readonly FaultCode[] = ['shell_host_exited', 'shell_host_unresponsive', 'shell_host_exits_repeatedly'];

const shellMenuNotice = (accepted: boolean) => accepted
  ? t("Windows 메뉴의 명령을 전달했습니다 · Windows가 처리하며 앱 작업 기록에 남지 않습니다", "Windows menu command sent · Handled by Windows; not recorded in the app log")
  : t("Windows 메뉴를 취소했습니다", "Windows menu cancelled");

function shellMenuFailure(error: unknown, folder = false): string {
  const code = toFaultCode(error);
  if (hostFailureCodes.includes(code)) return faultMessage(code);
  const detail = code === 'shell_command_interrupted' ? faultMessage(code) : operationError(error);
  if (folder) return t('Windows 메뉴를 처리하지 못했습니다. 명령이 실행됐는지 확인한 뒤, 기본 메뉴 또는 ‘탐색기에서 해당 폴더 열기’를 사용하세요. {error}', 'The Windows menu could not be processed. Check whether the command ran, then use the standard menu or Open this folder in Explorer. {error}', { error: detail });
  return t('Windows 메뉴를 처리하지 못했습니다. 명령이 실행됐는지 확인한 뒤, 기본 메뉴 또는 ‘탐색기에서 선택 항목 보기’를 사용하세요. {error}', 'The Windows menu could not be processed. Check whether the command ran, then use the standard menu or Show selected items in File Explorer. {error}', { error: detail });
}

const extensionNotice = (ran: boolean) => ran
  ? t("프로그램에 명령을 전달했습니다 · 앱 작업 기록에 남지 않습니다", "Command sent to the program · Not recorded in the app log")
  : t("프로그램의 명령을 실행하지 않았습니다", "The program's command was not run");

function extensionFailure(error: unknown): string {
  const code = toFaultCode(error);
  if (code === 'invalid_request') return t("프로그램의 메뉴가 바뀌어 아무것도 실행하지 않았습니다. 메뉴를 다시 여세요.", "The program's menu has changed, so nothing was run. Open the menu again.");
  if (hostFailureCodes.includes(code)) return t("프로그램의 메뉴 확장이 오류를 내 명령을 실행하지 못했습니다. 다시 시도하세요.", "The program's menu extension failed before the command ran. Try again.");
  if (code === 'shell_command_interrupted') return t("명령을 처리하는 중 프로그램의 메뉴 확장이 종료되었습니다. 명령이 실행됐는지 확인하세요.", "The program's menu extension ended while it handled the command. Check whether the command ran.");
  return t('프로그램의 명령을 실행하지 못했습니다. {error}', "The program's command could not be run. {error}", { error: operationError(error) });
}

/** The stage of a move on a server. It can have to wait there, and be cancelled until it has begun. */
const MOVING_ON_SERVER = '서버에서 이동 작업 시작';
function stageLabel(stage: string | null): string {
  switch (stage) {
    case '복사 작업 시작': return t('복사 작업 시작', 'Starting copy job');
    case '이동 작업 시작': case MOVING_ON_SERVER: return t('이동 작업 시작', 'Starting move');
    case '선택 항목 수집': return t('선택 항목 수집', 'Collecting selected items');
    case 'Windows로 선택 항목 전달': return t('Windows로 선택 항목 전달', 'Sending selected items to Windows');
    case '프로그램에 명령 전달': return t('프로그램에 명령 전달', 'Sending the command to the program');
    case 'Windows 메뉴 열기': return t('Windows 메뉴 열기', 'Opening the Windows menu');
    case 'Windows 클립보드 읽기': return t('Windows 클립보드 읽기', 'Reading Windows clipboard');
    case '끌어온 항목 수집': return t('끌어온 항목 수집', 'Collecting dropped items');
    case PLANNING: return t('보낼 항목 확인', 'Checking what to send');
    default: return t('파일 요청', 'File request');
  }
}
/** What a paste says of a copy or cut that nothing is pasted from any more. */
type Why = () => string;
const alreadyMoved: Why = () => t('잘라낸 항목은 이미 옮겼습니다. 다시 붙여넣으려면 새로 복사하거나 잘라내세요.', 'The cut items were already moved. Copy or cut again to paste them.');
/** What has become of cut items on a server, which the job `id` moves. */
async function movedOnServer(id: string): Promise<Why> {
  const job = (await listServerJobs().catch(() => [])).find(job => job.id === id);
  // The core only keeps the latest jobs.
  if (!job) return () => t('잘라낸 항목을 모두 옮겼는지 확인할 수 없습니다. 원래 폴더와 대상 폴더를 확인한 뒤 남은 항목을 다시 잘라내세요.', 'It is not known whether all of the cut items were moved. Check both folders, then cut the rest again.');
  if (copyJobActive(job)) return () => t('잘라낸 항목을 아직 옮기는 중입니다. 복사·삭제 작업에서 진행 상황을 확인하세요.', 'The cut items are still being moved. Check Copy and delete jobs for progress.');
  return job.status === 'succeeded' && job.counts.changed === job.rootsTotal ? alreadyMoved
    : () => t('잘라낸 항목을 모두 옮기지는 못했습니다. 복사·삭제 작업에서 결과를 확인한 뒤 남은 항목을 다시 잘라내세요.', 'Not all of the cut items were moved. Check the results in Copy and delete jobs, then cut the rest again.');
}
export const INTERNAL_TRANSFER = 'application/x-projectpane-transfer';
export const relativePathsCopied = (count: number, base: string) => t('상대경로 {count}개를 텍스트로 복사했습니다 · 기준: {base}', 'Copied {count} relative paths as text · Base: {base}', { count, base });
type Pasted = (job: StartedCopy, destination: string) => void;
/** What a paste finds on the Windows clipboard, or why it cannot tell. Looking can raise the clipboard's number; `before` is the one it had. */
type Looked = { readonly before: number | null; readonly state: ClipboardState | FaultCode };
/**
 * The copy or cut a waiting paste is about: one made before (`marker`, null for none in the app), or the one with number `ask`, not
 * finished when the paste was pressed. For a folder on a server the first also knows what the Windows clipboard held then.
 */
export type PasteTicket = { readonly marker: string | null; readonly looked?: Promise<Looked> } | { readonly ask: number };

export function useFileTransfer(projectId: string | null, open: (question: FileActionDraft | ServerAction) => void, target: (x: number, y: number) => string | null, refresh: () => void,
  /** A paste was asked for. What it answers is told the copy it started; `job.copyNames` are the names its copies got when new ones were chosen. */
  pasting: () => Pasted,
  /** An item on a server gets a name; see `useServerTransfers`. */
  naming: (item: Naming) => (name: string) => void,
  /** Another project is being loaded; the one on screen stays until it can be shown. */
  switching = false) {
  useLanguage();
  const [clipboard, setClipboard] = useState<ClipboardRecord | null>(null);
  const recordRef = useRef<ClipboardRecord | null>(null);
  const [busy, setBusy] = useState(false);
  const [finished, setFinished] = useState(0);
  const [copyRevision, setCopyRevision] = useState(0);
  const [stage, updateStage] = useState<string | null>(null);
  const stageRef = useRef<string | null>(null);
  const setStage = (value: string | null) => { stageRef.current = value; updateStage(value); };
  // The copy capture owned by the clipboard record (a copy's items or a cut's copy fallback).
  const copyCapture = useRef<string | null>(null);
  const heldCapture = useRef<string | null>(null);
  // The last copy or cut that came to its end here, and why nothing is pasted from it. A paste is still about that
  // one while the clipboard holds nothing newer.
  const ended = useRef<{ readonly record: ClipboardRecord; readonly why: () => Why | Promise<Why> } | null>(null);
  const copyCount = useRef(0);
  const dispatchUncertain = useRef(false);
  // Only a paste copies an item into the folder it is in at once, under a new name. A drag that
  // ends where it began is more likely a slip of the hand, so it asks.
  const startCopy = async (id: string, destination: string, pasted?: Pasted) => {
    const epoch = generation.current;
    setStage('복사 작업 시작'); dispatchUncertain.current = false;
    let job;
    try { job = await beginCopyJob(id, destination, projectId, pasted ? { newNames: 'own_folder' } : {}); }
    catch (error) {
      if (epoch !== generation.current) return true;
      if (toFaultCode(error) === 'destination_exists') {
        open({ kind: 'copy', root: destination, destination, selection: null,
          transfer: { token: id, mode: 'copy', count: copyCount.current }, copyConflict: true });
        return false;
      }
      dispatchUncertain.current = ['ipc_error', 'io_error', 'protocol_error', 'timeout'].includes(toFaultCode(error));
      if (dispatchUncertain.current) setCopyRevision(value => value + 1);
      throw error;
    }
    setCopyRevision(value => value + 1);
    if (epoch !== generation.current) return true;
    pasted?.(job, destination);
    setNotice(() => t('복사 작업 {count}개 시작. 복사·삭제 작업에서 진행 상황과 결과를 확인하세요.', 'Started copying {count} items. Check Copy and delete jobs for progress and results.', { count: job.rootsTotal.toLocaleString(locale()) }));
    return true;
  };
  const [error, setError] = useOperationMessage();
  const [notice, setNotice] = useOperationMessage();
  const pending = useRef(false);
  // Raised by a project switch: what was asked for in the project before does not start in this one. A copy, cut or move under way goes on.
  const generation = useRef(0);
  // Raised only when collecting is cancelled: a copy or cut belongs to the app, not to the project it was made in.
  const collecting = useRef(0);
  const collection = () => { const epoch = collecting.current; return () => epoch === collecting.current; };
  // Copies and cuts are numbered as they are asked for, also those that wait for their list. The number of
  // the one the record holds tells whether the one a paste was pressed after came about and is still the last.
  const lastAsk = useRef(0);
  const runningAsk = useRef<number | null>(null);
  const recordAsk = useRef(0);
  const askCopy = () => ++lastAsk.current;
  // The number of the one being collected.
  const copying = useRef<number | null>(null);
  const recorded = (ask: number) => { recordAsk.current = ask; if (lost.current && lost.current.ask < ask) lost.current = null; };
  // A copy or cut that waited was not run, and the Windows clipboard's number then. It showed as waiting, so
  // the next paste does not take an earlier one in its place unasked.
  const lost = useRef<{ readonly ask: number; readonly sequence: Promise<number | null> } | null>(null);
  const serverMove = useRef<AbortController | null>(null);
  const drag = useRef<{ token: string; selection: OperationSelection } | null>(null);
  const cancelPointer = useRef<(() => void) | null>(null);
  const loading = useRef(switching);
  loading.current = switching;
  // What a copy, cut, move or paste says while the next project loads is shown in that project; the switch does not clear it.
  const late = useRef(false);
  const tellError = (message: () => string) => { late.current = loading.current; setError(message); };
  const tellNotice = (message: () => string) => { late.current = loading.current; setNotice(message); };
  const servers = useServerTransfers({ generation, ask: open, setStage, tellError, tellNotice, naming, jobStarted: () => setCopyRevision(value => value + 1) });
  const releaseHeld = () => { if (heldCapture.current) void discardCopyCapture(heldCapture.current).catch(() => {}); heldCapture.current = null; };
  // A project switch ends drags, messages and open questions. The cut or copy stays, so it can be pasted in another project.
  useEffect(() => {
    if (!late.current) { setError(null); setNotice(null); }
    drag.current = null;
    return () => { generation.current++; cancelPointer.current?.(); releaseHeld(); servers.stopPlanning(); };
  }, [projectId]);
  useEffect(() => { if (!switching) late.current = false; }, [switching]);
  useEffect(() => () => {
    collecting.current++;
    if (copyCapture.current) void discardCopyCapture(copyCapture.current).catch(() => {});
    copyCapture.current = null; recordRef.current = null;
  }, []);
  const copyFailure = (error: unknown) => { const failedStage = stageRef.current; const uncertain = dispatchUncertain.current; return () => uncertain
    ? t("복사 실행 상태를 확인하지 못했습니다. 복사·삭제 작업에서 결과를 확인하세요. 자동으로 다시 실행하지 않습니다.", "The copy execution status could not be confirmed. Check Copy and delete jobs for results. It will not run again automatically.")
    : stageLabel(failedStage) + ': ' + operationError(error); };
  const busyMessage = (at = stageRef.current) => setError(() => t('현재 {stage} 처리 중입니다. 완료 후 다시 시도하거나 항목 수집을 취소하세요.', '{stage} is in progress. Try again when it finishes, or cancel item collection.', { stage: stageLabel(at) }));
  const begin = () => {
    if (pending.current) { busyMessage(); return false; }
    pending.current = true; dispatchUncertain.current = false; setBusy(true); setError(null); setNotice(null);
    return true;
  };
  const finish = () => { pending.current = false; copying.current = null; setFinished(value => value + 1); setBusy(false); setStage(null); };
  // A capture kept for an open dialog that is not the clipboard record.
  const hold = (id: string) => { if (heldCapture.current && heldCapture.current !== id) void discardCopyCapture(heldCapture.current).catch(() => {}); heldCapture.current = id; };
  // Drops only the app record; the Windows clipboard is left as it is.
  const dropRecord = () => {
    if (copyCapture.current) void discardCopyCapture(copyCapture.current).catch(() => {});
    copyCapture.current = null; recordRef.current = null; setClipboard(null);
  };
  const keepRecord = (record: ClipboardRecord, copyId: string | null) => {
    if (copyCapture.current && copyCapture.current !== copyId) void discardCopyCapture(copyCapture.current).catch(() => {});
    copyCapture.current = copyId; recordRef.current = record; ended.current = null; setClipboard(record);
  };
  const endRecord = (record: ClipboardRecord, why: () => Why | Promise<Why>) => {
    if (recordRef.current?.marker !== record.marker) return;
    dropRecord();
    ended.current = { record, why };
  };
  // Items on a server go by its name, which can stand for another one now.
  useEffect(() => onServerChange(server => {
    const record = recordRef.current;
    if (!record || !('items' in record.transfer) || parseRemotePath(record.transfer.items.folder)?.server !== server) return;
    endRecord(record, () => () => t('{server} 서버의 설정이 바뀌었거나 목록에서 제거되어, 그 서버에서 복사하거나 잘라낸 항목을 붙여넣지 않았습니다. 다시 복사하거나 잘라내세요.', 'The settings of {server} have changed or it was removed from the list, so what was copied or cut there was not pasted. Copy or cut again.', { server }));
  }), []);
  // Copy and cut read only the clipboard number, never its content, so a clipboard another
  // program left unreadable cannot block them. Paste reads the full state and fails closed.
  const readSequence = () => clipboardSequence().catch(() => null);
  // Reads the clipboard number again, still before any write, and returns the number a record
  // that Windows did not take is matched against. Without a usable number the captures are discarded.
  const baseline = async (before: number | null, alive: () => boolean, captures: readonly string[]) => {
    const current = await readSequence();
    const changed = before !== null && current !== before;
    const sequence = before ?? current;
    if (changed || sequence === null || !alive()) {
      for (const id of captures) await discardCopyCapture(id).catch(() => {});
      if (alive()) tellError(() => changed
        ? t('선택 항목을 모으는 동안 Windows 클립보드가 바뀌어 취소했습니다. 다시 시도하세요.', 'The Windows clipboard changed while the items were being collected, so this was cancelled. Try again.')
        : t('Windows 클립보드를 읽을 수 없어 복사·잘라내기를 취소했습니다. 잠시 후 다시 시도하세요.', 'The Windows clipboard could not be read, so the copy or cut was cancelled. Try again shortly.'));
      return null;
    }
    return sequence;
  };
  // Keeps what only this app can paste: Windows gets nothing but the record's marker, so nothing older is pasted elsewhere.
  const keepInApp = async (base: Omit<ClipboardRecord, 'windows'>, copyId: string | null, sequenceBefore: number, ask: number, alive: () => boolean) => {
    keepRecord({ ...base, windows: { kind: 'not_written', sequenceBefore } }, copyId);
    recorded(ask);
    setStage('Windows로 선택 항목 전달');
    try {
      const sequence = await markCutClipboard(base.marker);
      if (!alive() || recordRef.current?.marker !== base.marker) return;
      keepRecord({ ...base, windows: { kind: 'written', sequence } }, copyId);
    } catch {
      if (!alive() || recordRef.current?.marker !== base.marker) return;
      tellError(() => base.transfer.mode === 'move'
        ? t('잘라냈습니다 · ProjectPane 안에서만 붙여넣을 수 있습니다. Windows 클립보드를 바꾸지 못해 탐색기에서는 이전 내용이 붙여넣어질 수 있습니다.', 'Cut · You can paste only inside ProjectPane. The Windows clipboard could not be changed, so File Explorer may paste its earlier contents.')
        : t('복사했습니다 · ProjectPane 안에서만 붙여넣을 수 있습니다. Windows 클립보드를 바꾸지 못해 탐색기에서는 이전 내용이 붙여넣어질 수 있습니다.', 'Copied · You can paste only inside ProjectPane. The Windows clipboard could not be changed, so File Explorer may paste its earlier contents.'));
    }
  };
  // Items on a server are read when they are pasted.
  const remember = async (mode: TransferMode, items: ServerItems) => {
    const ask = runningAsk.current ?? askCopy();
    if (!begin()) return;
    copying.current = ask;
    const alive = collection(), isAnother = noteServers(items.folder);
    try {
      const sequenceBefore = await baseline(await readSequence(), alive, []);
      if (sequenceBefore === null) return;
      if (isAnother()) { tellError(() => serverFileFaultMessage('server_changed')); return; }
      await keepInApp({ transfer: { mode, count: items.names.length, items }, marker: newClipboardMarker() }, null, sequenceBefore, ask, alive);
    } finally { finish(); }
  };
  const copy = async (selection: OperationSelection) => {
    const ask = runningAsk.current ?? askCopy();
    if (!begin()) return;
    copying.current = ask;
    const alive = collection();
    try {
      const firstSequence = await readSequence();
      if (!alive()) return;
      setStage('선택 항목 수집');
      const result = await stageCopy(selection, alive);
      if (!alive()) { await discardCopyCapture(result.id); return; }
      const sequenceBefore = await baseline(firstSequence, alive, [result.id]);
      if (sequenceBefore === null) return;
      copyCount.current = result.count;
      const marker = newClipboardMarker();
      const transfer = { token: result.id, mode: 'copy' as const, count: result.count };
      keepRecord({ transfer, marker, windows: { kind: 'not_written', sequenceBefore } }, result.id);
      recorded(ask);
      setStage('Windows로 선택 항목 전달');
      try {
        const sequence = await publishCopyCapture(result.id, marker);
        if (!alive() || recordRef.current?.marker !== marker) return;
        keepRecord({ transfer, marker, windows: { kind: 'written', sequence } }, result.id);
      } catch (failure) {
        if (!alive() || recordRef.current?.marker !== marker) return;
        tellError(() => ['io_error', 'access_denied'].includes(toFaultCode(failure))
          ? t('앱 안에서는 붙여넣을 수 있지만 Windows 클립보드에 올리지 못했습니다. 다른 프로그램이 클립보드를 쓰는 중일 수 있습니다. 탐색기에 붙여넣으려면 다시 복사하세요.', 'You can paste inside the app, but the items could not be put on the Windows clipboard. Another program may be using the clipboard. Copy again to paste in File Explorer.')
          : t('앱 안에서는 붙여넣을 수 있지만 Windows 클립보드에 올리지 못했습니다. 탐색기에 붙여넣으려면 선택을 줄이거나 같은 폴더의 항목만 골라 다시 복사하세요.', 'You can paste inside the app, but the items could not be put on the Windows clipboard. To paste in File Explorer, select fewer items or items from one folder and copy again.'));
      }
    } catch (error) { if (alive()) tellError(copyFailure(error)); }
    finally { finish(); }
  };
  // Collects a move token and, while the source listing is alive, a separately
  // validated copy-only snapshot. Capability and limit failures switch to copy.
  const collectMove = async (selection: OperationSelection, alive: () => boolean) => {
    let result: TransferPreview;
    try {
      if (selection.entryIds.length > 1024) throw new IpcFault('payload_limit');
      // The app keeps one cut and this one takes its place, even if it then fails: usually the earlier one cannot be moved any more.
      if (recordRef.current?.transfer.mode === 'move') dropRecord();
      result = await captureTransfer('move', selection);
    } catch (failure) {
      if (!alive()) return null;
      if (!canFallbackToCopy(failure)) throw failure;
      const copied = await stageCopy(selection, alive);
      if (!alive()) { await discardCopyCapture(copied.id); return null; }
      return { kind: 'fallback' as const, failure, copied };
    }
    let copyFallback: TransferPreview | undefined;
    try {
      const copied = await stageCopy(selection, alive);
      copyFallback = { token: copied.id, mode: 'copy', count: copied.count };
    } catch { /* A failed copy snapshot does not disable a supported move. */ }
    if (!alive()) { if (copyFallback) await discardCopyCapture(copyFallback.token).catch(() => {}); return null; }
    return { kind: 'move' as const, result, copyFallback };
  };
  const cut = async (selection: OperationSelection) => {
    const ask = runningAsk.current ?? askCopy();
    if (!begin()) return;
    copying.current = ask;
    const epoch = generation.current;
    const alive = collection();
    try {
      const firstSequence = await readSequence();
      if (!alive()) return;
      setStage('선택 항목 수집');
      const collected = await collectMove(selection, alive);
      if (!collected) return;
      if (collected.kind === 'fallback') {
        // The switch to copy leaves the Windows clipboard alone.
        const { copied, failure } = collected;
        const sequenceBefore = await baseline(firstSequence, alive, [copied.id]);
        if (sequenceBefore === null) return;
        copyCount.current = copied.count;
        const transfer = { token: copied.id, mode: 'copy' as const, count: copied.count };
        const fallbackCode = toFaultCode(failure);
        keepRecord({ transfer, fallbackCode, marker: newClipboardMarker(), windows: { kind: 'not_written', sequenceBefore } }, copied.id);
        recorded(ask);
        // Pasting asks as well, so a project opened meanwhile is not interrupted.
        if (epoch === generation.current) open({ kind: 'copy', root: '', destination: '', selection: null, transfer, copyFallbackCode: fallbackCode });
        return;
      }
      const { result, copyFallback } = collected;
      const sequenceBefore = await baseline(firstSequence, alive, copyFallback ? [copyFallback.token] : []);
      if (sequenceBefore === null) return;
      await keepInApp({ transfer: result, ...(copyFallback ? { copyFallback } : {}), marker: newClipboardMarker() }, copyFallback?.token ?? null, sequenceBefore, ask, alive);
    } catch (error) { if (alive()) tellError(copyFailure(error)); }
    finally { finish(); }
  };
  /**
   * Moves cut items to `root` at once. Nothing is overwritten: a taken name or changed originals refuse
   * the whole move before it starts. When a move is not possible there, it asks to copy `copyFallback`.
   */
  const startMove = async (transfer: TransferPreview, copyFallback: TransferPreview | undefined, root: string) => {
    const epoch = generation.current;
    setStage('이동 작업 시작');
    let id: string | null;
    try {
      id = await fileActionNow({ kind: 'move', root, selection: null, transfer }, root, projectId);
    } catch (error) {
      // The switch under way would close the question unanswered, so then the reason is told instead.
      if (copyFallback && canFallbackToCopy(error) && epoch === generation.current && !loading.current) {
        copyCount.current = copyFallback.count;
        open({ kind: 'copy', root, destination: root, selection: null, transfer: copyFallback, copyFallbackCode: toFaultCode(error) });
      } else tellError(() => operationError(error, 'move')); // Told after a project switch too: the move was asked for and did not happen.
      return;
    }
    const record = recordRef.current;
    if (record && 'token' in record.transfer && record.transfer.token === transfer.token) {
      if (id !== null) endRecord(record, () => alreadyMoved); else dropRecord();
    }
    if (id === null) tellError(() => t("작업 접수 상태를 확인하지 못했습니다. 상단 파일 작업 버튼을 확인하세요. 자동으로 다시 실행하지 않습니다.", "The request status could not be confirmed. Check File operations at the top. It will not run again automatically."));
    else tellNotice(() => t('이동 작업 {count}개 시작. 파일 작업에서 진행 상황과 결과를 확인하세요.', 'Started moving {count} items. Check File operations for progress and results.', { count: transfer.count.toLocaleString(locale()) }));
    setCopyRevision(value => value + 1);
    refresh();
  };
  // Panel drag and drop: never reads or changes the clipboard record or Windows. `isSourceAnother` is from the
  // moment the items were picked up.
  const dropTransfer = async (mode: TransferMode, items: PaneItems, destination: string, isSourceAnother = noteServers(folderOf(items))) => {
    const isTargetAnother = noteServers(destination), isAnother = () => isSourceAnother() || isTargetAnother();
    if (!begin()) return;
    if (refusesDrop(items, destination, mode === 'move')) { finish(); tellError(cannotMoveAcross); return; }
    if ('folder' in items && items.folder === destination) {
      finish();
      tellNotice(() => mode === 'move' ? alreadyHere() : `${alreadyHere()} ${t('사본을 만들려면 복사한 뒤 붙여넣으세요.', 'To make a copy here, copy the items and paste them.')}`);
      return;
    }
    // A drop on the wrong folder is easy and a move cannot be undone, so it asks first. The dialog moves
    // the selection itself, so an earlier cut stays as it is.
    if (mode === 'move') { finish(); open('folder' in items ? { ask: 'move', items, target: destination, isAnother } : { kind: 'move', root: destination, destination, selection: items }); return; }
    const epoch = generation.current;
    try {
      if ('folder' in items) { await servers.copy(items, destination, items.names.length, isAnother); return; }
      setStage('선택 항목 수집');
      const result = await stageCopy(items, () => epoch === generation.current);
      if (epoch !== generation.current) { await discardCopyCapture(result.id); return; }
      if (isRemotePath(destination)) { await copyCaptured(result.id, result.count, destination, epoch, isAnother); return; }
      hold(result.id); copyCount.current = result.count;
      await startCopy(result.id, destination);
    } catch (error) { if (epoch === generation.current) tellError(copyFailure(error)); }
    finally { finish(); }
  };
  const exportNative = async (selection: OperationSelection, action: ExplorerExportAction, basePath: string | null = null) => {
    if (!begin()) return;
    const epoch = generation.current;
    try {
      setStage('Windows로 선택 항목 전달');
      let accepted: boolean;
      if (action === 'drag') {
        setStage('선택 항목 수집');
        const captured = await stageCopy(selection, () => epoch === generation.current);
        try {
          if (epoch !== generation.current) return;
          setStage('Windows로 선택 항목 전달');
          accepted = await exportCopyCapture(captured.id, action);
        } finally { await discardCopyCapture(captured.id).catch(() => {}); }
      } else {
        accepted = await exportToExplorer(selection, action, basePath);
        // Chosen or dismissed, the Windows menu was used: warm it at the next start.
        if (action === 'context_menu') writePreference('shellMenuUsed', true);
      }
      if (action === 'absolute_path' || action === 'relative_path') {
        if (!accepted) throw new Error('Path clipboard write not confirmed');
        if (epoch === generation.current) {
          dropRecord();
          setNotice(() => action === 'absolute_path'
            ? t('절대경로 {count}개를 텍스트로 복사했습니다', 'Copied {count} absolute paths as text', { count: selection.entryIds.length })
            : relativePathsCopied(selection.entryIds.length, basePath ?? ''));
        }
        return;
      }
      if (epoch === generation.current) setNotice(() => action === 'reveal' ? t("탐색기에 선택 항목 표시를 요청했습니다", "Requested selected items in File Explorer")
        : action === 'context_menu' ? shellMenuNotice(accepted)
        : action === 'properties' ? t("Windows 속성 창을 요청했습니다", "Requested Windows properties")
        : accepted ? t("외부 앱에 복사 요청을 전달했습니다", "Copy request sent to the external app") : t("외부 끌기를 취소했습니다", "External drag cancelled"));
    }
    catch (error) { if (epoch === generation.current) setError(() => action === 'absolute_path' || action === 'relative_path'
      ? t("경로를 클립보드에 복사하지 못했습니다. 선택 항목과 현재 패널의 기준 폴더를 확인하고 다시 시도하세요.", "Paths could not be copied to the clipboard. Check the selection and the current panel’s base folder, then try again.")
      : action === 'context_menu' ? shellMenuFailure(error)
      : operationError(error)); }
    finally { finish(); }
  };
  // Text that the window has itself, as for paths on a server. It takes the place of what was copied before.
  const copyText = async (text: string, told: () => string) => {
    if (!begin()) return;
    const epoch = generation.current;
    try {
      await navigator.clipboard.writeText(text);
      if (epoch === generation.current) { dropRecord(); setNotice(told); }
    } catch {
      if (epoch === generation.current) setError(() => t("텍스트를 클립보드에 복사하지 못했습니다. 다시 시도하세요.", "The text could not be copied to the clipboard. Try again."));
    } finally { finish(); }
  };
  // The Windows menu of the folder's empty space: no selection goes with it.
  const folderMenu = async (identity: Identity) => {
    if (!begin()) return;
    const epoch = generation.current;
    try {
      setStage('Windows 메뉴 열기');
      const accepted = await showFolderMenu(identity);
      writePreference('shellMenuUsed', true);
      if (epoch === generation.current) setNotice(() => shellMenuNotice(accepted));
    } catch (error) { if (epoch === generation.current) setError(() => shellMenuFailure(error, true)); }
    finally { finish(); }
  };
  // An item another program added to the app menu, for entries or the folder's empty space.
  const extensionItem = async (identity: Identity, entryIds: readonly string[], item: ChosenExtensionItem) => {
    if (!begin()) return;
    const epoch = generation.current;
    try {
      setStage('프로그램에 명령 전달');
      const ran = await runExtensionItem(identity, entryIds, item);
      if (epoch === generation.current) setNotice(() => extensionNotice(ran));
    } catch (error) { if (epoch === generation.current) setError(() => extensionFailure(error)); }
    finally { finish(); }
  };
  const pickAndDownload = async (items: ServerItems, start: string) => {
    const isAnother = noteServers(items.folder);
    try {
      const target = await pickFolder(start, t('내려받을 폴더 선택', 'Choose where to download'));
      if (target !== null) await dropTransfer('copy', items, target, isAnother);
    } catch (error) {
      // Another dialog of the app is open already: Windows shows it in front.
      if (toFaultCode(error) !== 'busy') tellError(() => t('폴더 선택 창을 열지 못했습니다.', 'Could not open the folder dialog.'));
    }
  };
  // Copies a capture to `root`; keeps it only while a name-conflict dialog needs it. What goes to a server is read by the plan for it.
  const copyCaptured = async (id: string, count: number, root: string, epoch: number, isAnother: () => boolean, pasted?: Pasted) => {
    let retained = false;
    try {
      if (epoch === generation.current && isRemotePath(root)) await servers.copy({ capture: id }, root, count, isAnother);
      else if (epoch === generation.current) {
        copyCount.current = count;
        retained = !await startCopy(id, root, pasted);
        if (retained) hold(id);
      }
    } finally { if (!retained) await discardCopyCapture(id).catch(() => {}); }
  };
  const importNative = async (root: string, paths: readonly string[]) => {
    if (!begin()) return;
    const epoch = generation.current, isAnother = noteServers(root);
    try {
      setStage('끌어온 항목 수집');
      const result = await stageCopy(paths, () => epoch === generation.current);
      await copyCaptured(result.id, result.count, root, epoch, isAnother);
    } catch (error) { if (epoch === generation.current) setError(copyFailure(error)); }
    finally { finish(); }
  };
  // The copies and cuts that wait for their list to be read, by pane.
  const awaited = useRef(new Map<number, readonly number[]>());
  const [awaiting, setAwaiting] = useState<readonly number[]>([]);
  const awaitItems = (pane: number, asks: readonly number[]) => {
    const tell = () => setAwaiting([...awaited.current.keys()]);
    awaited.current.set(pane, asks); tell();
    return () => { awaited.current.delete(pane); tell(); };
  };
  // Files for a server are read long after the paste was pressed, so it is about those that were there then.
  const lookForServer = async (): Promise<Looked> => {
    try { const before = await clipboardSequence(); return { before, state: await readClipboardState(before).catch(toFaultCode) }; }
    catch (error) { return { before: null, state: toFaultCode(error) }; }
  };
  // What a paste into `root` pressed now is about. It may have to wait, and must not paste anything else then: the copy
  // or cut it follows may fail, or something else may be copied meanwhile. Nothing is looked at while a copy is still
  // being collected, which ends when the clipboard's number changes.
  const pasteTicket = (follows: boolean, root: string): PasteTicket => follows || awaited.current.size > 0 || copying.current !== null
    ? { ask: lastAsk.current } : { marker: recordRef.current?.marker ?? null, ...(isRemotePath(root) ? { looked: lookForServer() } : {}) };
  const pasteStands = (ticket: PasteTicket) => 'ask' in ticket ? ticket.ask === recordAsk.current : ticket.marker === (recordRef.current?.marker ?? null);
  // A paste waits only for the one asked for just before it, so panes never wait for each other.
  const pasteComes = (ticket: PasteTicket) => 'ask' in ticket && (copying.current === ticket.ask || [...awaited.current.values()].some(asks => asks.includes(ticket.ask)));
  // What was copied or cut on a server, or is pasted into a folder there. A record of a server that is another one now is gone already.
  const pasteWithServer = async (record: ClipboardRecord, root: string, isAnother: () => boolean) => {
    const { transfer } = record;
    const items = 'items' in transfer ? transfer.items : { capture: transfer.token };
    // A cut that was switched to a copy still is one for the person.
    const kind = transferKind('folder' in items ? items.folder : '', root, transfer.mode === 'move' || record.fallbackCode ? 'cut' : 'copy');
    if (typeof kind !== 'string') { tellError(cannotMoveAcross); return; }
    if (kind !== 'server_move' || !('folder' in items)) { await servers.copy(items, root, transfer.count, isAnother); return; }
    if (items.folder === root) { tellNotice(alreadyHere); return; }
    setStage(MOVING_ON_SERVER);
    const giveUp = new AbortController();
    serverMove.current = giveUp;
    let id: string;
    try { id = await servers.move(items, root, isAnother, giveUp.signal); }
    catch (error) {
      const code = toFaultCode(error);
      // Told after a project switch too: the move was asked for and did not happen. Whoever has cancelled it knows that.
      if (!giveUp.signal.aborted || code !== 'cancelled') tellError(() => `${stageLabel(MOVING_ON_SERVER)}: ${serverFileFaultMessage(code)}`);
      return;
    } finally { serverMove.current = null; }
    endRecord(record, () => movedOnServer(id));
  };
  // What the Windows clipboard holds for a paste into `root`, null when it cannot be read.
  const lookAt = async (root: string, ticket?: PasteTicket): Promise<{ readonly state: ClipboardState | null; readonly before?: number | null }> => {
    if (!isRemotePath(root)) return { state: await readClipboardState().catch(() => null) };
    setStage('Windows 클립보드 읽기');
    const { state, before } = await ((ticket && 'looked' in ticket ? ticket.looked : undefined) ?? lookForServer());
    if (state === 'stale_request') throw new IpcFault(state);
    return { state: typeof state === 'string' ? null : state, before };
  };
  // What runs now has waited for its turn; a paste has its ticket.
  const inTurn = useRef<{ readonly ticket?: PasteTicket } | null>(null);
  const paste = async (root: string, legacy: boolean, pane?: number) => {
    const ticket = inTurn.current?.ticket, onServer = isRemotePath(root);
    if (!inTurn.current && [...awaited.current.keys()].some(other => other !== pane)) { busyMessage('선택 항목 수집'); return; }
    if (!begin()) return;
    // One that waited is given up when its folder is not on the same server any more.
    const epoch = generation.current, isAnother = noteServers(root);
    // Reading the clipboard and collecting its items can take seconds, in which something else may be selected.
    const pasted = pasting();
    try {
      const { state, before } = await lookAt(root, ticket);
      if (epoch !== generation.current) return;
      const record = recordRef.current;
      const source = choosePasteSource(record, state, before);
      if (state && lost.current) {
        const { sequence } = lost.current;
        lost.current = null;
        const then = await sequence;
        if (epoch !== generation.current) return;
        // Only something another program copied since then is what this paste is for.
        if (source === 'record' || then === null || then === (before ?? state.sequence)) {
          tellError(() => t('앞의 복사나 잘라내기가 실행되지 않아 붙여넣지 않았습니다. 다시 복사하거나 잘라내세요. 그대로 다시 붙여넣으면 그 전에 복사하거나 잘라낸 항목을 붙여넣습니다.', 'The copy or cut before this was not run, so nothing was pasted. Copy or cut again. Pasting once more pastes what was copied or cut before that.'));
          return;
        }
      }
      if (!record && ended.current && choosePasteSource(ended.current.record, state, before) === 'record') {
        const why = await ended.current.why();
        if (epoch === generation.current) tellError(why);
        return;
      }
      // A record Windows no longer matches is not offered again. A failed read
      // proves nothing about the clipboard, so the record is kept for the next try.
      if (record && source !== 'record' && source !== 'cut_expired' && source !== 'unavailable') dropRecord();
      if (source === 'record' && record) {
        if ('items' in record.transfer || onServer) await pasteWithServer(record, root, isAnother);
        else if (record.transfer.mode === 'move') await startMove(record.transfer, record.copyFallback, root);
        // A cut that was switched to a copy is confirmed every time it is pasted.
        else if (record.fallbackCode) open({ kind: 'copy', root, destination: root, selection: null, transfer: record.transfer, copyFallbackCode: record.fallbackCode });
        else { copyCount.current = record.transfer.count; await startCopy(record.transfer.token, root, pasted); }
      } else if (source === 'cut_expired') {
        dropRecord();
        tellError(() => t("Windows 클립보드가 바뀌어 앱 잘라내기를 취소했습니다. Ctrl+V를 다시 누르면 Windows에서 붙여넣습니다.", "The Windows clipboard changed, so the in-app cut was cancelled. Press Ctrl+V again to paste from Windows."));
      } else if (source === 'windows_cut' && onServer) tellError(cannotMoveAcross);
      else if (state && (source === 'windows_copy' || source === 'windows_cut')) {
        // It was about a copy of this app, and something else has taken the place of that.
        if (onServer && ticket && 'ask' in ticket) throw new IpcFault('stale_request');
        setStage('Windows 클립보드 읽기');
        const result = await captureCopyClipboard(onServer ? state.sequence : null, source === 'windows_cut');
        if (source === 'windows_copy') await copyCaptured(result.id, result.count, root, epoch, isAnother, pasted);
        else if (epoch !== generation.current) await discardCopyCapture(result.id).catch(() => {});
        else {
          hold(result.id); copyCount.current = result.count;
          open({ kind: 'copy', root, destination: root, selection: null, transfer: { token: result.id, mode: 'copy', count: result.count },
            copyFallbackReason: t('다른 프로그램에서 잘라낸 항목입니다. ProjectPane은 다른 프로그램의 항목을 옮기지 않고 복사만 합니다. 원본은 그대로 남습니다. 대상 폴더를 확인한 뒤 복사를 누르세요.', "These items were cut in another program. ProjectPane does not move another program's items; it only copies them. The originals will remain. Check the destination folder, then click Copy.") });
        }
      } else tellError(() => source === 'stale_marker' ? t('앱 안에서만 붙여넣을 수 있는 항목은 비우거나 앱을 다시 시작하면 사라집니다. 다시 복사하거나 다시 잘라내세요.', 'Items that can be pasted only in the app are dropped when you clear them or restart the app. Copy or cut them again.')
        : source === 'nothing' ? t('Windows 클립보드에 붙여넣을 파일이나 폴더가 없습니다.', 'The Windows clipboard holds no files or folders to paste.')
        : source === 'unsupported' ? t('원본 프로그램이 바로 가기 만들기로 올린 항목은 붙여넣을 수 없습니다. 원본 프로그램에서 복사한 뒤 다시 붙여넣으세요.', 'Items offered for creating shortcuts cannot be pasted. Copy them in the original program, then paste again.')
        : t('Windows 클립보드를 읽을 수 없어 붙여넣지 않았습니다. 잠시 후 다시 시도하세요.', 'The Windows clipboard could not be read, so nothing was pasted. Try again shortly.'));
    } catch (error) {
      const code = toFaultCode(error), isReading = stageRef.current === 'Windows 클립보드 읽기';
      if (epoch === generation.current) tellError(isReading && onServer && ['stale_request', 'invalid_request'].includes(code)
        ? () => t("Windows 클립보드가 바뀌어 붙여넣지 않았습니다. 다시 붙여넣으세요.", "The Windows clipboard changed, so nothing was pasted. Paste again.")
        : isReading && code === 'invalid_request' ? () => t("Windows 클립보드가 바뀌어 붙여넣지 않았습니다. 다시 시도하세요.", "The Windows clipboard changed, so nothing was pasted. Try again.")
        : copyFailure(error));
    } finally {
      finish();
      if (legacy && epoch === generation.current && !readPreference('legacyPasteNoticeShown')) {
        setNotice(() => t('Ctrl+Shift+V는 이제 Ctrl+V와 같습니다. 다음 버전에서 없어집니다.', 'Ctrl+Shift+V now works like Ctrl+V and will be removed in the next version.'));
        writePreference('legacyPasteNoticeShown', true);
      }
    }
  };
  return {
    clipboard, busy, error: error?.() ?? null, notice: notice?.() ?? null, stage: stage === null ? null : stageLabel(stage), copyRevision,
    canCancelPreparing: busy && ['선택 항목 수집', '끌어온 항목 수집', 'Windows 클립보드 읽기', PLANNING, MOVING_ON_SERVER].includes(stage ?? ''),
    cancelPreparing: () => {
      // It is given up as a whole and its items stay cut, or it says that it had begun already.
      if (serverMove.current) { serverMove.current.abort(); return; }
      generation.current++; collecting.current++; servers.stopPlanning(); setNotice(() => t("항목 수집 취소 요청. 이미 실행한 복사는 복사·삭제 작업에서 취소하세요.", "Requested cancellation of item collection. Cancel copies already running in Copy and delete jobs."));
    },
    clear: () => {
      if (pending.current || !recordRef.current) return false;
      const cut = recordRef.current.transfer.mode === 'move';
      const onWindows = recordRef.current.windows.kind === 'written' && 'token' in recordRef.current.transfer;
      dropRecord(); setError(null);
      setNotice(() => cut ? t("잘라내기를 취소했습니다", "Cancelled the cut")
        : onWindows ? t("앱의 복사 기록을 비웠습니다. Windows 클립보드에는 그대로 남아 있습니다.", "Cleared the app's copy record. The items are still on the Windows clipboard.")
          : t("앱의 복사 기록을 비웠습니다", "Cleared the app's copy record"));
      return true;
    },
    exportNative: (selection: OperationSelection, action: Exclude<ExplorerExportAction, 'drag'>, basePath: string | null = null) => { void exportNative(selection, action, basePath); },
    copyText: (text: string, told: () => string) => { void copyText(text, told); },
    folderMenu: (identity: Identity) => { void folderMenu(identity); },
    extensionItem: (identity: Identity, entryIds: readonly string[], item: ChosenExtensionItem) => { void extensionItem(identity, entryIds, item); },
    /** Copies items dropped from outside the app; the clipboard is never read. */
    importNative: (root: string, paths: readonly string[]) => { void importNative(root, paths); },
    /** Without `items` they can be dragged, but dropped nowhere. */
    beginPointerDrag: (items: PaneItems | null, event: PointerEvent, started: () => void) => {
      if (pending.current || event.button !== 0) return;
      const isAnother = noteServers(items ? folderOf(items) : '');
      cancelPointer.current?.();
      cancelPointer.current = trackPointerTransfer(event, {
        started,
        target,
        refuses: (root, move) => items === null || refusesDrop(items, root, move),
        internal: (root, move) => { if (items) void dropTransfer(move ? 'move' : 'copy', items, root, isAnother); },
        // Other programs cannot read what is on a server.
        external: () => { if (items && !('folder' in items)) void exportNative(items, 'drag'); },
      });
    },
    copy: (items: PaneItems) => { void ('folder' in items ? remember('copy', items) : copy(items)); },
    cut: (items: PaneItems) => { void ('folder' in items ? remember('move', items) : cut(items)); },
    /** Copies to a folder of this PC. Without `target` the person picks one, from `start` on. */
    download: (items: ServerItems, target: string | undefined, start: string) => { void (target === undefined ? pickAndDownload(items, start) : dropTransfer('copy', items, target)); },
    servers,
    paste: (root: string, legacy = false, pane?: number) => { void paste(root, legacy, pane); },
    /** For a paste that has to wait: what it is about, and whether that still is what a paste would take. `follows` when a copy or cut waits before it. */
    pasteTicket, pasteStands,
    /** Whether the copy or cut a paste is about still waits or runs. */
    pasteComes,
    /** Numbers a copy or cut that has to wait. */
    askCopy, newestAsk: () => lastAsk.current,
    /** Whether a copy, cut or paste runs right now, also one started since the last render; `finished` changes when it ends. */
    occupied: () => pending.current, finished,
    /** Whether a copy or cut asked for after this one already ran, which would have taken its place. */
    superseded: (ask: number) => ask < recordAsk.current,
    /** Runs what waited, a copy or cut under its number, a paste with its ticket. */
    runInTurn: (ask: number | undefined, run: () => void, ticket?: PasteTicket) => { runningAsk.current = ask ?? null; inTurn.current = { ticket }; try { run(); } finally { runningAsk.current = null; inTurn.current = null; } },
    /** A copy or cut was asked for that cannot be done at all. */
    notTaken: () => { lost.current = { ask: runningAsk.current ?? askCopy(), sequence: readSequence() }; },
    /** Copies and cuts that waited will not run. */
    collectsLost: (asks: readonly number[]) => {
      const ask = Math.max(...asks);
      if (ask > recordAsk.current) lost.current = { ask, sequence: readSequence() };
    },
    /** What waited for a list was given up because its folder was left or could not be read. */
    waitGivenUp: (label: string) => {
      // A project switch clears the messages just after this one.
      late.current = true;
      setTimeout(() => { late.current = loading.current; });
      setError(() => t('목록이 준비되기 전에 폴더를 벗어났거나 목록을 읽지 못해 기다리던 작업({label})을 실행하지 않았습니다. 다시 시도하세요.', 'The folder was left before its list was ready, or could not be read, so what waited for it ({label}) was not run. Try again.', { label }));
    },
    /** These copies and cuts in `pane` wait for its list; until the returned function is called, a paste in another pane waits or is refused. */
    awaitItems, awaiting,
    submitted: (draft: FileActionDraft) => {
      if (['copy', 'move', 'recycle', 'delete'].includes(draft.kind)) setCopyRevision(value => value + 1);
      // A cut that could not be moved to the chosen folder was copied there instead.
      if (draft.kind === 'copy' && draft.transfer && draft.transfer.token === recordRef.current?.copyFallback?.token) dropRecord();
    },
    beginDrag: (selection: OperationSelection) => {
      if (pending.current) return null;
      const token = crypto.randomUUID();
      drag.current = { token, selection };
      return token;
    },
    canDrop: () => drag.current !== null && !pending.current,
    endDrag: () => { drag.current = null; },
    drop: (token: string, mode: TransferMode, root: string) => {
      const source = drag.current;
      drag.current = null;
      if (!source || token !== source.token) return;
      void dropTransfer(mode, source.selection, root);
    },
  };
}
export type FileTransfer = ReturnType<typeof useFileTransfer>;

