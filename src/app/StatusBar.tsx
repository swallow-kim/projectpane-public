import { useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { t, useLanguage } from '../shared/i18n';
import { CloseIcon } from '../shared/icons';

/** One message of the status bar. Its text and role are what a screen reader hears when it appears. */
export type StatusNotice = {
  readonly id: string;
  readonly text: string;
  readonly role?: 'alert' | 'status';
  readonly action?: { readonly label: string; readonly run: () => void; readonly disabled?: boolean };
  /** Stays until its cause ends, as "loading" does; other notices can be dismissed. */
  readonly sticky?: boolean;
};

/**
 * The bottom row of the window. Left: notices and the file-transfer status;
 * right: the save state and the app version. Notices never take a row of
 * their own, so the panes do not move when one appears: each is drawn on one
 * line, and the notices button opens them in full with their dismiss buttons.
 */
export function StatusBar({ notices, children, running, saveStatus, version }: {
  readonly notices: readonly StatusNotice[];
  /** The file-transfer status and its controls. */
  readonly children?: ReactNode;
  /** The running copy or delete job, when there is one. */
  readonly running?: { readonly text: string; readonly value: number; readonly max: number } | null;
  readonly saveStatus?: { readonly text: string; readonly title?: string } | null;
  readonly version?: string | null;
}) {
  useLanguage();
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const [dismissed, setDismissed] = useState<ReadonlySet<string>>(new Set());
  const key = (notice: StatusNotice) => `${notice.id}\n${notice.text}`;
  const current = notices.map(key).join('\n\n');
  // A notice that went away is shown again the next time its cause returns.
  useEffect(() => {
    setDismissed(value => { const kept = new Set([...value].filter(item => notices.some(notice => key(notice) === item))); return kept.size === value.size ? value : kept; });
  }, [current]);
  const shown = notices.filter(notice => !dismissed.has(key(notice)));
  const empty = shown.length === 0;
  useEffect(() => { if (empty) setOpen(false); }, [empty]);
  useEffect(() => {
    if (!open) return;
    const outside = (event: PointerEvent) => { if (!root.current?.contains(event.target as Node)) setOpen(false); };
    document.addEventListener('pointerdown', outside, true);
    return () => document.removeEventListener('pointerdown', outside, true);
  }, [open]);
  return <div ref={root} className="status-bar app-status" role="group" aria-label={t("상태 표시줄", "Status bar")}
    onKeyDown={event => { if (event.key === 'Escape' && open) { event.preventDefault(); event.stopPropagation(); setOpen(false); toggle.current?.focus({ preventScroll: true }); } }}>
    <div className="status-main">
      {shown.map(notice => <div className="notice" key={notice.id} role={notice.role} data-level={notice.role === 'alert' ? 'alert' : undefined}>
        <span className="notice-text" title={notice.text}>{notice.text}</span>
        {notice.action && <button type="button" className="text-button" disabled={notice.action.disabled} onClick={notice.action.run}>{notice.action.label}</button>}
      </div>)}
      {!empty && <button ref={toggle} type="button" className="text-button notice-toggle" aria-expanded={open} aria-controls={open ? `${id}-notices` : undefined}
        title={t("알림 전체 보기", "Show the notices in full")} onClick={() => setOpen(value => !value)}>{t('알림 {count}개', '{count} notices', { count: shown.length })}</button>}
      {children}
      {running && <span className="status-running"><span>{running.text}</span><progress aria-hidden="true" value={running.value} max={running.max} /></span>}
    </div>
    <div className="status-side">
      {saveStatus && <span className="project-save-status" role="status" aria-atomic="true" title={saveStatus.title}>{saveStatus.text}</span>}
      {version && <span className="app-version"><span className="sr-only">{t("버전", "Version")} </span>{version}</span>}
    </div>
    {open && !empty && <div id={`${id}-notices`} className="notice-panel" role="group" aria-label={t("알림", "Notices")}>
      <ul>{shown.map(notice => <li key={notice.id} data-level={notice.role === 'alert' ? 'alert' : undefined}>
        <p>{notice.text}</p>
        {notice.action && <button type="button" disabled={notice.action.disabled} onClick={notice.action.run}>{notice.action.label}</button>}
        {!notice.sticky && <button type="button" className="icon-button" aria-label={t("알림 닫기", "Dismiss")} title={t("알림 닫기", "Dismiss")}
          onClick={() => { setDismissed(value => new Set(value).add(key(notice))); toggle.current?.focus({ preventScroll: true }); }}><CloseIcon /></button>}
      </li>)}</ul>
    </div>}
  </div>;
}
