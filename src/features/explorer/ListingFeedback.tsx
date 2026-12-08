import { useEffect, useState } from 'react';
import { t, useLanguage } from '../../shared/i18n';
import { faultMessage, isRetryable } from '../../shared/fault';
import { LOADING_NOTICE_DELAY_MS, type ListingState } from './listing';

export function listingStatus(state: ListingState): string {
  if (state.refreshing) return t("새로 고치는 중…", "Refreshing…");
  if (state.viewPending) return t("정렬·필터 적용 중…", "Applying sort and filter…");
  switch (state.status) {
    case 'idle': return t("폴더 경로를 입력하세요", "Enter a folder path");
    case 'loading': return state.total > 0 ? t("읽는 중… · 일부 목록 표시", "Reading… · Showing partial results") : t("읽는 중…", "Reading…");
    case 'complete': return state.total === 0 ? t("빈 폴더", "Empty folder") : t("조회 완료", "Loaded");
    case 'capped': return t("목록 상한 도달 · 일부만 표시", "Listing limit reached · Showing partial results");
    case 'error': return faultMessage(state.error);
  }
}

export function ListingFeedback({ state, retry }: {
  readonly state: ListingState;
  readonly retry: () => void;
}) {
  useLanguage();
  // Reading and applying a view are drawn over the list, and only once they
  // last long enough to notice, so a quick load neither flashes nor moves rows.
  const busy = !state.refreshing && (state.status === 'loading' || state.viewPending === true);
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    setSlow(false);
    if (!busy) return;
    const timer = setTimeout(() => setSlow(true), LOADING_NOTICE_DELAY_MS);
    return () => clearTimeout(timer);
  }, [busy]);
  if (state.refreshing) return null;
  if (busy) return slow ? <div className="listing-feedback listing-busy"><span>{listingStatus(state)}</span></div> : null;
  if (state.status === 'complete' && state.total > 0) return null;
  return <div className="listing-feedback" role={state.status === 'error' ? 'alert' : undefined}>
    <span>{listingStatus(state)}</span>
    {state.status === 'error' && isRetryable(state.error) &&
      <button type="button" onClick={retry}>{t("다시 시도", "Retry")}</button>}
  </div>;
}
