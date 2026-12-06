import { t } from '../../shared/i18n';

export type RateSample = { readonly at: number; readonly bytes: number };

const WINDOW_MS = 2000;

/** Bytes per second over the samples within 2 s of the newest one. */
export function transferRate(samples: readonly RateSample[]): number {
  if (samples.length < 2) return 0;
  const newest = samples[samples.length - 1];
  const recent = samples.filter(sample => newest.at - sample.at <= WINDOW_MS);
  if (recent.length < 2) return 0;
  const oldest = recent[0];
  const seconds = (newest.at - oldest.at) / 1000;
  if (seconds <= 0) return 0;
  return Math.max(0, (newest.bytes - oldest.bytes) / seconds);
}

export function remainingSeconds(total: number, done: number, rate: number): number | null {
  if (!(rate > 0)) return null;
  return Math.max(0, total - done) / rate;
}

export function formatRemaining(seconds: number): string {
  const whole = Math.ceil(seconds);
  if (whole >= 60) {
    const minutes = Math.ceil(whole / 60);
    return t('남은 시간 약 {minutes}분', 'About {minutes} min left', { minutes });
  }
  return t('남은 시간 약 {seconds}초', 'About {seconds} s left', { seconds: whole });
}
