import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setLanguage } from './i18n';
import { faultMessage, folderLaunchFaultMessage, itemsLaunchFaultMessage, launchFaultMessage, nativeFaultSchema, type FaultCode } from './fault';

const launchMessages: readonly (readonly [FaultCode, string, string])[] = [
  ['no_association', '이 파일 형식에 연결된 프로그램이 없습니다.', 'No app is associated with this file type.'],
  ['launch_cancelled', '실행을 취소했습니다.', 'The launch was cancelled.'],
  ['launch_failed', '파일을 열지 못했습니다.', 'The file could not be opened.'],
  ['io_error', '파일을 열지 못했습니다.', 'The file could not be opened.'],
  ['not_found', '파일을 찾을 수 없습니다. 목록을 새로 고쳐 주세요. 링크라면 가리키는 대상이 없을 수 있습니다.', 'The file was not found. Refresh the list. If it is a link, its target may be missing.'],
  ['access_denied', '이 파일을 열 권한이 없습니다.', 'You do not have permission to open this file.'],
  ['invalid_path', '이 항목은 열 수 없습니다.', 'This item cannot be opened.'],
  ['busy', '앞선 실행 요청을 처리하고 있습니다. 잠시 후 다시 시도하세요.', 'An earlier launch is still in progress. Try again shortly.'],
  ['timeout', '프로그램 응답을 기다리고 있습니다. 실행은 계속될 수 있습니다.', 'Still waiting for the app. The launch may continue.'],
];

beforeEach(() => { vi.stubGlobal('localStorage', { setItem: vi.fn(), getItem: vi.fn(() => null) }); setLanguage('ko'); });
afterEach(() => { setLanguage('ko'); vi.unstubAllGlobals(); });

describe('launch fault messages', () => {
  it.each(launchMessages)('explains %s in Korean and English', (code, ko, en) => {
    expect(launchFaultMessage(code)).toBe(ko);
    setLanguage('en');
    expect(launchFaultMessage(code)).toBe(en);
  });

  it('explains why Visual Studio refused a selection, and only Visual Studio', () => {
    expect(itemsLaunchFaultMessage('invalid_request', 'visual_studio')).toBe('Visual Studio는 폴더를 하나씩만 열 수 있습니다.');
    expect(itemsLaunchFaultMessage('invalid_request', 'vscode')).toBe('선택한 항목을 열지 못했습니다.');
    expect(itemsLaunchFaultMessage('resource_limit', 'vscode')).toContain('선택을 줄여');
    setLanguage('en');
    expect(itemsLaunchFaultMessage('invalid_request', 'visual_studio')).toBe('Visual Studio can open only one folder at a time.');
  });

  it('says that the user declined to run the program', () => {
    expect(folderLaunchFaultMessage('launch_cancelled')).toBe('실행을 취소했습니다.');
    expect(itemsLaunchFaultMessage('launch_cancelled', 'vscode')).toBe('실행을 취소했습니다.');
  });

  it('falls back to the general message for codes without a launch message', () => {
    expect(launchFaultMessage('worker_unavailable')).toBe(faultMessage('worker_unavailable'));
    setLanguage('en');
    expect(launchFaultMessage('ipc_error')).toBe(faultMessage('ipc_error'));
  });

  it('accepts the three launch codes from the core with the same general messages', () => {
    for (const [code, ko, en] of launchMessages.slice(0, 3)) {
      expect(nativeFaultSchema.parse({ code })).toEqual({ code });
      setLanguage('ko');
      expect(faultMessage(code)).toBe(ko);
      setLanguage('en');
      expect(faultMessage(code)).toBe(en);
    }
  });

  it('shell host faults have their own messages', () => {
    const expected: readonly (readonly [FaultCode, string, string])[] = [
      ['shell_host_exited', 'Windows 메뉴를 열지 못했습니다. 설치된 Windows 확장이 오류를 냈습니다. 다시 열면 새로 시작합니다.', 'The Windows menu could not be opened. An installed Windows extension failed. Open it again to start it afresh.'],
      ['shell_host_unresponsive', 'Windows 확장이 응답하지 않아 Windows 메뉴를 닫았습니다. 다시 열면 새로 시작합니다.', 'A Windows extension stopped responding, so the Windows menu was closed. Open it again to start it afresh.'],
      ['shell_host_exits_repeatedly', 'Windows 메뉴를 열지 못했습니다. 이번 실행에서 Windows 확장이 여러 번 오류를 냈습니다. 앱 메뉴를 사용하세요.', 'The Windows menu could not be opened. Windows extensions failed several times in this session. Use the app menu.'],
      ['shell_command_interrupted', 'Windows 메뉴 명령을 처리하는 중 Windows 확장이 종료되었습니다.', 'A Windows extension ended while the Windows menu command was being handled.'],
    ];
    for (const [code, ko, en] of expected) {
      expect(nativeFaultSchema.parse({ code })).toEqual({ code });
      setLanguage('ko');
      expect(faultMessage(code)).toBe(ko);
      expect(faultMessage(code)).not.toContain('폴더 조회 프로세스');
      setLanguage('en');
      expect(faultMessage(code)).toBe(en);
    }
  });
});
