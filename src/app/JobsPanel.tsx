import { useEffect, useRef, type ReactNode } from 'react';
import { t, useLanguage } from '../shared/i18n';

/**
 * The job lists, below the More button (`button`) whose menu opens them: the
 * copy and delete jobs and the file operation log, each with its own button
 * and dialog.
 *
 * The two lists stay mounted while the panel is closed: they keep reading
 * their state and announcing it, and a dialog opened from one stays open.
 */
export function JobsPanel({ open, close, empty, button, children }: {
  readonly open: boolean; readonly close: () => void; readonly empty: boolean;
  /** The control the panel hangs from; focus returns to it on Escape. */
  readonly button: ReactNode; readonly children: ReactNode;
}) {
  useLanguage();
  const root = useRef<HTMLDivElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    panel.current?.focus({ preventScroll: true });
    const outside = (event: PointerEvent) => { if (!panel.current?.contains(event.target as Node)) close(); };
    document.addEventListener('pointerdown', outside, true);
    return () => document.removeEventListener('pointerdown', outside, true);
  }, [open, close]);
  return <div ref={root} className="jobs">
    {button}
    <div ref={panel} className="jobs-panel" data-open={open} tabIndex={-1} role="group" aria-label={t("작업 목록", "Job lists")} onKeyDown={event => {
      event.stopPropagation();
      if (event.key !== 'Escape' || !open || panel.current?.querySelector('dialog[open]')) return;
      event.preventDefault(); close(); root.current?.querySelector('button')?.focus({ preventScroll: true });
    }}>
      <h2>{t("작업 기록", "Jobs")}</h2>
      {children}
      {empty && <p className="jobs-empty">{t("진행 중이거나 기록된 작업이 없습니다.", "No jobs are running or recorded.")}</p>}
    </div>
  </div>;
}
