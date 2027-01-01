import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setLanguage } from './i18n';
import { editFaultMessage, editListFaultMessage, faultMessage, folderLaunchFaultMessage, serverFileFaultMessage, serverNameFaultMessage, itemsLaunchFaultMessage, launchFaultMessage, nativeFaultSchema, remoteLaunchFaultMessage, serverFaultMessage, terminalFaultMessage, type FaultCode } from './fault';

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

describe('server fault messages', () => {
  const codes = ['ssh_missing', 'ssh_outdated', 'ssh_config_invalid', 'login_needed', 'auth_failed', 'key_file_missing', 'key_file_exposed', 'host_key_changed', 'host_key_rejected', 'host_not_found', 'host_unreachable', 'host_unsupported', 'sftp_unavailable', 'remote_noise', 'remote_disconnected', 'remote_changed', 'server_changed', 'source_grew', 'not_all_kept', 'part_left', 'partly_written',
    'outcome_unknown', 'size_unknown', 'mode_not_restored', 'already_so', 'other_disk', 'link_skipped', 'name_not_allowed', 'name_case_conflict', 'name_not_text', 'link_loop', 'special_file', 'same_file', 'into_itself', 'protected_folder', 'folder_kept', 'newer_data', 'too_large_to_edit', 'program_not_opened'] as const;

  it.each(codes)('takes %s from the core and says something of its own in both languages', code => {
    expect(nativeFaultSchema.parse({ code })).toEqual({ code });
    const korean = faultMessage(code);
    setLanguage('en');
    const english = faultMessage(code);
    expect(korean).toMatch(/[가-힣]/);
    expect(english).not.toMatch(/[가-힣]/);
    // Nothing about listing a folder on this PC.
    for (const text of [korean, english]) expect(text).not.toMatch(/폴더 조회|listing/);
    expect(codes.filter(other => faultMessage(other) === english)).toEqual([code]);
  });

  it('tells what to do about the ones a person can do something about', () => {
    expect(faultMessage('ssh_missing')).toContain('선택적 기능');
    expect(faultMessage('ssh_outdated')).toMatch(/8\.6 이상.*Windows를 업데이트.*OpenSSH를 설치/);
    // Rights that a file inherits cannot simply be taken away, but a copy in that folder has the right ones.
    expect(faultMessage('key_file_exposed')).toContain('.ssh 폴더로 복사');
    expect(faultMessage('host_key_changed')).toContain('known_hosts');
    expect(faultMessage('remote_noise')).toContain('서버가 로그인할 때 글자를 출력해 SFTP를 열 수 없습니다');
    expect(faultMessage('newer_data')).toContain('업데이트');
  });
});

describe('messages for adding and changing a server', () => {
  const aboutServers = ['destination_exists', 'invalid_request', 'invalid_path', 'invalid_state', 'not_found', 'timeout', 'worker_unavailable', 'payload_limit'] as const;
  const aboutThisPc = ['io_error', 'access_denied', 'busy', 'stale_request', 'protocol_error'] as const;

  it('speaks of the server, not of a folder', () => {
    for (const code of [...aboutServers, ...aboutThisPc]) expect(serverFaultMessage(code), code).not.toBe(faultMessage(code));
    for (const code of aboutServers) expect(serverFaultMessage(code), code).toMatch(/서버|주소/);
    expect(serverFaultMessage('destination_exists')).toBe('같은 이름의 서버가 이미 있습니다. 다른 이름을 쓰세요. 대소문자는 구분하지 않습니다.');
    expect(serverFaultMessage('auth_failed')).toBe(faultMessage('auth_failed'));
    setLanguage('en');
    for (const code of aboutServers) expect(serverFaultMessage(code), code).toMatch(/server|address/i);
  });

  it('does not blame the server for what fails on this PC', () => {
    for (const code of aboutThisPc) expect(serverFaultMessage(code), code).not.toMatch(/서버|폴더/);
    for (const code of ['io_error', 'access_denied'] as const) expect(serverFaultMessage(code)).toContain('이 PC');
    expect(serverFaultMessage('payload_limit')).toContain('128');
    setLanguage('en');
    for (const code of aboutThisPc) expect(serverFaultMessage(code), code).not.toMatch(/server|folder/i);
  });

  it('keeps the damaged file when it tells how to get the list back', () => {
    const text = serverFaultMessage('invalid_state');
    expect(text).toContain('%LOCALAPPDATA%\\com.swallowkim.projectpane\\foundation\\servers-v1');
    expect(text.indexOf('옮')).toBeGreaterThan(-1);
    expect(text.indexOf('옮')).toBeLessThan(text.indexOf('servers.json.bak'));
  });
});

