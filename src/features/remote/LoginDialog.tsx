import { useEffect, useId, useRef, useState, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import { t, useLanguage } from '../../shared/i18n';
import { readPreference, writePreference } from '../../shared/preferences';
import type { LoginPrompt } from '../../shared/remote-ipc';
import { useModal } from '../../shared/use-modal';
import { loginQuestions, useLoginQuestion } from './remote-client';

/** Shows what the logins to servers ask, one question after another. */
export function LoginDialog() {
  const prompt = useLoginQuestion();
  // A new question gets a new dialog, so nothing typed is left over from the last one.
  return prompt && <Question key={prompt.id} prompt={prompt} answer={(answer, save) => { void loginQuestions.answer(prompt.id, answer, save); }} />;
}

interface Asked<P extends LoginPrompt> { readonly prompt: P; readonly answer: (answer: string | null, save: boolean) => void }
/** `first` gets the focus when the dialog opens. */
type Form<P extends LoginPrompt, E extends HTMLElement> = Asked<P> & { readonly id: string; readonly first: RefObject<E | null> };

function Question({ prompt, answer }: Asked<LoginPrompt>) {
  useLanguage();
  const id = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  useModal(dialog);
  // Enter must not confirm a fingerprint that nobody has looked at, so there it is Cancel.
  const cancel = useRef<HTMLButtonElement>(null);
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => { (field.current ?? cancel.current)?.focus(); }, []);
  return createPortal(<dialog ref={dialog} className="operation-dialog login-dialog" aria-labelledby={`${id}-title`} aria-describedby={`${id}-hint`}
    onKeyDown={event => {
      event.stopPropagation();
      // The next question can be there before the key is up.
      if (event.repeat && (event.key === 'Enter' || event.key === 'Escape')) event.preventDefault();
    }} onCancel={event => { event.preventDefault(); answer(null, false); }}>
    {prompt.kind === 'host_key' ? <HostKey id={id} prompt={prompt} answer={answer} first={cancel} /> : <Secret id={id} prompt={prompt} answer={answer} first={field} />}
  </dialog>, document.body);
}

function HostKey({ id, prompt, answer, first }: Form<Extract<LoginPrompt, { kind: 'host_key' }>, HTMLButtonElement>) {
  return <form onSubmit={event => { event.preventDefault(); answer('yes', false); }}>
    <h2 id={`${id}-title`}>{t('처음 접속하는 서버입니다', 'You have not connected to this server before')}</h2>
    <div id={`${id}-hint`}>
      <p>{t('', 'This PC does not know the key of ')}<strong>{prompt.host}</strong>{t('의 서버 키가 이 PC에 등록되어 있지 않습니다. 서버 관리자에게 받은 지문과 같은지 확인하세요.', ' yet. Check that this is the fingerprint you got from the server’s administrator.')}</p>
      <p className="login-dialog__quote">{prompt.algorithm}<br />{prompt.fingerprint}</p>
      <p className="login-dialog__note">{t('계속하면 ~/.ssh/known_hosts에 저장합니다. 나중에 키가 바뀌면 접속을 막고 알립니다.', 'If you continue, the key is saved in ~/.ssh/known_hosts. Should it change later, no connection is made and you are told.')}</p>
    </div>
    <div className="operation-dialog__actions">
      <button type="submit" className="primary">{t('확인했음, 접속', 'It matches, connect')}</button>
      <button type="button" ref={first} onClick={() => answer(null, false)}>{t('취소', 'Cancel')}</button>
    </div>
  </form>;
}

/** ssh.exe reads no more of an answer. The core has the same limit. */
const MAX_ANSWER_BYTES = 1023;

type SecretPrompt = Exclude<LoginPrompt, { kind: 'host_key' }>;

