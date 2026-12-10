import { useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { t, useLanguage } from '../shared/i18n';
import { JobsIcon } from '../shared/icons';

/**
 * The one "Jobs" control of the top bar. Its panel holds the copy and delete
 * jobs and the file operation log, each with its own button and dialog. The
 * dot is drawn only while something runs or needs a decision.
 *
 * The two lists stay mounted while the panel is closed: they keep reading
 * their state and announcing it, and a dialog opened from one stays open.
 */
export function JobsButton({ attention, empty, children }: { readonly attention: boolean; readonly empty: boolean; readonly children: ReactNode }) {
  useLanguage();
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  useEffect(() => {
    if (!open) return;
    const outside = (event: PointerEvent) => { if (!root.current?.contains(event.target as Node)) setOpen(false); };
    document.addEventListener('pointerdown', outside, true);
    return () => document.removeEventListener('pointerdown', outside, true);
  }, [open]);
  return <div ref={root} className="jobs" onKeyDown={event => {
    event.stopPropagation();
    if (event.key !== 'Escape' || !open || root.current?.querySelector('dialog[open]')) return;
    event.preventDefault(); setOpen(false); button.current?.focus({ preventScroll: true });
  }}>
    <button ref={button} type="button" className="icon-button jobs-button" aria-label={t("작업", "Jobs")} aria-describedby={`${id}-state`} aria-expanded={open} aria-controls={`${id}-panel`}
      title={attention ? t("작업 · 진행 중이거나 확인이 필요합니다", "Jobs · Running or needs review") : t("작업", "Jobs")} onClick={() => setOpen(value => !value)}>
      <JobsIcon />{attention && <span className="attention-dot" aria-hidden="true" />}
    </button>
    <span id={`${id}-state`} className="sr-only">{attention ? t("진행 중이거나 확인이 필요한 작업이 있습니다.", "A job is running or needs review.") : ''}</span>
    <div id={`${id}-panel`} className="jobs-panel" data-open={open} role="group" aria-label={t("작업 목록", "Job lists")}>
      <h2>{t("작업", "Jobs")}</h2>
      {children}
      {empty && <p className="jobs-empty">{t("진행 중이거나 기록된 작업이 없습니다.", "No jobs are running or recorded.")}</p>}
    </div>
  </div>;
}
