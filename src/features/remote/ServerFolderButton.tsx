import { useEffect, useRef, useState } from 'react';
import { isConnectionFault, serverFaultMessage, serverFileFaultMessage, toFaultCode, type FaultCode } from '../../shared/fault';
import { t, useLanguage } from '../../shared/i18n';
import { serverStartFolder } from '../../shared/remote-ipc';
import type { FileMenuAction } from '../explorer/FileContextMenu';
import { MenuButton } from '../explorer/MenuButton';
import { connect } from './remote-client';
import { useServers } from './server-list';

/**
 * Stands beside a field for a folder and fills it from a menu: with the folder
 * that a login on a server opens, or with one of `folders`. A server that is not
 * connected is connected for that, which can ask the person something.
 */
export function ServerFolderButton({ current, folders, choose, notStored, disabled = false }: {
  /** What the field holds. What is typed there while a server connects stays. */
  readonly current: string;
  /** Folders on servers that are open at the moment. */
  readonly folders: readonly string[];
  readonly choose: (path: string) => void;
  /** Windows did not keep the password. */
  readonly notStored: () => void;
  readonly disabled?: boolean;
}) {
  useLanguage();
  const servers = useServers(true).list?.servers ?? [];
  const [connecting, setConnecting] = useState<string | null>(null);
  const [failure, setFailure] = useState<FaultCode | null>(null);
  const field = useRef(current); field.current = current;
  // Only what was chosen last counts.
  const turn = useRef(0);
  useEffect(() => () => { turn.current = -1; }, []);
  const begin = () => { setFailure(null); setConnecting(null); return ++turn.current; };
  const ask = async (name: string) => {
    const mine = begin(), before = field.current;
    setConnecting(name);
    try {
      if ((await connect(name, 'ask')).notStored) notStored();
      const folder = await serverStartFolder(name);
      if (turn.current === mine && field.current === before) choose(folder);
    } catch (error) {
      const code = toFaultCode(error);
      // The person has closed the question.
      if (turn.current === mine && code !== 'cancelled') setFailure(code);
    } finally { if (turn.current === mine) setConnecting(null); }
  };
  const items: readonly FileMenuAction[] = [
    ...servers.map(({ name }) => ({ id: `server:${name}`, group: 'open', label: name, description: t("로그인하면 열리는 폴더를 고릅니다.", "Chooses the folder that a login opens."), run: () => { void ask(name); } } as const)),
    ...folders.map(path => ({ id: path, group: 'commands', label: path, run: () => { begin(); choose(path); } } as const)),
  ];
  return <>
    <MenuButton className="browse-folder" label={t("서버 폴더 고르기", "Choose server folder")} items={items} disabled={disabled || items.length === 0}
      title={items.length ? undefined : t("등록한 서버가 없습니다. ‘내 PC’ 화면의 ‘서버 추가…’로 먼저 추가하세요.", "There are no servers yet. Add one in “This PC” with “Add server…” first.")}>{t("서버 폴더…", "Server folder…")}</MenuButton>
    {connecting && <span className="browse-folder__failed" role="status">{t('{server}에 연결하는 중…', 'Connecting to {server}…', { server: connecting })}</span>}
    {failure && <span className="browse-folder__failed" role="alert">{isConnectionFault(failure) ? serverFaultMessage(failure) : serverFileFaultMessage(failure)}</span>}
  </>;
}
