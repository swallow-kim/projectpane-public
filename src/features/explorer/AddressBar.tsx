import { Fragment, type Ref } from 'react';
import { t, useLanguage } from '../../shared/i18n';
import { GoIcon } from '../../shared/icons';
import { addressParts } from './address-parts';

/**
 * The pane's address. The text box always holds the full path and is what
 * keyboards and screen readers use. While it is not focused and holds the
 * current folder, the path is drawn over it in short form: inside the project
 * root as the root's name followed by the relative folders, elsewhere as the
 * whole path. A drawn folder goes to that folder when clicked; any other click
 * or focus (Ctrl+L) shows the full path for editing.
 */
export function AddressBar({ pane, input, path, draft, changeDraft, projectRoot, projectName, navigate, canNavigate, composing, busy }: {
  readonly pane: number;
  readonly input: Ref<HTMLInputElement>;
  /** The folder shown in the pane. */
  readonly path: string;
  readonly draft: string;
  readonly changeDraft: (draft: string) => void;
  readonly projectRoot?: string;
  readonly projectName?: string;
  readonly navigate: (path: string) => void;
  readonly canNavigate: boolean;
  /** An IME composition is open in the pane. */
  readonly composing: () => boolean;
  /** The composition state as rendered, for the Open button. */
  readonly busy: boolean;
}) {
  useLanguage();
  const drawn = path !== '' && draft === path;
  const parts = drawn ? addressParts(path, projectRoot, projectName) : null;
  const last = parts ? parts.segments.length - 1 : -1;
  return <div className="address" data-drawn={drawn || undefined} data-inside={parts?.root ? true : undefined}>
    <input title={path || draft} ref={input} aria-label={t('패널 {number} 주소', 'Pane {number} address', { number: pane + 1 })} placeholder={t("절대 경로 (예: C:\\Work)", "Absolute path (e.g. C:\\Work)")}
      value={draft} spellCheck={false} autoComplete="off" onChange={event => changeDraft(event.target.value)}
      onKeyDown={event => {
        if (event.key === 'Enter' && (composing() || event.nativeEvent.isComposing || event.keyCode === 229)) event.preventDefault();
      }} />
    {parts && <div className="address-path" aria-hidden="true">
      {parts.root && (parts.segments.length
        ? <button type="button" tabIndex={-1} className="address-root" disabled={!canNavigate} title={parts.root.path} onClick={() => navigate(parts.root!.path)}><i className="root-marker" />{parts.root.label}</button>
        : <span className="address-root"><i className="root-marker" />{parts.root.label}</span>)}
      {parts.segments.map((segment, index) => <Fragment key={segment.path}>
        {(index > 0 || parts.root) && <span className="address-separator">›</span>}
        {index === last ? <span className="address-segment" data-current="true">{segment.label}</span>
          : <button type="button" tabIndex={-1} className="address-segment" disabled={!canNavigate} title={segment.path} onClick={() => navigate(segment.path)}>{segment.label}</button>}
      </Fragment>)}
    </div>}
    <button type="submit" className="address-go" aria-label={t("열기", "Open")} title={t("입력한 폴더 열기 (Enter)", "Open the entered folder (Enter)")} disabled={!canNavigate || !draft || busy}><GoIcon /></button>
  </div>;
}
