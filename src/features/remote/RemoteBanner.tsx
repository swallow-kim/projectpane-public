import { useLayoutEffect, useRef, type ReactNode, type RefObject } from 'react';
import { serverFaultMessage } from '../../shared/fault';
import { t, useLanguage } from '../../shared/i18n';
import { RemoteFault } from './RemoteFault';
import type { ServerTab } from './use-server-tab';

/**
 * Says why a folder on a server cannot be read, with the way back. It is
 * `alone` where the pane has no rows. `onLeaveFocused` is called when it goes
 * away while it has the keyboard.
 */
export function RemoteBanner({ server, alone, retry, onLeaveFocused }: {
  readonly server: ServerTab;
  readonly alone: boolean;
  readonly retry: () => void;
  readonly onLeaveFocused: () => void;
}) {
  useLanguage();
  const button = useRef<HTMLButtonElement>(null);
  const { name, row, fault, canConnect, connecting } = server;
  const again = !connecting && row?.state === 'connected';
  return <Banner alone={alone} onLeaveFocused={onLeaveFocused}>
    {connecting ? <p role="status">{t('{server}에 연결하는 중…', 'Connecting to {server}…', { server: name })}</p>
      : fault && (canConnect ? <RemoteFault code={fault} /> : <p role="alert">{serverFaultMessage(fault)}</p>)}
    {connecting && <CancelButton cancel={server.disconnect} onLeaveFocused={() => button.current?.focus()} />}
    {/* It keeps its place and the focus during a login, so one more Enter or click does nothing. */}
    {canConnect && <button type="button" ref={button} aria-disabled={connecting || undefined} onClick={() => { if (!connecting) (again ? retry : server.connect)(); }}>
      {again ? t('다시 시도', 'Retry') : t('연결', 'Connect')}</button>}
  </Banner>;
}

/** What is wrong with a server, and what to do about it. */
export function Banner({ alone = false, onLeaveFocused, children }: { readonly alone?: boolean; readonly onLeaveFocused: () => void; readonly children: ReactNode }) {
  const banner = useRef<HTMLDivElement>(null);
  useLeaveFocused(banner, onLeaveFocused);
  return <div ref={banner} className="remote-banner" data-alone={alone || undefined}
    // The next button can have the focus before the key is up.
    onKeyDown={event => { if (event.repeat && event.key === 'Enter') event.preventDefault(); }}>{children}</div>;
}

function CancelButton({ cancel, onLeaveFocused }: { readonly cancel: () => void; readonly onLeaveFocused: () => void }) {
  const button = useRef<HTMLButtonElement>(null);
  useLeaveFocused(button, onLeaveFocused);
  return <button type="button" ref={button} onClick={cancel}>{t('연결 취소', 'Cancel connecting')}</button>;
}

function useLeaveFocused(element: RefObject<HTMLElement | null>, left: () => void) {
  const latest = useRef(left);
  latest.current = left;
  useLayoutEffect(() => () => { if (element.current?.contains(document.activeElement)) latest.current(); }, []);
}
