import { t, useLanguage } from '../../shared/i18n';
import { createsEntry, fileActionText, type FileActionKind } from '../../shared/operations';
import { CopyIcon, CutIcon, DeleteIcon, NewFileIcon, NewFolderIcon, PasteIcon, RenameIcon } from '../../shared/icons';

const actionIcons = { new_folder: NewFolderIcon, new_file: NewFileIcon, rename: RenameIcon, recycle: DeleteIcon };

export function PaneFileActions({ pane, enabled, selected, recycleEligible, request, transferEnabled, transfer }: {
  readonly pane: number; readonly enabled: boolean; readonly selected: number; readonly request: (kind: FileActionKind) => void;
  readonly transferEnabled: boolean; readonly transfer: (action: 'copy' | 'move' | 'paste') => void;
  readonly recycleEligible: boolean;
}) {
  useLanguage();
  const actionButton = (kind: keyof typeof actionIcons) => { const Icon = actionIcons[kind]; return <button key={kind} type="button" title={fileActionText[kind]}
    aria-label={t('패널 {pane} {action}', 'Pane {pane} {action}', { pane: pane + 1, action: fileActionText[kind] })} disabled={!enabled || (!createsEntry(kind) && selected === 0) || (kind === 'rename' && selected !== 1) || (kind === 'recycle' && !recycleEligible)}
    onClick={() => request(kind)}><Icon /></button>; };
  return <div className="file-actions" role="group" aria-label={t('패널 {pane} 파일 작업', 'Pane {pane} file operations', { pane: pane + 1 })} onKeyDown={event => event.stopPropagation()}>
    {(['new_folder', 'new_file', 'rename'] as const).map(kind => actionButton(kind))}
    <button type="button" disabled={!enabled || !transferEnabled || !selected} aria-label={t("복사", "Copy")} title={t("복사 (Ctrl+C)", "Copy (Ctrl+C)")} onClick={() => transfer('copy')}><CopyIcon /></button>
    <button type="button" disabled={!enabled || !transferEnabled || !selected} aria-label={t("잘라내기", "Cut")} title={t("잘라내기 (Ctrl+X)", "Cut (Ctrl+X)")} onClick={() => transfer('move')}><CutIcon /></button>
    <button type="button" disabled={!enabled || !transferEnabled} aria-label={t("붙여넣기", "Paste")} title={t("붙여넣기 (Ctrl+V)", "Paste (Ctrl+V)")} onClick={() => transfer('paste')}><PasteIcon /></button>
    {actionButton('recycle')}
  </div>;
}
