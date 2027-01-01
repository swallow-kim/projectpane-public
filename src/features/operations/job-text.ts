import { serverFileFaultMessage } from '../../shared/fault';
import { locale, t } from '../../shared/i18n';
import { formatSize } from '../explorer/metadata';
import { copyJobActive, type CopyJob, type CopyOutcomePage } from './copy-job-client';
import { deleteErrorText } from './delete-error';
import { nativeResultReason } from './native-result';
import { operationError } from './operation-client';
import type { ServerJob, ServerOutcomePage } from './server-job-client';
import { formatRemaining, remainingSeconds, transferRate, type RateSample } from './transfer-rate';

/** A job of this PC, or one with a server. */
export type Job = CopyJob | ServerJob;
export type JobKind = Job['kind'];
export type JobOutcome = CopyOutcomePage['items'][number] | ServerOutcomePage['items'][number];

interface JobTexts {
  /** What the job is, in the list of jobs. A copy on this PC goes without. */
  readonly name: string | null;
  readonly running: string;
  /** Said of an item that is done. */
  readonly changed: string;
  readonly progress: string;
  readonly cancel: string;
  readonly results: string;
}

const texts: Readonly<Record<JobKind, () => JobTexts>> = {
  copy: () => ({ name: null, running: t('복사 중', 'Copying'), changed: t('복사 완료', 'Copied'), progress: t('복사 진행', 'Copy progress'), cancel: t('복사 취소', 'Cancel copy'), results: t('복사 결과 보기', 'View copy results') }),
  recycle: () => ({ ...texts.delete(), name: t('휴지통으로 이동', 'Move to Recycle Bin'), changed: t('휴지통으로 이동함', 'Moved to Recycle Bin') }),
  delete: () => ({ name: t('영구 삭제', 'Delete permanently'), running: t('삭제 중', 'Deleting'), changed: t('삭제함', 'Deleted'), progress: t('삭제 진행', 'Delete progress'), cancel: t('삭제 취소', 'Cancel delete'), results: t('삭제 결과 보기', 'View delete results') }),
  upload: () => ({ name: t('올리기', 'Upload'), running: t('올리는 중', 'Uploading'), changed: t('올림', 'Uploaded'), progress: t('올리기 진행', 'Upload progress'), cancel: t('올리기 취소', 'Cancel upload'), results: t('올리기 결과 보기', 'View upload results') }),
  download: () => ({ name: t('내려받기', 'Download'), running: t('내려받는 중', 'Downloading'), changed: t('내려받음', 'Downloaded'), progress: t('내려받기 진행', 'Download progress'), cancel: t('내려받기 취소', 'Cancel download'), results: t('내려받기 결과 보기', 'View download results') }),
  server_copy: () => ({ ...texts.copy(), name: t('복사', 'Copy') }),
  server_move: () => ({ name: t('이동', 'Move'), running: t('이동 중', 'Moving'), changed: t('이동함', 'Moved'), progress: t('이동 진행', 'Move progress'), cancel: t('이동 취소', 'Cancel move'), results: t('이동 결과 보기', 'View move results') }),
  server_delete: () => texts.delete(),
  server_mode: () => ({ name: t('권한 바꾸기', 'Change permissions'), running: t('권한 바꾸는 중', 'Changing permissions'), changed: t('권한 바꿈', 'Permissions changed'), progress: t('권한 바꾸기 진행', 'Progress of changing permissions'), cancel: t('권한 바꾸기 취소', 'Cancel changing permissions'), results: t('권한 바꾸기 결과 보기', 'View results of changing permissions') }),
};
export const jobTexts = (kind: JobKind): JobTexts => texts[kind]();

const number = (value: number) => value.toLocaleString(locale());

/** Why a job with a server does not get on just now. */
const waitingText = (job: Job) => 'server' in job && job.waits && copyJobActive(job) ? t('같은 서버에 쓰는 앞 작업을 기다리는 중', 'Waiting for another job that writes to the same server') : null;

/** For the status bar. `rate` is in bytes per second, and only shown for a server. */
export function runningText(job: Job, rate: number): string {
  const chosen = t('선택 항목 {total}개 중 {done}개', '{done} of {total} selected items', { done: number(job.rootsCompleted), total: number(job.rootsTotal) });
  const { running } = jobTexts(job.kind);
  if (!('server' in job)) return [running, chosen].join(' · ');
  const pace = waitingText(job) ?? (rate > 0 ? `${formatSize(Math.round(rate))}/s` : null);
  return [running, job.server, chosen, ...pace ? [pace] : []].join(' · ');
}

