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

/** Shows the Windows dialog for a key file, opened at the folder of `start` or, without one, at ~/.ssh. */
export async function pickKeyFile(start: string, title: string): Promise<string | null> {
  return picked.parse(await invoke<unknown>('pick_key_file', { start: start.trim() || null, title }));
}

interface BrowseProps { readonly start: string; readonly choose: (path: string) => void; readonly disabled?: boolean }

/**
 * The "Browse" button beside a path field: the chosen folder or file is handed to `choose`,
 * and nothing is saved by it. The app window cannot be used while the Windows dialog is open.
 */
export const BrowseFolderButton = (props: BrowseProps) => <BrowseButton {...props} pick={start => pickFolder(start, t("폴더 선택", "Select folder"))}
  failure={() => t("폴더 선택 창을 열지 못했습니다. 경로를 직접 입력하세요.", "Could not open the folder dialog. Type the path instead.")} />;
export const BrowseKeyFileButton = (props: BrowseProps) => <BrowseButton {...props} pick={start => pickKeyFile(start, t("키 파일 선택", "Select key file"))}
  failure={() => t("파일 선택 창을 열지 못했습니다. 경로를 직접 입력하세요.", "Could not open the file dialog. Type the path instead.")} />;

function BrowseButton({ start, choose, disabled = false, pick, failure }: BrowseProps & { readonly pick: (start: string) => Promise<string | null>; readonly failure: () => string }) {
  useLanguage();
  const [open, setOpen] = useState(false);
  const [failed, setFailed] = useState(false);
  if (!desktop) return null;
  const browse = async () => {
    setOpen(true); setFailed(false);
    try {
      const path = await pick(start);
      if (path !== null) choose(path);
    } catch (error) {
      // Another dialog of ours is already open: Windows shows it in front.
      if (toFaultCode(error) !== 'busy') setFailed(true);
    } finally { setOpen(false); }
  };
  return <>
    <button type="button" className="browse-folder" disabled={disabled || open} onClick={() => void browse()}>{t("찾아보기…", "Browse…")}</button>
    {failed && <span className="browse-folder__failed" role="alert">{failure()}</span>}
  </>;
}
