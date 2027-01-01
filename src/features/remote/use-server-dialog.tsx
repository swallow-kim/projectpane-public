import { useEffect, useRef, useState } from 'react';
import { serverFileFaultMessage, toFaultCode, type FaultCode } from '../../shared/fault';
import { useImeDialog } from '../../shared/use-ime-dialog';
import { useModal } from '../../shared/use-modal';
import { noteServers } from './server-changes';

/**
 * What the dialogs about files on servers share: each does one thing, once at a time, and says why it did not work.
 * With `folder` it is about something there. Nothing is done once its server is another one than when the dialog was opened.
 */
export function useServerDialog(close: () => void, { folder, message = serverFileFaultMessage }: { readonly folder?: string; readonly message?: (code: FaultCode) => string } = {}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [isAnother] = useState(() => noteServers(...folder === undefined ? [] : [folder]));
  const sending = useRef(false);
  /** Gives up what is under way, if that can be given up. */
  const left = useRef<AbortController | null>(null);
  const isGone = useRef(false);
  // Another project can take the dialog away as well. What has not begun by then does not begin any more.
  useEffect(() => () => { isGone.current = true; if (sending.current) left.current?.abort(); }, []);
  const [isBusy, setBusy] = useState(false);
  const [fault, setFault] = useState<FaultCode | null>(null);
  // Nothing that is under way is left behind: it answers soon, or it is given up.
  const leave = () => {
    if (sending.current) { if (!left.current) return; left.current.abort(); }
    close();
  };
  const ime = useImeDialog(leave);
  useModal(dialog);
  const send = (action: () => Promise<unknown>, giveUp: AbortController | null, then = close) => {
    if (sending.current || ime.busy()) return;
    if (isAnother()) { setFault('server_changed'); return; }
    sending.current = true; left.current = giveUp; setBusy(true); setFault(null);
    // Somebody has left the dialog, or another project has taken it away meanwhile and shows another one.
    const done = (next: () => void) => { if (!isGone.current) { sending.current = false; setBusy(false); next(); } };
    action().then(() => done(then), (error: unknown) => done(() => setFault(toFaultCode(error))));
  };
  return {
    props: { ref: dialog, className: 'operation-dialog', ...ime.props }, leave, isBusy,
    alert: fault && <p role="alert">{message(fault)}</p>,
    /** What was wrong before is being corrected. */
    forget: () => setFault(null),
    /** Closes the dialog when `action` has worked, or does something else `then`. */
    run: (action: () => Promise<unknown>, then?: () => void) => send(action, null, then),
    /** The same for a job, which can have to wait for the server before it begins. Until then it is given up when somebody leaves the dialog. */
    runJob: (action: (left: AbortSignal) => Promise<unknown>) => { const giveUp = new AbortController(); send(() => action(giveUp.signal), giveUp); },
  };
}
