import { useEffect, useRef, useState } from 'react';
import { invoke } from '../../shared/client-log';
import { listen } from '@tauri-apps/api/event';
import { desktop } from '../../shared/ipc';
import { parseOperationState, terminalOperation, type OperationState } from '../../shared/operations';
import { OPERATION_STATE_EVENT, PUSH_SAFETY_MS } from '../../shared/push-events';
import { ownChanges } from './own-changes';

// Reads the state every 2 s, or every 250 ms while an operation is unfinished. With `push` the
// service sends OPERATION_STATE_EVENT on each change: the state is read once per event, and
// every PUSH_SAFETY_MS in case one was missed.
/** An operation that just ended. */
export type EndedOperation = { readonly id: string; readonly succeeded: boolean };
export function useOperationState(onFinished: (ended: readonly EndedOperation[]) => void, push = false) {
  const [state, setState] = useState<OperationState | null>(null);
  const [error, setError] = useState(false);
  const [version, refresh] = useState(0);
  const latest = useRef(onFinished);
  latest.current = onFinished;
  const seen = useRef<Set<string> | null>(null);
  const read = useRef<(() => void) | null>(null);
  useEffect(() => {
    if (!desktop) return;
    let stopped = false;
    let running = false;
    let again = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let unlisten: (() => void) | undefined;
    // Without a listener the state is polled as without `push`.
    let pushing = push;
    const poll = async () => {
      if (running) { again = true; return; }
      running = true;
      clearTimeout(timer);
      let interval = pushing ? PUSH_SAFETY_MS : 2000;
      try {
        const next = parseOperationState(await invoke<unknown>('get_operation_state'));
        if (stopped) return;
        ownChanges.settle('operation', next.operations.map(item => ({ id: item.id, active: !terminalOperation(item.status) })));
        const finished = next.operations.filter(item => terminalOperation(item.status));
        const ended = finished.filter(item => seen.current && !seen.current.has(item.id));
        if (ended.length) latest.current(ended.map(item => ({ id: item.id, succeeded: item.status === 'succeeded' })));
        seen.current = new Set(finished.map(item => item.id));
        setState(next); setError(false);
        if (!pushing && next.operations.some(item => !terminalOperation(item.status))) interval = 250;
      } catch { if (!stopped) setError(true); } finally { running = false; }
      if (stopped) return;
      if (again) { again = false; void poll(); return; }
      timer = setTimeout(() => { void poll(); }, interval);
    };
    read.current = () => { void poll(); };
    // The first read follows the listener, so no change falls between them.
    if (push) void listen(OPERATION_STATE_EVENT, () => { if (!stopped) void poll(); }).then(stop => {
      if (stopped) { stop(); return; }
      unlisten = stop; void poll();
    }, () => { pushing = false; if (!stopped) void poll(); });
    else void poll();
    return () => { stopped = true; clearTimeout(timer); read.current = null; unlisten?.(); };
  }, [push]);
  useEffect(() => { if (version) read.current?.(); }, [version]);
  return { state, error, available: !error && state?.available === true, refresh: () => refresh(value => value + 1) };
}
