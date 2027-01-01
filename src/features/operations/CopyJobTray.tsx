import { useOperationMessage } from './use-operation-message';
import { t, useLanguage } from '../../shared/i18n';
import { useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { cancelCopyJob, copyJobActive, jobFinishes, listCopyJobs, readCopyOutcomes, type CopyOutcomeFilter, type CopyOutcomePage } from './copy-job-client';
import { findUnclear, isUnclear, listServerJobs, readServerOutcomes, tellShown, unclearOf, type ServerJob, type ServerOutcomePage } from './server-job-client';
import { jobDetail, jobFailure, jobProgress, jobTexts, outcomeReason, outcomeTarget, runningText, type Job } from './job-text';
import { operationError } from './operation-client';
import { operationStatusText } from '../../shared/operations';
import { transferRate, type RateSample } from './transfer-rate';
import { COPY_JOBS_EVENT, PUSH_SAFETY_MS } from '../../shared/push-events';
import { cancelTransfer } from '../../shared/remote-files-ipc';
import { ownChanges, type OwnChangeSource } from './own-changes';

const RATE_WINDOW_MS = 2000;

/** The jobs of this PC, or those with servers. When a list cannot be read, the last one stays. */
type JobList = { readonly source: OwnChangeSource; readonly read: () => Promise<readonly Job[]>; readonly finishes: (jobs: readonly Job[]) => void; jobs: readonly Job[] };
type ResultPage = { readonly job: Job; readonly offset: number; readonly filter: CopyOutcomeFilter; readonly value: CopyOutcomePage | ServerOutcomePage };
/** Whether it has left something behind that nobody has looked at so far. */
const isUnseen = (job: Job): job is ServerJob => 'server' in job && job.unseen;

// Reads the job lists every 5 s, or every 500 ms while a job runs, and when `revision` changes.
// With `push` the service sends COPY_JOBS_EVENT on each change: the lists are read once per event,
// and every PUSH_SAFETY_MS in case one was missed.
/** What the top bar and the status bar show of the tray: whether it holds anything, whether something runs or needs a look, and the running job. */
export type JobsState = { readonly present: boolean; readonly attention: boolean; readonly running: { readonly text: string; readonly value: number; readonly max: number } | null };

export function CopyJobTray({ revision, servers = false, unclear = 0, refresh, push = false, onState }: { readonly revision: number; /** A folder on a server was shown, so there can be jobs with servers. */ readonly servers?: boolean; /** Raised when somebody wants to see which files on servers are not whole. */ readonly unclear?: number; /** Called with the jobs that just ended. */ readonly refresh: (ended: readonly Job[]) => void; readonly push?: boolean; readonly onState?: (state: JobsState) => void }) {
  useLanguage();
  const outcomeLabels = { skipped: t("건너뜀", "Skipped"), failed: t("실패", "Failed"), unknown: t("확인 필요", "Needs review") };
  const [jobs, setJobs] = useState<readonly Job[]>([]);
  const [expanded, setExpanded] = useState(false);
  const [error, setError] = useOperationMessage();
  const [pollError, setPollError] = useOperationMessage();
  // Raised when a cancel is asked for and when it is answered. A list that was asked for before is older than that.
  const actionRevision = useRef(0);
  /** `gone` when the results that somebody wants to see are not kept any more. */
  const [page, setPage] = useState<ResultPage | 'gone' | null>(null);
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);
  // Somebody wants to see the unclear results while others are read or a job is being cancelled: they come next.
  const isWanted = useRef(false);
  const firstUnclear = useRef<HTMLLIElement>(null);
  const dialog = useRef<HTMLDialogElement>(null);
  const samples = useRef(new Map<string, RateSample[]>());
  const refreshRef = useRef(refresh); refreshRef.current = refresh;
  // `refresh` (the app reads the changed panes at once) runs once a job reaches a finished state.
  const [lists] = useState<readonly JobList[]>(() => {
    const list = (source: OwnChangeSource, read: JobList['read']): JobList => ({ source, read, finishes: jobFinishes<Job>(ended => refreshRef.current(ended)), jobs: [] });
    return [list('job', listCopyJobs), list('transfer', listServerJobs)];
  });
  const withServers = useRef(servers); withServers.current = servers;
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
        const asked = withServers.current ? lists : lists.slice(0, 1);
        const replies = await Promise.allSettled(asked.map(list => list.read()));
        if (disposed) return;
        replies.forEach((reply, index) => {
          if (reply.status === 'rejected') return;
          const list = asked[index]!;
          list.jobs = reply.value;
          // First the finished jobs' folders stop being the app's own, then the app reads them at once.
          ownChanges.settle(list.source, list.jobs.map(job => ({ id: job.id, active: copyJobActive(job) })));
          list.finishes(list.jobs);
        });
        const next = lists.flatMap(list => list.jobs), now = Date.now();
        samples.current = new Map(next.map(job => [job.id, [...(samples.current.get(job.id) ?? []), { at: now, bytes: job.bytesCopied }].filter(sample => now - sample.at <= RATE_WINDOW_MS)]));
        if (version === actionRevision.current) setJobs(next);
        if (!pushing && next.some(copyJobActive)) delay = 500;
        const refused = replies.find(reply => reply.status === 'rejected');
        if (refused) throw refused.reason;
        setPollError(null);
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
  useEffect(() => { if (servers) read.current?.(); }, [servers]);
  const done = () => {
    pending.current = false; setBusy(false);
    if (isWanted.current) { isWanted.current = false; showUnclear(); }
  };
  const show = async (find: () => Promise<typeof page>) => {
    if (pending.current) return; pending.current = true; setBusy(true);
    try { const found = await find(); if (!isWanted.current) setPage(found); setError(null); }
    catch (error) { setError(() => t('결과 조회: {error}', 'Reading results: {error}', { error: operationError(error) })); }
    finally { done(); }
  };
  const readPage = async (job: Job, offset: number, filter: CopyOutcomeFilter): Promise<ResultPage> => ({ job, offset, filter, value: await ('server' in job ? readServerOutcomes : readCopyOutcomes)(job.id, offset, filter) });
  const load = (job: Job, offset: number, filter: CopyOutcomeFilter) => show(() => readPage(job, offset, filter));
  /** The results of a job from the first one on, or from the one that somebody has to look at. */
  const open = (job: Job) => show(async () => {
    const found = isUnseen(job) ? await unclearOf(job) : null;
    return found ? { ...found, filter: 'problems' } : readPage(job, 0, 'all');
  });
  const showUnclear = () => {
    if (pending.current) { isWanted.current = true; return; }
    void show(async () => { const found = await findUnclear(); return found ? { ...found, filter: 'problems' } : 'gone'; });
  };
  useEffect(() => {
    if (unclear === 0) return;
    setExpanded(true);
    // The list on the screen can be older than what the core has just asked about.
    read.current?.();
    showUnclear();
  }, [unclear]);
  // The core counts a job as seen once one of its unclear results is on the screen. Only then closing the app does not ask any more.
  const results = page === 'gone' ? null : page, unclearAt = results ? results.value.items.findIndex(isUnclear) : -1;
  const isFirstLook = expanded && results !== null && unclearAt >= 0 && isUnseen(jobs.find(({ id }) => id === results.job.id) ?? results.job);
  useEffect(() => {
    if (!isFirstLook || !results) return;
    firstUnclear.current?.scrollIntoView({ block: 'nearest' });
    void tellShown(results.job.id, results.offset, results.filter).then(() => read.current?.(), () => { /* It is still to be looked at. */ });
  }, [isFirstLook, results]);
  // Without any job the dialog goes away with this. It is closed before that, so that the focus returns to where it was.
  const close = () => { dialog.current?.close(); setExpanded(false); setPage(current => current === 'gone' ? null : current); };
  const cancel = async (job: Job) => {
    if (pending.current) return; pending.current = true; setBusy(true); actionRevision.current++;
    try {
      // The core does not answer what has become of a job with a server: the list that is read below tells.
      const next = 'server' in job ? (await cancelTransfer(job.id), job) : await cancelCopyJob(job.id);
      actionRevision.current++; setJobs(values => values.map(value => value.id === job.id ? next : value)); setError(null);
    }
    catch (error) { setError(() => t('취소 요청: {error} 상태를 확인한 뒤 다시 시도하세요.', 'Requesting cancellation: {error} Check the status before trying again.', { error: operationError(error) })); }
    finally { done(); }
    // A list that was left out meanwhile may have told of another job.
    read.current?.();
  };
  const present = jobs.length > 0 || Boolean(error) || Boolean(pollError);
  const active = jobs.find(copyJobActive), rate = active ? transferRate(samples.current.get(active.id) ?? []) : 0;
  const running = active ? { text: runningText(active, rate), ...jobProgress(active) } : null;
  const unseen = jobs.some(isUnseen), attention = running !== null || Boolean(error) || Boolean(pollError) || unseen;
  const report = useRef(onState); report.current = onState;
  useEffect(() => { report.current?.({ present, attention, running }); }, [present, attention, running?.text, running?.value, running?.max]);
  if (!present && !expanded) return null;
  return <section className="operation-tray" aria-label={t("복사·삭제 작업", "Copy and delete jobs")} onKeyDown={event => event.stopPropagation()}>
    <button onClick={() => setExpanded(true)}>{t("복사·삭제 작업 ", "Copy and delete jobs ")}{jobs.length}{t("개 · 진행 ", " · Active: ")}{jobs.filter(copyJobActive).length}{(error || pollError) && t(" · 확인 필요", " · Needs review")}{unseen && t(' · 덜 써진 파일이나 결과를 알 수 없는 항목 있음', ' · Some files are not whole or their results are not known')}</button>
    <dialog ref={dialog} className="operation-dialog operation-history" aria-label={t("작업 진행과 결과", "Job progress and results")} onCancel={event => { event.preventDefault(); close(); }}>
      <h2>{t("작업 진행과 결과", "Job progress and results")}</h2>
      <p>{t("취소해도 이미 복사한 항목은 유지됩니다. 실패·확인 필요 항목의 원본과 대상을 확인하세요. 자동 재시도나 덮어쓰기를 하지 않습니다.", "Cancelling keeps items already copied. Check the sources and destinations of failed or uncertain items. Nothing is retried or overwritten automatically.")} {t("삭제를 취소해도 이미 지운 항목은 되돌릴 수 없습니다.", "Cancelling a delete does not restore items already deleted.")}</p>
      {pollError && <p role="alert">{pollError?.()}</p>}
      {error && <p role="alert">{error?.()}</p>}
      {page === 'gone' && <p role="alert">{t('이전 작업의 결과는 더 이상 보관하지 않아 볼 수 없습니다. 서버의 폴더를 열어 덜 써진 파일이 있는지 확인하세요.', 'The results of an older job are no longer kept, so they cannot be shown. Open the folders on the server and check for files that are not whole.')}</p>}
      <ol>{jobs.slice().reverse().map(job => { const texts = jobTexts(job.kind), detail = jobDetail(job, samples.current.get(job.id) ?? []), failure = jobFailure(job); return <li key={job.id}>
        {texts.name && <span>{texts.name} · {'server' in job && `${job.server} · `}</span>}<strong>{job.status === 'failed' && job.counts.changed > 0 ? t("일부 완료 · 실패", "Partly completed · Failed") : operationStatusText[job.status]}</strong> {t(" 선택 항목 ", " Selected items: ")}{job.rootsCompleted}/{job.rootsTotal}
        <span>{job.kind === 'copy' ? t("처리 기록: 완료 ", "Results: Copied ") : t("처리 기록: 완료 ", "Results: Done ")}{job.counts.changed} {t(" · 건너뜀 ", " · Skipped ")}{job.counts.skipped} {t(" · 실패 ", " · Failed ")}{job.counts.failed} {t(" · 확인 필요 ", " · Needs review ")}{job.counts.unknown}</span>
        {detail && <span>{detail}</span>}
        {copyJobActive(job) && <progress aria-label={texts.progress} {...jobProgress(job)} />}
        {!job.journalSaved && <span>{t("결과 저장 여부 확인 필요", "Result storage needs review")}</span>}
        {failure && <span>{failure}</span>}
        {isUnseen(job) && <span>{t('덜 써진 파일이나 결과를 알 수 없는 항목이 있습니다. 결과를 확인하세요.', 'Some files are not whole or their results are not known. View the results.')}</span>}
        {copyJobActive(job) && <button disabled={busy || job.status === 'cancel_requested'} onClick={() => void cancel(job)}>{texts.cancel}</button>}
        <button disabled={busy} onClick={() => void open(job)}>{texts.results}</button>
      </li>; })}</ol>
      {results && <section aria-label={t("결과 페이지", "Result page")}>{'failure' in results.value && results.value.failure && <p role="alert">{results.job.kind === 'copy' ? t("복사 결과 기록이 불완전합니다. 확인 가능한 기록만 표시합니다. 원본과 대상 파일을 확인하세요. 자동으로 다시 복사하지 않습니다.", "The copy result log is incomplete. Only verified records are shown. Check the source and destination files. Copying will not restart automatically.") : t("기록이 끝나지 않았습니다. 원본 폴더에 남은 항목을 확인하세요. 삭제는 자동으로 다시 시작하지 않습니다.", "The record is incomplete. Check the source folder for items that remain. Deleting will not restart automatically.")}</p>}
        <button disabled={busy} aria-pressed={results.filter === 'all'} onClick={() => void load(results.job, 0, 'all')}>{t("전체 결과", "All results")}</button>
        <button disabled={busy} aria-pressed={results.filter === 'problems'} onClick={() => void load(results.job, 0, 'problems')}>{t("문제 항목만", "Problems only")}</button>
        <ol>{results.value.items.map((item, index) => { const reason = outcomeReason(item, results.job.kind), target = outcomeTarget(item, results.job.kind); return <li key={index} ref={index === unclearAt ? firstUnclear : undefined}>{item.status === 'changed' ? jobTexts(results.job.kind).changed : outcomeLabels[item.status]}: {item.source}{target !== null && <div>→ {target}</div>}{reason && <div>{reason}</div>}</li>; })}</ol>
        <button disabled={busy || results.offset === 0} onClick={() => void load(results.job, 0, results.filter)}>{t("처음 결과", "First results")}</button>
        <button disabled={busy || results.value.done} onClick={() => void load(results.job, results.value.nextOffset, results.filter)}>{!results.value.done && results.value.nextOffset === results.offset ? t("결과 새로 고침", "Refresh results") : t("다음 결과", "Next results")}</button>
      </section>}
      <button onClick={close}>{t("닫기", "Close")}</button>
    </dialog>
  </section>;
}
