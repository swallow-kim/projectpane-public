import { t, useLanguage } from '../../shared/i18n';
import { uploadEdit } from '../../shared/remote-edit-ipc';
import { editName, editsOn, problemOf, stripText } from './edit-view';
import { onServer, remoteEdits, useRemoteEdits } from './remote-edits';
import type { ServerTab } from './use-server-tab';

/** At the bottom of a pane that shows a server: its files that are edited on this PC. One that waits for the person is shown alone. */
export function EditStrip({ server }: { readonly server: ServerTab }) {
  useLanguage();
  const edits = editsOn(useRemoteEdits(), server.name);
  if (!edits.length) return null;
  const waiting = edits.find(edit => problemOf(edit) !== null), problem = waiting ? problemOf(waiting) : null;
  const connects = problem === 'connect' && server.row?.state !== 'connected';
  const shown = waiting ? [waiting] : edits, now = Date.now();
  return <div className="edit-strip" role="group" aria-label={t('편집 중인 서버 파일', 'Files of the server being edited')} data-waiting={waiting ? true : undefined}>
    <p role="status" title={shown.map(edit => `${edit.path}\n${stripText(edit, now)}`).join('\n\n')}>
      {t('편집 중 {count}개', '{count} being edited', { count: edits.length })}
      {shown.map(edit => <span key={edit.id}> · <b>{editName(edit)}</b> {stripText(edit, now)}</span>)}
    </p>
    {waiting && (problem === 'ask' ? <button type="button" onClick={() => remoteEdits.show({ conflict: waiting.id })}>{t('확인', 'Review')}</button>
      : connects ? <button type="button" aria-disabled={server.connecting || undefined} onClick={() => { if (!server.connecting) server.connect(); }}>{t('다시 연결', 'Reconnect')}</button>
      // Whether it has worked stands in the strip.
      : <button type="button" onClick={() => { void onServer(waiting, uploadEdit).catch(() => undefined); }}>{t('올리기', 'Upload')}</button>)}
    <button type="button" aria-haspopup="dialog" onClick={() => remoteEdits.show({ list: true })}>{t('편집 목록', 'List of edits')}</button>
  </div>;
}

/** In the status bar of the window: how many files on all servers are edited. */
export function EditsButton() {
  useLanguage();
  const edits = useRemoteEdits(), waiting = edits.filter(edit => problemOf(edit) !== null).length;
  if (!edits.length) return null;
  return <button type="button" className="text-button edits-button" aria-haspopup="dialog" data-waiting={waiting > 0 || undefined} onClick={() => remoteEdits.show({ list: true })}>
    {t('서버 파일 {count}개 편집 중', '{count} files on servers being edited', { count: edits.length })}
    {waiting > 0 && ` · ${t('{count}개 확인 필요', '{count} need a look', { count: waiting })}`}</button>;
}