describe('messages for files on servers', () => {
  const ownWords = ['invalid_request', 'invalid_path', 'invalid_state', 'not_found', 'access_denied', 'io_error', 'resource_limit', 'payload_limit', 'protocol_error', 'worker_unavailable',
    'busy', 'cancelled', 'timeout', 'stale_request', 'unsupported_provider'] as const;

  it('speak of the files and not of a folder that was listed', () => {
    for (const code of ownWords) {
      expect(serverFileFaultMessage(code), code).not.toBe(faultMessage(code));
      expect(serverFileFaultMessage(code), code).not.toMatch(/조회/);
    }
    // A connection that fails has the same reasons as ever.
    for (const code of ['login_needed', 'remote_disconnected', 'host_key_changed', 'destination_exists', 'partly_written'] as const) expect(serverFileFaultMessage(code), code).toBe(faultMessage(code));
    setLanguage('en');
    for (const code of ownWords) expect(serverFileFaultMessage(code), code).not.toMatch(/listing|[가-힣]/);
  });

  it('tell what is left when a file was not finished, on a server or on this PC', () => {
    // Another transfer can be writing a file with such a name just now, so it is only about the one that is shown.
    // That one can be somebody else's by now: the app has left it because it was not certain.
    expect(serverFileFaultMessage('part_left')).toBe('쓰다 만 임시 파일이 위 경로에 남아 있을 수 있습니다. 그사이 다른 파일이 그 자리에 있을 수도 있으니, 그곳에 쓰고 있는 다른 전송이 없고 필요 없는 파일인 것을 확인한 뒤에만 지우세요.');
    expect(serverFileFaultMessage('partly_written')).toContain('덜 써진 채');
    setLanguage('en');
    expect(serverFileFaultMessage('part_left')).toMatch(/may still be at the path above.*something else.*only when no other transfer is writing there.*nobody needs it/);
  });

  it('say what a copy is short of when it was made all the same', () => {
    expect(serverFileFaultMessage('source_grew')).toBe('복사하는 동안 원본이 바뀌었습니다. 사본에는 처음 본 크기까지만 있습니다.');
    // It stays closed to others when it is not known who may read the original.
    expect(serverFileFaultMessage('not_all_kept')).toBe('내용은 복사했지만 권한이나 수정 시각을 그대로 옮기지 못했습니다. 서버에 있는 사본은 로그인한 계정만 읽을 수 있는 상태일 수 있습니다.');
    setLanguage('en');
    expect(serverFileFaultMessage('not_all_kept')).toMatch(/could not be kept.*on a server.*only.*the account you logged in with/);
  });

  it('do not take silence for a refusal when a folder was to be made or something was to get another name', () => {
    for (const message of [serverFileFaultMessage, serverNameFaultMessage]) expect(message('outcome_unknown')).toBe('서버의 답을 받지 못해 됐는지 알 수 없습니다. 폴더를 새로 고쳐 확인하세요.');
    setLanguage('en');
    expect(serverNameFaultMessage('outcome_unknown')).toBe('No answer came from the server, so it is not known whether this was done. Refresh the folder and check.');
  });

  it('tell what was left as it is, and what is not as it was', () => {
    expect(serverFileFaultMessage('size_unknown')).toBe('원본의 크기를 알 수 없어 복사하지 않았습니다.');
    expect(serverFileFaultMessage('mode_not_restored')).toBe('읽기 전용 표시를 풀고 지우려 했지만 끝내지 못했습니다. 파일이 남아 있다면 읽기 전용 표시가 풀려 있을 수 있습니다.');
    expect(serverFileFaultMessage('already_so')).toBe('이미 이 권한이라 바꾼 것이 없습니다.');
    expect(serverFileFaultMessage('other_disk')).toBe('서버가 옮기지 못했습니다. 대상 폴더가 다른 디스크에 있어서일 수 있습니다. 그러면 복사한 뒤 원래 항목을 지우세요.');
    setLanguage('en');
    expect(serverFileFaultMessage('size_unknown')).toBe('The size of the original is not known, so it was not copied.');
    expect(serverFileFaultMessage('mode_not_restored')).toBe('Deleting this was not finished after its read-only mark was taken off. If the file is still there, it may not be marked as read-only any more.');
    expect(serverFileFaultMessage('already_so')).toBe('It has these permissions already, so nothing was changed.');
    expect(serverFileFaultMessage('other_disk')).toBe('The server did not move this. The folder may be on another disk there. If so, copy it, and then delete the original.');
  });

  it('speak of the name when one was typed', () => {
    expect(serverNameFaultMessage('name_not_allowed')).toBe('쓸 수 없는 이름입니다. ‘/’와 줄바꿈 같은 제어 문자, 너무 긴 이름은 쓸 수 없습니다. Windows 서버에서는 ‘:’ 같은 글자, CON 같은 이름, 끝의 점이나 공백도 쓸 수 없습니다.');
    expect(serverNameFaultMessage('destination_exists')).toBe('같은 이름의 항목이 이미 있습니다. 다른 이름을 쓰세요.');
    for (const code of ['access_denied', 'remote_disconnected', 'not_found'] as const) expect(serverNameFaultMessage(code)).toBe(serverFileFaultMessage(code));
    setLanguage('en');
    for (const code of ['name_not_allowed', 'destination_exists'] as const) expect(serverNameFaultMessage(code)).not.toMatch(/[가-힣]/);
  });

  it('do not say which of the two places refused, as the core does not tell', () => {
    for (const code of ['io_error', 'access_denied', 'not_found'] as const) expect(serverFileFaultMessage(code), code).not.toMatch(/이 PC|서버가/);
    expect(serverFileFaultMessage('name_not_allowed')).not.toContain('받는 쪽');
  });

  it('name all that can be wrong with the name of an item', () => {
    for (const part of ['너무 길', '‘:’', 'CON', '끝의 점이나 공백']) expect(serverFileFaultMessage('name_not_allowed')).toContain(part);
    setLanguage('en');
    for (const part of ['too long', '‘:’', 'CON', 'end with a dot or a space']) expect(serverFileFaultMessage('name_not_allowed')).toContain(part);
  });
});

