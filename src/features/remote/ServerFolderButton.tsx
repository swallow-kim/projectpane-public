import { useEffect, useRef, useState } from 'react';
import { isConnectionFault, serverFaultMessage, serverFileFaultMessage, toFaultCode, type FaultCode } from '../../shared/fault';
import { t, useLanguage } from '../../shared/i18n';
import { serverStartFolder } from '../../shared/remote-ipc';
import type { FileMenuAction } from '../explorer/FileContextMenu';
import { MenuButton } from '../explorer/MenuButton';
import { connect } from './remote-client';
import { servers, useKnownServers } from './server-list';

/**
 * Stands beside a field for a folder and fills it from a menu: with the folder
 * that a login on a server opens, or with one of `folders`. A server that is not
 * connected is connected for that, which can ask the person something. Until
 * then the choice is only on its way (`connecting`), and what the person does
 * with the field meanwhile counts instead. The list is read when the button is
 * pressed, so nobody without servers pays for it.
 */
export function ServerFolderButton({ current, folders, choose, connecting, setConnecting, notStored, disabled = false }: {
  /** What the field holds. */
  readonly current: string;
  /** Folders on servers that are open at the moment. */
  readonly folders: readonly string[];
  readonly choose: (path: string) => void;
  /** The server that was chosen and is not connected yet. */
  readonly connecting: string | null;
  readonly setConnecting: (server: string | null) => void;
  /** Windows did not keep the password. */
  readonly notStored: () => void;
  readonly disabled?: boolean;
}) {
  useLanguage();
  const known = useKnownServers();
  const [failure, setFailure] = useState<FaultCode | null>(null);
  const [isEmpty, setEmpty] = useState(false);
  // Only what was chosen last counts. Its login asks nothing any more when it is left.
  const choice = useRef<AbortController | null>(null);
  const leave = () => { choice.current?.abort(); choice.current = null; setConnecting(null); setFailure(null); setEmpty(false); };
  // Also when the dialog is closed.
  useEffect(() => leave, [current, disabled]);
  const ask = async (name: string) => {
    leave();
    const mine = choice.current = new AbortController();
    setConnecting(name);
    try {
      if ((await connect(name, 'ask', mine.signal)).notStored) notStored();
      const folder = mine.signal.aborted ? null : await serverStartFolder(name);
      if (folder !== null && !mine.signal.aborted) choose(folder);
    } catch (error) {
      const code = toFaultCode(error);
      // The person has closed the question.
      if (!mine.signal.aborted && code !== 'cancelled') setFailure(code);
    } finally { if (!mine.signal.aborted) setConnecting(null); }
  };
  const ready = async () => {
    await servers.refresh();
    const { list, failed } = servers.current(), isThere = folders.length > 0 || (!failed && (list?.servers.length ?? 0) > 0);
    setEmpty(!isThere);
    return isThere;
  };
  const items: readonly FileMenuAction[] = [
    ...(known.list?.servers ?? []).map(({ name }) => ({ id: `server:${name}`, group: 'open', label: name, description: t("로그인하면 열리는 폴더를 고릅니다.", "Chooses the folder that a login opens."), run: () => { void ask(name); } } as const)),
    ...folders.map(path => ({ id: path, group: 'commands', label: path, run: () => { leave(); choose(path); } } as const)),
  ];
  const note = connecting ? t('{server}에 연결하는 중…', 'Connecting to {server}…', { server: connecting })
    : !isEmpty ? null : known.failed ? t("서버 목록을 읽지 못했습니다. 다시 시도하세요.", "The list of servers could not be read. Try again.")
    : t("등록한 서버가 없습니다. ‘내 PC’ 화면의 ‘서버 추가…’로 먼저 추가하세요.", "There are no servers yet. Add one in “This PC” with “Add server…” first.");
  return <>
    <MenuButton className="browse-folder" label={t("서버 폴더 고르기", "Choose server folder")} items={items} ready={ready} disabled={disabled}>{t("서버 폴더…", "Server folder…")}</MenuButton>
    {note && <span className="browse-folder__failed" role="status">{note}</span>}
    {failure && <span className="browse-folder__failed" role="alert">{isConnectionFault(failure) ? serverFaultMessage(failure) : serverFileFaultMessage(failure)}</span>}
  </>;
}
