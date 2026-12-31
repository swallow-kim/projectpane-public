import { serverFaultMessage } from '../../shared/fault';
import { t, useLanguage } from '../../shared/i18n';
import { RemoteFault } from './RemoteFault';
import type { ServerTab } from './use-server-tab';

/** Says why a folder on a server cannot be read, with the way back. Nothing while all is well. */
export function RemoteBanner({ server, retry }: { readonly server: ServerTab; readonly retry: () => void }) {
  useLanguage();
  if (server.connecting) return <div className="remote-banner">
    <p role="status">{t('{server}에 연결하는 중…', 'Connecting to {server}…', { server: server.name })}</p>
    <button type="button" onClick={server.disconnect}>{t('연결 취소', 'Cancel connecting')}</button>
  </div>;
  if (!server.fault) return null;
  if (!server.canConnect) return <div className="remote-banner"><p role="alert">{serverFaultMessage(server.fault)}</p></div>;
  return <div className="remote-banner">
    <RemoteFault code={server.fault} />
    {server.row?.state === 'connected' ? <button type="button" onClick={retry}>{t('다시 시도', 'Retry')}</button>
      : <button type="button" onClick={server.connect}>{t('연결', 'Connect')}</button>}
  </div>;
}