describe('messages for a file that is edited and was not uploaded', () => {
  it('speak of the upload', () => {
    expect(editFaultMessage('remote_disconnected')).toBe('연결이 끊겼습니다.');
    expect(editFaultMessage('server_changed')).toBe('파일을 연 뒤에 이 서버의 주소나 사용자가 바뀌었습니다.');
    expect(editFaultMessage('partly_written')).toContain('덜 써진');
    expect(editFaultMessage('partly_written')).toContain('다시 올리');
    // Nothing there is called Connect.
    expect(editFaultMessage('login_needed')).toBe('서버에 로그인해야 합니다.');
    for (const code of ['access_denied', 'host_unreachable', 'timeout'] as const) expect(editFaultMessage(code), code).toBe(serverFileFaultMessage(code));
    expect(editFaultMessage('not_found')).toContain('이 파일이 있던 폴더');
    for (const code of ['invalid_request', 'special_file'] as const) expect(editFaultMessage(code), code).toContain('파일이 아닌 것');
    expect(editFaultMessage('outcome_unknown')).toContain('올라갔는지 알 수 없습니다');
    expect(editFaultMessage('busy')).toContain('아직 이 파일에 쓰고 있습니다');
    expect(editFaultMessage('cancelled')).toBe('올리기를 멈췄습니다.');
    setLanguage('en');
    for (const code of ['remote_disconnected', 'server_changed', 'partly_written', 'outcome_unknown', 'not_found', 'invalid_request', 'cancelled'] as const) expect(editFaultMessage(code), code).not.toMatch(/listing|[가-힣]/);
  });

  it('say that nothing is lost when the list of these files cannot be read', () => {
    for (const code of ['newer_data', 'invalid_state', 'io_error'] as const) expect(editListFaultMessage(code), code).toContain('저장한 파일은 이 PC에 그대로 있습니다');
    expect(editListFaultMessage('newer_data')).toContain('업데이트');
    expect(editListFaultMessage('io_error')).not.toContain('업데이트');
    setLanguage('en');
    for (const code of ['newer_data', 'io_error'] as const) expect(editListFaultMessage(code), code).not.toMatch(/[가-힣]/);
  });
});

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

  it('says why something on a server did not open', () => {
    const texts = (['invalid_path', 'timeout', 'worker_unavailable', 'not_found', 'access_denied', 'login_needed', 'launch_failed'] as const).map(remoteLaunchFaultMessage);
    expect(texts).toEqual(['경로로 쓸 수 없는 이름이라 열 수 없습니다.', serverFaultMessage('timeout'), serverFaultMessage('worker_unavailable'),
      launchFaultMessage('not_found'), launchFaultMessage('access_denied'), faultMessage('login_needed'), launchFaultMessage('launch_failed')]);
    setLanguage('en');
    expect(remoteLaunchFaultMessage('invalid_path')).toBe('This cannot be opened, because its name cannot be part of a path.');
  });

  it('says what to do with a file on a server that is not opened here', () => {
    for (const code of ['too_large_to_edit', 'program_not_opened'] as const) expect(remoteLaunchFaultMessage(code), code).toContain('내려받');
    // What the same codes mean for a copy or for the list of servers would be wrong here.
    const own = ['name_not_allowed', 'special_file', 'resource_limit', 'remote_changed', 'size_unknown', 'newer_data', 'invalid_state', 'io_error'] as const;
    for (const code of own) {
      expect(remoteLaunchFaultMessage(code), code).not.toBe(faultMessage(code));
      expect(remoteLaunchFaultMessage(code), code).not.toMatch(/복사|서버 목록|조회/);
    }
    expect(remoteLaunchFaultMessage('resource_limit')).toContain('100개');
    setLanguage('en');
    for (const code of ['too_large_to_edit', 'program_not_opened'] as const) expect(remoteLaunchFaultMessage(code), code).toMatch(/download/i);
    for (const code of own) expect(remoteLaunchFaultMessage(code), code).not.toMatch(/copied|saved servers|listing|[가-힣]/);
  });

  it('says why a terminal for a server did not open', () => {
    const texts = (['not_found', 'resource_limit', 'ssh_missing', 'launch_cancelled', 'launch_failed', 'io_error'] as const).map(terminalFaultMessage);
    expect(texts).toEqual(['이 서버가 목록에 없습니다.', '폴더의 경로가 너무 길어 터미널을 열 수 없습니다.', faultMessage('ssh_missing'), '실행을 취소했습니다.', '터미널을 열지 못했습니다.', '터미널을 열지 못했습니다.']);
    setLanguage('en');
    expect(terminalFaultMessage('launch_failed')).toBe('The terminal could not be opened.');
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
