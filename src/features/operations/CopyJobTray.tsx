import { useOperationMessage } from './use-operation-message';
import { locale, t, useLanguage } from '../../shared/i18n';
import { useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { cancelCopyJob, copyJobActive, jobFinishes, listCopyJobs, readCopyOutcomes, type CopyJob, type CopyOutcomeFilter, type CopyOutcomePage } from './copy-job-client';
import { operationError } from './operation-client';
import { deleteErrorText } from './delete-error';
import { nativeResultReason } from './native-result';
import { operationStatusText } from '../../shared/operations';
import { formatSize } from '../explorer/metadata';
import { formatRemaining, remainingSeconds, transferRate, type RateSample } from './transfer-rate';
import { COPY_JOBS_EVENT, PUSH_SAFETY_MS } from '../../shared/push-events';
import { ownChanges } from './own-changes';

const RATE_WINDOW_MS = 2000;

/** A job's whole-job fault in its own kind's terms; a cancel is already said by the status. */
function jobFailureText(job: CopyJob): string | null {
  if (!job.failure || job.failure.code === 'cancelled') return null;
  return job.kind === 'copy' ? operationError(job.failure) : deleteErrorText(job.failure);
}

function byteProgressText(job: CopyJob, samples: readonly RateSample[]): string {
  const rate = transferRate(samples);
  const parts = [t('복사한 크기 {copied}', 'Copied {copied}', { copied: formatSize(job.bytesCopied) }) + (job.scanComplete ? t(' / 전체 {total}', ' of {total}', { total: formatSize(job.bytesFound) }) : '')];
  if (rate > 0) parts.push(t('속도 {rate}/s', 'Rate {rate}/s', { rate: formatSize(Math.round(rate)) }));
  const remaining = job.scanComplete ? remainingSeconds(job.bytesFound, job.bytesCopied, rate) : null;
  if (remaining !== null) parts.push(formatRemaining(remaining));
  return parts.join(' · ');
}


// Reads the job list every 5 s, or every 500 ms while a job runs, and when `revision` changes.
// With `push` the service sends COPY_JOBS_EVENT on each change: the list is read once per event,
// and every PUSH_SAFETY_MS in case one was missed.
/** What the top bar and the status bar show of the tray: whether it holds anything, whether something runs or needs a look, and the running job. */
export type JobsState = { readonly present: boolean; readonly attention: boolean; readonly running: { readonly text: string; readonly value: number; readonly max: number } | null };

function runningJob(jobs: readonly CopyJob[]): JobsState['running'] {
  const job = jobs.find(copyJobActive);
  if (!job) return null;
  const values = { done: job.rootsCompleted.toLocaleString(locale()), total: job.rootsTotal.toLocaleString(locale()) };
  const text = job.kind === 'copy' ? t('복사 중 · 선택 항목 {total}개 중 {done}개', 'Copying · {done} of {total} selected items', values)
    : t('삭제 중 · 선택 항목 {total}개 중 {done}개', 'Deleting · {done} of {total} selected items', values);
  return job.kind === 'copy' && job.scanComplete ? { text, value: Math.min(job.bytesCopied, job.bytesFound), max: Math.max(1, job.bytesFound) }
    : { text, value: job.rootsCompleted, max: Math.max(1, job.rootsTotal) };
}

export function CopyJobTray({ revision, refresh, push = false, onState }: { readonly revision: number; /** Called with the jobs that just ended. */ readonly refresh: (ended: readonly CopyJob[]) => void; readonly push?: boolean; readonly onState?: (state: JobsState) => void }) {
  useLanguage();
  const outcomeLabels = { changed: t("복사 완료", "Copied"), skipped: t("건너뜀", "Skipped"), failed: t("실패", "Failed"), unknown: t("확인 필요", "Needs review") };
  const changedLabels = { copy: outcomeLabels.changed, recycle: t("휴지통으로 이동함", "Moved to Recycle Bin"), delete: t("삭제함", "Deleted") };
  const kindLabels = { recycle: t("휴지통으로 이동", "Move to Recycle Bin"), delete: t("영구 삭제", "Delete permanently") };
  const [jobs, setJobs] = useState<CopyJob[]>([]);
  const [expanded, setExpanded] = useState(false);
  const [error, setError] = useOperationMessage();
  const [pollError, setPollError] = useOperationMessage();
  const actionRevision = useRef(0);
  const [page, setPage] = useState<{ id: string; kind: CopyJob['kind']; offset: number; filter: CopyOutcomeFilter; value: CopyOutcomePage } | null>(null);
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);
  const dialog = useRef<HTMLDialogElement>(null);
  const samples = useRef(new Map<string, RateSample[]>());
  const refreshRef = useRef(refresh); refreshRef.current = refresh;
  // `refresh` (the app reads the changed panes at once) runs once a job reaches a finished state.
  const [finishes] = useState(() => jobFinishes(ended => refreshRef.current(ended)));
  const read = useRef<(() => void) | null>(null);
  const readRevision = useRef(revision);
  useEffect(() => { if (expanded) dialog.current?.showModal(); else dialog.current?.close(); }, [expanded]);
  useEffect(() => {
    let disposed = false; let timer: ReturnType<typeof setTimeout> | undefined; let running = false; let again = false;
    let unlisten: (() => void) | undefined;
    // Without a listener the list is polled as without `push`.
    let pushing = push;
    const poll = async () => {
      if (running) { again = true; return; }
      running = true; clearTimeout(timer);
      let delay = pushing ? PUSH_SAFETY_MS : 5000;
      try {
        const version = actionRevision.current;
        const next = await listCopyJobs();
        if (disposed) return;
        // First the finished jobs' folders stop being the app's own, then the app reads them at once.
        ownChanges.settle('job', next.map(job => ({ id: job.id, active: copyJobActive(job) })));
        finishes(next);
        const now = Date.now();
        const kept = new Map<string, RateSample[]>();
        for (const job of next) kept.set(job.id, [...(samples.current.get(job.id) ?? []), { at: now, bytes: job.bytesCopied }].filter(sample => now - sample.at <= RATE_WINDOW_MS));
        samples.current = kept;
        if (version === actionRevision.current && !pending.current) setJobs(next);
        setPollError(null);
        if (!pushing && next.some(copyJobActive)) delay = 500;
      } catch (error) { if (!disposed) setPollError(() => t('복사·삭제 작업 상태 조회: {error}', 'Reading copy and delete job status: {error}', { error: operationError(error) })); } finally { running = false; }
      if (disposed) return;
      if (again) { again = false; void poll(); return; }
      timer = setTimeout(() => void poll(), delay);
    };
    read.current = () => { void poll(); };
    // The first read follows the listener, so no change falls between them.
    if (push) void listen(COPY_JOBS_EVENT, () => { if (!disposed) void poll(); }).then(stop => {
      if (disposed) { stop(); return; }
      unlisten = stop; void poll();
    }, () => { pushing = false; if (!disposed) void poll(); });
    else void poll();
    return () => { disposed = true; clearTimeout(timer); read.current = null; unlisten?.(); };
  }, [push]);
  useEffect(() => {
    if (readRevision.current === revision) return;
    readRevision.current = revision; read.current?.();
  }, [revision]);
  const load = async (id: string, kind: CopyJob['kind'], offset: number, filter: CopyOutcomeFilter) => {
    if (pending.current) return; pending.current = true; setBusy(true);
    try { const value = await readCopyOutcomes(id, offset, filter); setPage({ id, kind, offset, filter, value }); setError(null); }
    catch (error) { setError(() => t('결과 조회: {error}', 'Reading results: {error}', { error: operationError(error) })); }
    finally { pending.current = false; setBusy(false); }
  };
  const cancel = async (id: string) => {
    if (pending.current) return; pending.current = true; setBusy(true); actionRevision.current++;
    try { const next = await cancelCopyJob(id); actionRevision.current++; setJobs(values => values.map(job => job.id === id ? next : job)); setError(null); }
    catch (error) { setError(() => t('취소 요청: {error} 상태를 확인한 뒤 다시 시도하세요.', 'Requesting cancellation: {error} Check the status before trying again.', { error: operationError(error) })); }
    finally { pending.current = false; setBusy(false); }
  };
  const present = jobs.length > 0 || Boolean(error) || Boolean(pollError);
  const running = runningJob(jobs);
  const attention = running !== null || Boolean(error) || Boolean(pollError);
  const report = useRef(onState); report.current = onState;
  useEffect(() => { report.current?.({ present, attention, running }); }, [present, attention, running?.text, running?.value, running?.max]);
  if (!present) return null;
  const number = (value: number) => new Intl.NumberFormat(locale()).format(value);
  return <section className="operation-tray" aria-label={t("복사·삭제 작업", "Copy and delete jobs")} onKeyDown={event => event.stopPropagation()}>
    <button onClick={() => setExpanded(true)}>{t("복사·삭제 작업 ", "Copy and delete jobs ")}{jobs.length}{t("개 · 진행 ", " · Active: ")}{jobs.filter(copyJobActive).length}{(error || pollError) && t(" · 확인 필요", " · Needs review")}</button>
    <dialog ref={dialog} className="operation-dialog operation-history" aria-label={t("작업 진행과 결과", "Job progress and results")} onCancel={event => { event.preventDefault(); setExpanded(false); }}>
      <h2>{t("작업 진행과 결과", "Job progress and results")}</h2>
      <p>{t("취소해도 이미 복사한 항목은 유지됩니다. 실패·확인 필요 항목의 원본과 대상을 확인하세요. 자동 재시도나 덮어쓰기를 하지 않습니다.", "Cancelling keeps items already copied. Check the sources and destinations of failed or uncertain items. Nothing is retried or overwritten automatically.")} {t("삭제를 취소해도 이미 지운 항목은 되돌릴 수 없습니다.", "Cancelling a delete does not restore items already deleted.")}</p>
      {pollError && <p role="alert">{pollError?.()}</p>}
      {error && <p role="alert">{error?.()}</p>}
      <ol>{jobs.slice().reverse().map(job => <li key={job.id}>
        {job.kind !== 'copy' && <span>{kindLabels[job.kind]} · </span>}<strong>{job.status === 'failed' && job.counts.changed > 0 ? t("일부 완료 · 실패", "Partly completed · Failed") : operationStatusText[job.status]}</strong> {t(" 선택 항목 ", " Selected items: ")}{job.rootsCompleted}/{job.rootsTotal}
        <span>{job.kind === 'copy' ? t("처리 기록: 완료 ", "Results: Copied ") : t("처리 기록: 완료 ", "Results: Done ")}{job.counts.changed} {t(" · 건너뜀 ", " · Skipped ")}{job.counts.skipped} {t(" · 실패 ", " · Failed ")}{job.counts.failed} {t(" · 확인 필요 ", " · Needs review ")}{job.counts.unknown}</span>
        {job.kind === 'copy' ? copyJobActive(job) && <span>{byteProgressText(job, samples.current.get(job.id) ?? [])}</span>
          // After an interruption the stored count is not reliable; the results list stays the evidence.
          : job.status !== 'interrupted_unknown' && <span>{job.kind === 'recycle'
            ? t("휴지통으로 보낸 항목 {count}개", "Sent to the Recycle Bin: {count}", { count: number(job.counts.changed) })
            : t("지운 항목 {count}개", "Items removed: {count}", { count: number(job.entriesRemoved) })}</span>}
        {copyJobActive(job) && (job.kind !== 'copy'
          ? <progress aria-label={t("삭제 진행", "Delete progress")} value={job.rootsCompleted} max={Math.max(1, job.rootsTotal)} />
          : <progress aria-label={t("복사 진행", "Copy progress")} value={job.scanComplete ? Math.min(job.bytesCopied, job.bytesFound) : job.rootsCompleted} max={job.scanComplete ? Math.max(1, job.bytesFound) : Math.max(1, job.rootsTotal)} />)}
        {!job.journalSaved && <span>{t("결과 저장 여부 확인 필요", "Result storage needs review")}</span>}
        {jobFailureText(job) && <span>{jobFailureText(job)}</span>}
        {copyJobActive(job) && <button disabled={busy || job.status === 'cancel_requested'} onClick={() => void cancel(job.id)}>{job.kind === 'copy' ? t("복사 취소", "Cancel copy") : t("삭제 취소", "Cancel delete")}</button>}
        <button disabled={busy} onClick={() => void load(job.id, job.kind, 0, 'all')}>{job.kind === 'copy' ? t("복사 결과 보기", "View copy results") : t("삭제 결과 보기", "View delete results")}</button>
      </li>)}</ol>
      {page && <section aria-label={t("결과 페이지", "Result page")}>{page.value.failure && <p role="alert">{page.kind === 'copy' ? t("복사 결과 기록이 불완전합니다. 확인 가능한 기록만 표시합니다. 원본과 대상 파일을 확인하세요. 자동으로 다시 복사하지 않습니다.", "The copy result log is incomplete. Only verified records are shown. Check the source and destination files. Copying will not restart automatically.") : t("기록이 끝나지 않았습니다. 원본 폴더에 남은 항목을 확인하세요. 삭제는 자동으로 다시 시작하지 않습니다.", "The record is incomplete. Check the source folder for items that remain. Deleting will not restart automatically.")}</p>}
        <button disabled={busy} aria-pressed={page.filter === 'all'} onClick={() => void load(page.id, page.kind, 0, 'all')}>{t("전체 결과", "All results")}</button>
        <button disabled={busy} aria-pressed={page.filter === 'problems'} onClick={() => void load(page.id, page.kind, 0, 'problems')}>{t("문제 항목만", "Problems only")}</button>
        <ol>{page.value.items.map((item, index) => <li key={index}>{item.status === 'changed' ? changedLabels[page.kind] : outcomeLabels[item.status]}: {item.source}{page.kind === 'copy' && <div>→ {item.destination}</div>}{item.status === 'skipped' && page.kind === 'copy' ? <div>{t("기존 항목을 보존하고 건너뛰었습니다.", "Skipped; the existing item was preserved.")}</div> : item.status !== 'changed' && <div>{nativeResultReason(item.hresult, page.kind)}</div>}</li>)}</ol>
        <button disabled={busy || page.offset === 0} onClick={() => void load(page.id, page.kind, 0, page.filter)}>{t("처음 결과", "First results")}</button>
        <button disabled={busy || page.value.done} onClick={() => void load(page.id, page.kind, page.value.nextOffset, page.filter)}>{!page.value.done && page.value.nextOffset === page.offset ? t("결과 새로 고침", "Refresh results") : t("다음 결과", "Next results")}</button>
      </section>}
      <button onClick={() => setExpanded(false)}>{t("닫기", "Close")}</button>
    </dialog>
  </section>;
}
