import { useRef, useState } from 'react';
import { serverFileFaultMessage, toFaultCode, type FaultCode } from '../../shared/fault';
import { useImeDialog } from '../../shared/use-ime-dialog';
import { useModal } from '../../shared/use-modal';

/** What the dialogs about files on servers share: each does one thing, once at a time, and says why it did not work. */
export function useServerDialog(close: () => void, message = serverFileFaultMessage) {
  const dialog = useRef<HTMLDialogElement>(null);
  const sending = useRef(false);
  const [isBusy, setBusy] = useState(false);
  const [fault, setFault] = useState<FaultCode | null>(null);
  // What is under way is not left behind: it answers soon.
  const leave = () => { if (!sending.current) close(); };
  const ime = useImeDialog(leave);
  useModal(dialog);
  return {
    props: { ref: dialog, className: 'operation-dialog', ...ime.props }, leave, isBusy,
    alert: fault && <p role="alert">{message(fault)}</p>,
    /** What was wrong before is being corrected. */
    forget: () => setFault(null),
    /** Closes the dialog when `action` has worked. */
    run: (action: () => Promise<unknown>) => {
      if (sending.current || ime.busy()) return;
      sending.current = true; setBusy(true); setFault(null);
      const done = () => { sending.current = false; setBusy(false); };
      action().then(() => { done(); close(); }, (error: unknown) => { done(); setFault(toFaultCode(error)); });
    },
  };
}
