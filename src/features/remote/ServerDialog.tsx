import { useEffect, useId, useRef, useState, type InputHTMLAttributes, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { BrowseKeyFileButton } from '../../shared/BrowseFolderButton';
import { toFaultCode, type FaultCode } from '../../shared/fault';
import { t, useLanguage } from '../../shared/i18n';
import { endServerTrial, forgetServerLogin, saveServer, type ServerRow } from '../../shared/remote-ipc';
import { useImeDialog } from '../../shared/use-ime-dialog';
import { useModal } from '../../shared/use-modal';
import { tryLogin } from './remote-client';
import { RemoteFault } from './RemoteFault';
import { isSameLogin, tellServerChange } from './server-changes';
import { draftOf, draftProblems, EMPTY_DRAFT, keyFileOf, serverOf, suggestedName, type ServerDraft } from './server-draft';

type Result = { readonly kind: 'connected'; readonly notStored: boolean } | { readonly kind: 'unanswered' | 'forgotten' } | { readonly kind: 'fault'; readonly code: FaultCode };

/** Adds a server, or shows what is known about the one of `row` and changes it. */
export function ServerDialog({ row = null, added, close }: { readonly row?: ServerRow | null; readonly added?: (name: string) => void; readonly close: () => void }) {
  useLanguage();
  const id = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  useModal(dialog);
  const closing = useRef<HTMLButtonElement>(null);
  const tryButton = useRef<HTMLButtonElement>(null);
  const editable = !row || row.saved !== null;
  // Without a field the first button would get the focus, and that one removes the password.
  useEffect(() => { if (!editable) closing.current?.focus(); }, []);
  const [draft, setDraft] = useState<ServerDraft>(() => row?.saved ? draftOf(row.saved) : EMPTY_DRAFT);
  const [work, setWork] = useState<'trying' | 'saving' | 'forgetting' | null>(null);
  const [result, setResult] = useState<Result | null>(null);
  /** Counts the trials, so that one that was stopped does and says nothing any more. */
  const trials = useRef(0);
  const ime = useImeDialog(close);
  // The connection of a trial stays only for a server that has been added.
  useEffect(() => () => { if (trials.current) endTrial(); }, []);

  const server = serverOf(draft);
  const problems = draftProblems(draft);
  const change = (next: Partial<ServerDraft>) => { setDraft(current => ({ ...current, ...next })); setResult(null); };
  const run = async (kind: 'saving' | 'forgetting', action: () => Promise<void>, done: () => void) => {
    setWork(kind); setResult(null);
    try { await action(); done(); } catch (error) { setResult({ kind: 'fault', code: toFaultCode(error) }); }
    setWork(null);
  };
  const submit = () => {
    if (!server || work || ime.busy()) return;
    void run('saving', () => saveServer(server, row !== null), () => {
      // A new one can take the place of a host of the ssh config.
      if (!row?.saved || !isSameLogin(row.saved, server)) tellServerChange(server.name);
      if (!row) added?.(server.name);
      close();
    });
  };
  const forget = () => { if (row && !work) void run('forgetting', () => forgetServerLogin(row.name), () => setResult({ kind: 'forgotten' })); };
  const startTrial = async () => {
    if (!server || work) return;
    const trial = ++trials.current;
    const isWanted = () => trials.current === trial;
    setWork('trying'); setResult(null);
    let next: Result | null;
    try { next = { kind: 'connected', ...await tryLogin(server, isWanted) }; } catch (error) {
      const code = toFaultCode(error);
      // The person closed the question, or did not answer it in time.
      next = code === 'cancelled' ? null : code === 'login_needed' ? { kind: 'unanswered' } : { kind: 'fault', code };
    }
    if (!isWanted()) return;
    setWork(null); setResult(next);
  };
  const endTrial = () => { trials.current++; void endServerTrial().catch(() => undefined); };
  const stopTrial = () => { endTrial(); setWork(null); tryButton.current?.focus(); };

  const trying = work === 'trying';
  const hasSecret = row?.savedLogin === true && result?.kind !== 'forgotten';
  // Without a password login it can also be the passphrase of a key file.
  const byPassword = row?.saved?.auth.kind === 'password';
  return createPortal(<dialog ref={dialog} className="operation-dialog server-dialog" aria-labelledby={`${id}-title`} aria-describedby={`${id}-hint`} {...ime.props}>
    <form onSubmit={event => { event.preventDefault(); submit(); }}>
      <h2 id={`${id}-title`}>{row ? t('서버 정보', 'Server details') : t('서버 추가', 'Add a server')}</h2>
      {row && <p className="project-editor__target" title={row.name}>{row.name}</p>}
      <p id={`${id}-hint`} className="server-dialog__note">{!row ? t('~/.ssh/config에 있는 서버는 추가하지 않아도 목록에 나옵니다. 단, 이름이 영문, 숫자, 점, 밑줄, 하이픈으로만 된 서버만 나옵니다.', 'Servers in ~/.ssh/config are in the list without being added, unless their name has something else than letters, digits, dots, underscores and hyphens.')
        : editable ? t('탭과 즐겨찾기에서 쓰는 이름이라 바꿀 수 없습니다.', 'Tabs and favorites use the name, so it cannot be changed.')
        : t('~/.ssh/config에 있는 서버입니다. 주소와 사용자는 그 파일에서 바꾸세요.', 'This server is in ~/.ssh/config. Change its address and user in that file.')}</p>
      {editable && <fieldset className="server-dialog__fields" disabled={trying}>
        <Field className="server-dialog__host" label={t('주소', 'Address')} value={draft.host} change={host => change({ host })} problem={problems.host} required />
        <Field className="server-dialog__port" label={t('포트', 'Port')} value={draft.port} change={port => change({ port })} problem={problems.port} required />
        <Field className={row ? 'server-dialog__wide' : 'server-dialog__half'} label={t('사용자', 'User')} value={draft.user} change={user => change({ user })} problem={problems.user} required />
        {!row && <Field className="server-dialog__half" label={t('표시 이름', 'Name in the list')} value={draft.name ?? suggestedName(draft.host)} change={name => change({ name })} problem={problems.name} required />}
        <Field className="server-dialog__wide" label={t('처음 열 폴더', 'Folder to open first')} value={draft.startPath} change={startPath => change({ startPath })} problem={problems.startPath} placeholder={t('비워 두면 서버가 정한 폴더', 'Empty for the server’s own choice')} />
        <div className="server-dialog__wide server-dialog__login" role="radiogroup" aria-labelledby={`${id}-login`}>
          <span id={`${id}-login`}>{t('로그인', 'Login')}</span>
          {logins().map(({ login, name, note }) => <label key={login}>
            <input type="radio" name={`${id}-login`} checked={draft.login === login} onChange={() => change({ login })} />{name}<span className="server-dialog__note">{note}</span></label>)}
        </div>
        {draft.login === 'key_file' && <Field className="server-dialog__wide" label={t('키 파일의 위치', 'Location of the key file')} value={draft.keyFile} change={keyFile => change({ keyFile })} problem={problems.keyFile} required placeholder={t('C:\\Users\\내 이름\\.ssh\\id_ed25519', 'C:\\Users\\me\\.ssh\\id_ed25519')}>
          <BrowseKeyFileButton start={keyFileOf(draft)} choose={keyFile => change({ keyFile })} disabled={trying} /></Field>}
      </fieldset>}
      {hasSecret && <div className="server-dialog__line">
        <span>{byPassword ? t('이 서버의 비밀번호가 Windows에 저장되어 있습니다.', 'Windows keeps the password of this server.') : t('이 서버에 로그인할 때 쓰는 암호가 Windows에 저장되어 있습니다.', 'Windows keeps a password or passphrase for this server.')}</span>
        <button type="button" onClick={forget}>{byPassword ? t('저장한 비밀번호 지우기', 'Remove the stored password') : t('저장한 암호 지우기', 'Remove what is stored')}</button></div>}
      <div className="server-dialog__result">
        {trying && <div className="server-dialog__line"><p role="status">{t('접속하는 중…', 'Connecting…')}</p><button type="button" onClick={stopTrial}>{t('시험 멈추기', 'Stop trying')}</button></div>}
        {result?.kind === 'connected' && <p role="status">{result.notStored ? t('접속했습니다. 입력한 내용을 저장하지 못해 다음에 다시 묻습니다.', 'The connection works. What you entered could not be stored, so you will be asked again.') : t('접속했습니다.', 'The connection works.')}</p>}
        {result?.kind === 'unanswered' && <p role="alert">{t('답이 없어 접속을 멈췄습니다. 다시 시험하세요.', 'Nobody answered, so the login was stopped. Try again.')}</p>}
        {result?.kind === 'forgotten' && <p role="status">{byPassword ? t('저장한 비밀번호를 지웠습니다. 다음에 접속할 때 묻습니다.', 'The stored password is removed. You will be asked the next time.') : t('저장한 암호를 지웠습니다. 이 암호를 쓰던 서버는 다음에 접속할 때 묻습니다.', 'It is removed. The servers that used it will ask the next time.')}</p>}
        {result?.kind === 'fault' && <RemoteFault code={result.code} />}
      </div>
      <div className="operation-dialog__actions">
        {/* It keeps the focus during a trial, so one more Enter or click does nothing. */}
        {!row && <button type="button" ref={tryButton} disabled={!server} aria-disabled={trying || undefined} onClick={() => void startTrial()}>{t('접속 시험', 'Try to connect')}</button>}
        {editable && <button type="submit" className="primary" disabled={!server || trying}>{row ? t('저장', 'Save') : t('추가', 'Add')}</button>}
        <button type="button" ref={closing} onClick={close}>{editable ? t('취소', 'Cancel') : t('닫기', 'Close')}</button>
      </div>
    </form>
  </dialog>, document.body);
}

const logins = (): readonly { readonly login: ServerDraft['login']; readonly name: string; readonly note: string }[] => [
  { login: 'auto', name: t('SSH 키', 'SSH key'), note: t('ssh-agent 또는 ~/.ssh의 키를 사용', 'the keys of ssh-agent or in ~/.ssh') },
  { login: 'password', name: t('비밀번호', 'Password'), note: t('접속할 때 묻고, 원하면 저장', 'asked when connecting, stored if you like') },
  { login: 'key_file', name: t('다른 키 파일', 'Another key file'), note: t('이 PC에 있는 파일 하나를 지정', 'one file on this PC') },
];

/** `children` stand behind the field. */
function Field({ label, value, change, problem, className, children, ...input }: Pick<InputHTMLAttributes<HTMLInputElement>, 'required' | 'placeholder'> & {
  readonly label: string; readonly value: string; readonly change: (value: string) => void; readonly problem?: string; readonly className: string; readonly children?: ReactNode;
}) {
  const id = useId();
  return <div className={`server-dialog__field ${className}`}>
    <label htmlFor={id}>{label}</label>
    <div className="path-field__row"><input id={id} value={value} autoComplete="off" autoCapitalize="off" spellCheck={false} aria-invalid={problem !== undefined}
      aria-describedby={problem ? `${id}-problem` : undefined} onChange={event => change(event.currentTarget.value)} {...input} />{children}</div>
    {problem && <span id={`${id}-problem`} className="server-dialog__problem">{problem}</span>}
  </div>;
}
