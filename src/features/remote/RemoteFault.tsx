import { useEffect, useState } from 'react';
import { serverFaultMessage, type FaultCode } from '../../shared/fault';
import { t } from '../../shared/i18n';
import { openOptionalFeatures, outdatedSshVersion } from '../../shared/remote-ipc';

/** Why something with a server did not work, and what is wrong with ssh.exe where that is the reason. */
export function RemoteFault({ code }: { readonly code: FaultCode }) {
  const [failed, setFailed] = useState(false);
  const [version, setVersion] = useState<string | null>(null);
  useEffect(() => {
    setVersion(null);
    if (code !== 'ssh_outdated') return;
    let wanted = true;
    outdatedSshVersion().then(version => { if (wanted) setVersion(version); }, () => { /* The rest of the message says enough. */ });
    return () => { wanted = false; };
  }, [code]);
  return <div className="remote-fault">
    <p role="alert">{serverFaultMessage(code)}{version && ` ${t('지금 버전은 {version}입니다.', 'The one on this PC is {version}.', { version })}`}</p>
    {code === 'ssh_missing' && <button type="button" onClick={() => { setFailed(false); openOptionalFeatures().catch(() => setFailed(true)); }}>
      {t('‘선택적 기능’ 설정 열기', 'Open “Optional features”')}</button>}
    {failed && <p role="alert">{t('Windows 설정을 열지 못했습니다. 설정에서 ‘선택적 기능’을 직접 찾아 여세요.', 'Windows Settings could not be opened. Open Settings and look for “Optional features” yourself.')}</p>}
  </div>;
}