function Secret({ id, prompt, answer, first }: Form<SecretPrompt, HTMLInputElement>) {
  const [empty, setEmpty] = useState(true);
  const [tooLong, setTooLong] = useState(false);
  // Codes and the passwords of servers on the way are never stored.
  const storable = prompt.kind !== 'other';
  // Whoever has stored it before does not have to say so again.
  const [save, setSave] = useState(() => storable && (prompt.refused?.save ?? readPreference('saveLogins')));
  const [chosen, setChosen] = useState(false);
  const told = tooLong ? t('너무 길어서 보내지 않았습니다. 영문과 숫자로 1,023자까지 보낼 수 있습니다.', 'This is too long and was not sent. Up to 1,023 letters and digits can be sent.') : refusal(prompt);
  const submit = () => {
    // The secret is only ever in the field: it is read here and cleared at once.
    const field = first.current;
    if (!field) return;
    const secret = field.value;
    field.value = '';
    if (new TextEncoder().encode(secret).length > MAX_ANSWER_BYTES) {
      setEmpty(true);
      setTooLong(true);
      return;
    }
    if (chosen) writePreference('saveLogins', save);
    answer(secret, save);
  };
  return <form onSubmit={event => { event.preventDefault(); submit(); }}>
    <h2 id={`${id}-title`}>{t('{server}에 로그인', 'Log in to {server}', { server: prompt.server })}</h2>
    <div id={`${id}-hint`}>
      <p className="login-dialog__note">{prompt.address}</p>
      {prompt.kind === 'passphrase' && <p className="login-dialog__note">{t('키 파일: {file}', 'Key file: {file}', { file: prompt.file })}</p>}
      {prompt.kind === 'other' && <p className="login-dialog__quote">{prompt.text.trim()}</p>}
      {told && <p role="alert">{told}</p>}
    </div>
    <label className="operation-field">{label(prompt.kind)}
      <input ref={first} type="password" autoComplete="off" spellCheck={false} onInput={event => { setEmpty(event.currentTarget.value === ''); setTooLong(false); }} /></label>
    {storable ? <div>
      <label className="login-dialog__save"><input type="checkbox" checked={save} onChange={event => { setSave(event.currentTarget.checked); setChosen(true); }} />
        {prompt.kind === 'password' ? t('이 PC에 비밀번호 저장', 'Save the password on this PC') : t('이 PC에 암호 저장', 'Save the passphrase on this PC')}</label>
      <p className="login-dialog__note">{t('Windows 자격 증명 관리자에 보관합니다. 다음부터는 묻지 않고 접속합니다.', 'It is kept in Windows Credential Manager, and you are not asked again.')}</p>
    </div> : <p className="login-dialog__note">{t('입력한 내용은 저장하지 않습니다.', 'What you enter is not stored.')}</p>}
    <div className="operation-dialog__actions">
      {/* Some servers only want Enter here. */}
      <button type="submit" className="primary" disabled={empty && storable}>{t('접속', 'Connect')}</button>
      <button type="button" onClick={() => answer(null, false)}>{t('취소', 'Cancel')}</button>
    </div>
  </form>;
}

function label(kind: SecretPrompt['kind']): string {
  switch (kind) {
    case 'password': return t('비밀번호', 'Password');
    case 'passphrase': return t('키 파일의 암호', 'Passphrase of the key file');
    case 'other': return t('답', 'Answer');
  }
}
/** What to say about the answer before, if it did not work. */
function refusal(prompt: SecretPrompt): string | null {
  if (!prompt.refused) return null;
  switch (prompt.kind) {
    // Some servers do not say whether it was the password or the code after it.
    case 'password': return prompt.refused.stored ? t('저장한 비밀번호로는 로그인하지 못했습니다. 비밀번호를 입력하세요.', 'The stored password did not work. Enter the password.')
      : t('서버가 비밀번호를 받아들이지 않았습니다. 다시 입력하세요.', 'The server did not accept the password. Enter it again.');
    case 'passphrase': return prompt.refused.stored ? t('저장한 암호로는 키 파일을 열지 못했습니다. 암호를 입력하세요.', 'The stored passphrase does not open the key file. Enter the passphrase.')
      : t('암호가 키 파일과 맞지 않습니다. 다시 입력하세요.', 'The passphrase does not open the key file. Enter it again.');
    // Not only servers ask here, also ssh.exe about a key file with a long path.
    case 'other': return t('앞의 답으로는 접속하지 못했습니다. 다시 입력하세요.', 'The last answer did not work. Enter it again.');
  }
}
