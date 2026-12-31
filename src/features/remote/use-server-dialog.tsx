import { useEffect, useRef, useState } from 'react';
import { serverFileFaultMessage, toFaultCode, type FaultCode } from '../../shared/fault';
import { useImeDialog } from '../../shared/use-ime-dialog';
import { useModal } from '../../shared/use-modal';

/** What the dialogs about files on servers share: each does one thing, once at a time, and says why it did not work. */
export function useServerDialog(close: () => void, message = serverFileFaultMessage) {
  const dialog = useRef<HTMLDialogElement>(null);
  const sending = useRef(false);
  /** Gives up what is under way, if that can be given up. */
  const left = useRef<AbortController | null>(null);
  const isGone = useRef(false);
  useEffect(() => () => { isGone.current = true; }, []);
  const [isBusy, setBusy] = useState(false);
  const [fault, setFault] = useState<FaultCode | null>(null);
  // Nothing that is under way is left behind: it answers soon, or it is given up.
  const leave = () => {
    if (sending.current) { if (!left.current) return; left.current.abort(); }
    close();
  };
  const ime = useImeDialog(leave);
  useModal(dialog);
  const send = (action: () => Promise<unknown>, giveUp: AbortController | null) => {
    if (sending.current || ime.busy()) return;
    sending.current = true; left.current = giveUp; setBusy(true); setFault(null);
    // Somebody has left the dialog, or another project has taken it away meanwhile and shows another one.
    const done = (next: () => void) => { if (!isGone.current) { sending.current = false; setBusy(false); next(); } };
    action().then(() => done(close), (error: unknown) => done(() => setFault(toFaultCode(error))));
  };
  return {
    props: { ref: dialog, className: 'operation-dialog', ...ime.props }, leave, isBusy,
    alert: fault && <p role="alert">{message(fault)}</p>,
    /** What was wrong before is being corrected. */
    forget: () => setFault(null),
    /** Closes the dialog when `action` has worked. */
    run: (action: () => Promise<unknown>) => send(action, null),
    /** The same for a job, which can have to wait for the server before it begins. Until then it is given up when somebody leaves the dialog. */
    runJob: (action: (left: AbortSignal) => Promise<unknown>) => { const giveUp = new AbortController(); send(() => action(giveUp.signal), giveUp); },
  };
}