const copiesData = (job: Job) => job.kind === 'copy' || job.kind === 'upload' || job.kind === 'download' || job.kind === 'server_copy';

export function jobProgress(job: Job): { readonly value: number; readonly max: number } {
  return copiesData(job) && job.scanComplete ? { value: Math.min(job.bytesCopied, job.bytesFound), max: Math.max(1, job.bytesFound) } : { value: job.rootsCompleted, max: Math.max(1, job.rootsTotal) };
}

/** What there is to say about a job beside the numbers of chosen items. */
export function jobDetail(job: Job, samples: readonly RateSample[]): string | null {
  const waiting = waitingText(job);
  // How fast it was says nothing while it waits.
  return waiting ? [amountText(job, []), waiting].filter(Boolean).join(' · ') : amountText(job, samples);
}

/** How much it has copied, removed or changed. */
function amountText(job: Job, samples: readonly RateSample[]): string | null {
  if (copiesData(job)) return copyJobActive(job) ? byteProgressText(job, samples) : null;
  // After an interruption the stored count is not reliable; the results list stays the evidence.
  if (job.status === 'interrupted_unknown') return null;
  switch (job.kind) {
    case 'recycle': return t('휴지통으로 보낸 항목 {count}개', 'Sent to the Recycle Bin: {count}', { count: number(job.counts.changed) });
    case 'delete':
    case 'server_delete': return t('지운 항목 {count}개', 'Items removed: {count}', { count: number(job.entriesRemoved) });
    case 'server_mode': return job.entriesRemoved === 0 && job.counts.unknown === 0 && !copyJobActive(job) ? t('바꾼 권한이 없습니다', 'No permissions were changed')
      : t('권한을 바꾼 항목 {count}개', 'Items with new permissions: {count}', { count: number(job.entriesRemoved) });
    default: return null;
  }
}

function byteProgressText(job: Job, samples: readonly RateSample[]): string {
  const rate = transferRate(samples);
  // What a job with a server had to begin again counts twice.
  const copied = 'server' in job && job.scanComplete ? Math.min(job.bytesCopied, job.bytesFound) : job.bytesCopied;
  const parts = [t('복사한 크기 {copied}', 'Copied {copied}', { copied: formatSize(copied) }) + (job.scanComplete ? t(' / 전체 {total}', ' of {total}', { total: formatSize(job.bytesFound) }) : '')];
  if (rate > 0) parts.push(t('속도 {rate}/s', 'Rate {rate}/s', { rate: formatSize(Math.round(rate)) }));
  const remaining = job.scanComplete ? remainingSeconds(job.bytesFound, job.bytesCopied, rate) : null;
  if (remaining !== null) parts.push(formatRemaining(remaining));
  return parts.join(' · ');
}

/** Why a job ended early, in the terms of what it does. That it was cancelled is already said by its status. */
export function jobFailure(job: Job): string | null {
  if (!job.failure || job.failure.code === 'cancelled') return null;
  if ('server' in job) return serverFileFaultMessage(job.failure.code);
  return job.kind === 'copy' ? operationError(job.failure) : deleteErrorText(job.failure);
}

/** Where an item has come to. The core tells the place of a deleted one as well, which is where it was. */
export const outcomeTarget = (item: JobOutcome, kind: JobKind): string | null => kind === 'recycle' || kind === 'delete' ? null : item.destination;

/** Why an item is not done, or what else there is to say about it. */
export function outcomeReason(item: JobOutcome, kind: JobKind): string | null {
  if ('reason' in item) {
    // Nothing was copied there, so it is only about the permissions.
    if (kind === 'server_mode' && item.reason === 'not_all_kept') return t('권한은 바꿨지만 서버가 setuid나 setgid 같은 특별한 권한은 그대로 두지 않았습니다.', 'The permissions were changed, but the server has not kept special ones such as setuid or setgid.');
    return item.reason && serverFileFaultMessage(item.reason);
  }
  if (item.status === 'changed') return null;
  if (item.status === 'skipped' && kind === 'copy') return t('기존 항목을 보존하고 건너뛰었습니다.', 'Skipped; the existing item was preserved.');
  return nativeResultReason(item.hresult, kind === 'recycle' || kind === 'delete' ? kind : 'copy');
}
