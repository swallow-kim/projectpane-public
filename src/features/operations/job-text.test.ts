import { afterEach, describe, expect, it } from 'vitest';
import { setLanguage, type Language } from '../../shared/i18n';
import { copyJobSchema, type CopyJob } from './copy-job-client';
import { jobDetail, jobFailure, jobProgress, jobTexts, outcomeReason, runningText, type Job } from './job-text';
import { serverJobKinds, type ServerJob } from './server-job-client';

afterEach(() => setLanguage('ko'));

const copy = (more: Partial<CopyJob> = {}): CopyJob => ({ ...copyJobSchema.parse({ id: 'copy-1', projectId: null, status: 'running', counts: { changed: 0, skipped: 0, failed: 0, unknown: 0 },
  rootsTotal: 8, rootsCompleted: 3, outcomeCount: 0, journalSaved: true, bytesCopied: 1024, bytesFound: 4096, scanComplete: true }), ...more });
const onServer = (kind: ServerJob['kind'], more: Partial<ServerJob> = {}): ServerJob => ({ ...copy(), ...more, failure: more.failure, kind, server: 'test-server' });
const all: readonly Job[] = [copy(), copy({ kind: 'recycle' }), copy({ kind: 'delete' }), ...serverJobKinds.map(kind => onServer(kind))];
const inLanguage = (language: Language) => language === 'ko' ? /[가-힣]/ : /^[^가-힣]+$/;

describe('what a job is called', () => {
  it.each(['ko', 'en'] as const)('has texts of its own for every kind (%s)', language => {
    setLanguage(language);
    for (const job of all) {
      const { name, ...others } = jobTexts(job.kind);
      if (job.kind === 'copy') expect(name).toBeNull(); else expect(name).toMatch(inLanguage(language));
      for (const text of Object.values(others)) expect(text).toMatch(inLanguage(language));
    }
  });

  it('says in the status bar what is going on, with which server and how fast', () => {
    expect(runningText(copy(), 0)).toBe('복사 중 · 선택 항목 8개 중 3개');
    expect(runningText(copy({ kind: 'recycle' }), 0)).toBe('삭제 중 · 선택 항목 8개 중 3개');
    expect(runningText(onServer('upload'), 3.4 * 1024 * 1024)).toBe('올리는 중 · test-server · 선택 항목 8개 중 3개 · 3.4 MiB/s');
    expect(runningText(onServer('download'), 0)).toBe('내려받는 중 · test-server · 선택 항목 8개 중 3개');
    expect(runningText(onServer('server_mode'), 0)).toBe('권한 바꾸는 중 · test-server · 선택 항목 8개 중 3개');
    setLanguage('en');
    expect(runningText(copy(), 0)).toBe('Copying · 3 of 8 selected items');
    expect(runningText(onServer('upload'), 2048)).toBe('Uploading · test-server · 3 of 8 selected items · 2 KiB/s');
    // A copy on this PC says how fast it is in the list of jobs.
    expect(runningText(copy(), 2048)).toBe('Copying · 3 of 8 selected items');
  });
});

describe('how far a job is', () => {
  it('counts bytes where there is something to copy, and else the chosen items', () => {
    for (const job of [copy(), onServer('upload'), onServer('download'), onServer('server_copy')]) expect(jobProgress(job)).toEqual({ value: 1024, max: 4096 });
    for (const kind of ['server_move', 'server_delete', 'server_mode'] as const) expect(jobProgress(onServer(kind))).toEqual({ value: 3, max: 8 });
    expect(jobProgress(copy({ scanComplete: false }))).toEqual({ value: 3, max: 8 });
    expect(jobProgress(onServer('upload', { bytesFound: 0, bytesCopied: 0 }))).toEqual({ value: 0, max: 1 });
  });

  it('tells sizes while it copies, and how much was removed or changed', () => {
    const samples = [{ at: 0, bytes: 0 }, { at: 1000, bytes: 1024 }];
    for (const job of [copy(), onServer('download')]) expect(jobDetail(job, samples)).toBe('복사한 크기 1 KiB / 전체 4 KiB · 속도 1 KiB/s · 남은 시간 약 3초');
    expect(jobDetail(onServer('upload', { status: 'succeeded' }), samples)).toBeNull();
    expect(jobDetail(onServer('server_move'), samples)).toBeNull();
    expect(jobDetail(onServer('server_delete', { entriesRemoved: 1200 }), [])).toBe('지운 항목 1,200개');
    expect(jobDetail(onServer('server_mode', { entriesRemoved: 7 }), [])).toBe('권한을 바꾼 항목 7개');
    expect(jobDetail(copy({ kind: 'recycle', counts: { changed: 2, skipped: 0, failed: 0, unknown: 0 } }), [])).toBe('휴지통으로 보낸 항목 2개');
    expect(jobDetail(copy({ kind: 'delete', status: 'interrupted_unknown', entriesRemoved: 7 }), [])).toBeNull();
  });
});

describe('why something was not done', () => {
  it('speaks of the server only for a job with one', () => {
    expect(jobFailure(copy())).toBeNull();
    expect(jobFailure(copy({ status: 'cancelled', failure: { code: 'cancelled' } }))).toBeNull();
    expect(jobFailure(copy({ status: 'failed', failure: { code: 'destination_exists' } }))).toContain('다른 이름으로 복사');
    expect(jobFailure(onServer('download', { status: 'failed', failure: { code: 'remote_disconnected' } }))).toBe('서버와 연결이 끊어졌습니다.');
    expect(jobFailure(onServer('server_delete', { status: 'failed', failure: { code: 'access_denied' } }))).toContain('파일과 폴더의 권한을 확인하세요');
  });

  it('tells the reason for each item, and nothing for those that are done as they were meant', () => {
    const place = { source: 'a', destination: 'b' };
    expect(outcomeReason({ ...place, status: 'changed', hresult: 0 }, 'copy')).toBeNull();
    expect(outcomeReason({ ...place, status: 'skipped', hresult: 0 }, 'copy')).toBe('기존 항목을 보존하고 건너뛰었습니다.');
    expect(outcomeReason({ ...place, status: 'failed', hresult: 0x80070005 | 0 }, 'delete')).toContain('권한');
    expect(outcomeReason({ ...place, status: 'changed', reason: null }, 'upload')).toBeNull();
    expect(outcomeReason({ ...place, status: 'changed', reason: 'source_grew' }, 'upload')).toContain('복사하는 동안 원본이 커졌습니다');
    expect(outcomeReason({ ...place, status: 'changed', reason: 'not_all_kept' }, 'server_copy')).toContain('권한이나 수정 시각을 그대로 옮기지 못했습니다');
    expect(outcomeReason({ ...place, status: 'unknown', reason: 'remote_disconnected' }, 'upload')).toBe('서버와 연결이 끊어졌습니다.');
    expect(outcomeReason({ ...place, status: 'skipped', reason: 'link_skipped' }, 'upload')).toContain('링크라서 복사하지 않았습니다');
    expect(outcomeReason({ ...place, status: 'failed', reason: 'access_denied' }, 'download')).toContain('파일과 폴더의 권한을 확인하세요');
  });
});
