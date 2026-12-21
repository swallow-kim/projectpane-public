import { useState } from 'react';
import { z } from 'zod';
import { invoke } from './client-log';
import { toFaultCode } from './fault';
import { t, useLanguage } from './i18n';
import { desktop } from './ipc';

const picked = z.string().min(1).max(32768).nullable();

/** Shows the Windows "select folder" dialog, opened at `start`. Resolves to the chosen folder, or null when cancelled. */
export async function pickFolder(start: string, title: string): Promise<string | null> {
  return picked.parse(await invoke<unknown>('pick_folder', { start: start.trim() || null, title }));
}

/**
 * The "Browse" button beside a folder path field: the chosen folder is handed to `choose`,
 * and nothing is saved by it. The app window cannot be used while the Windows dialog is open.
 */
export function BrowseFolderButton({ start, choose, disabled = false }: {
  readonly start: string; readonly choose: (path: string) => void; readonly disabled?: boolean;
}) {
  useLanguage();
  const [open, setOpen] = useState(false);
  const [failed, setFailed] = useState(false);
  if (!desktop) return null;
  const browse = async () => {
    setOpen(true); setFailed(false);
    try {
      const path = await pickFolder(start, t("폴더 선택", "Select folder"));
      if (path !== null) choose(path);
    } catch (error) {
      // Another dialog of ours is already open: Windows shows it in front.
      if (toFaultCode(error) !== 'busy') setFailed(true);
    } finally { setOpen(false); }
  };
  return <>
    <button type="button" className="browse-folder" disabled={disabled || open} onClick={() => void browse()}>{t("찾아보기…", "Browse…")}</button>
    {failed && <span className="browse-folder__failed" role="alert">{t("폴더 선택 창을 열지 못했습니다. 경로를 직접 입력하세요.", "Could not open the folder dialog. Type the path instead.")}</span>}
  </>;
}
