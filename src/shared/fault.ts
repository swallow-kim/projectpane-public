import { t } from './i18n';
import { z } from 'zod';
import type { ItemProgram } from './contracts';

export const nativeFaultCodes = ['destination_streams_unsupported', 'unsupported_provider', 'unsafe_reparse_point', 'invalid_request', 'invalid_path', 'invalid_state', 'not_found', 'access_denied', 'io_error', 'resource_limit', 'payload_limit', 'protocol_error', 'worker_unavailable', 'busy', 'destination_exists', 'cancelled', 'timeout', 'stale_request', 'no_association', 'launch_cancelled', 'launch_failed', 'shell_host_exited', 'shell_host_unresponsive', 'shell_host_exits_repeatedly', 'shell_command_interrupted', 'ssh_missing', 'ssh_outdated', 'ssh_config_invalid', 'login_needed', 'auth_failed', 'key_file_missing', 'key_file_exposed', 'host_key_changed', 'host_key_rejected', 'host_not_found', 'host_unreachable', 'host_unsupported', 'sftp_unavailable', 'remote_noise', 'remote_disconnected', 'remote_changed', 'server_changed', 'source_grew', 'not_all_kept', 'part_left', 'partly_written', 'outcome_unknown', 'size_unknown', 'mode_not_restored', 'already_so', 'other_disk', 'link_skipped', 'name_not_allowed', 'name_case_conflict', 'name_not_text', 'link_loop', 'special_file', 'same_file', 'into_itself', 'protected_folder', 'folder_kept', 'newer_data', 'too_large_to_edit', 'program_not_opened'] as const;
export const nativeFaultSchema = z.strictObject({ code: z.enum(nativeFaultCodes) });
export type FaultCode = typeof nativeFaultCodes[number] | 'ipc_error';

const messages = (): Readonly<Record<FaultCode, string>> => ({
  destination_streams_unsupported: t("대상 저장소는 이 항목의 추가 데이터 스트림(ADS)을 보존할 수 없어 복사를 중단했습니다. 해당 항목은 새로 만들지 않았습니다. ADS를 지원하는 대상 저장소를 선택하세요.", "Copy stopped because the destination cannot preserve this item’s alternate data streams (ADS). The item was not created. Choose a destination that supports ADS."),
  unsupported_provider: t("이 저장소는 안전한 복사에 필요한 파일 식별 또는 생성 기능을 지원하지 않습니다.", "This storage does not support the file identification or creation features required for safe copying."),
  unsafe_reparse_point: t("선택한 항목이나 상위 경로에 심볼릭 링크 또는 재분석 지점이 있어 처리하지 않았습니다. 링크를 따라가지 않습니다. 링크가 없는 실제 원본 경로와 대상 폴더를 직접 선택하세요.", "The item or a parent path contains a symbolic link or reparse point. Nothing was processed and links are not followed. Select the actual source and destination paths without links."),
  destination_exists: t("대상에 같은 이름의 항목이 있습니다. 덮어쓰지 않았습니다.", "An item with the same name exists at the destination. Nothing was overwritten."),
  invalid_request: t("조회 요청을 처리할 수 없습니다.", "The listing request could not be processed."),
  invalid_path: t("올바른 절대 경로를 입력하세요.", "Enter a valid absolute path."),
  invalid_state: t("조회 상태를 확인할 수 없습니다. 다시 시도하세요.", "The listing state could not be verified. Try again."),
  not_found: t("폴더를 찾을 수 없습니다. 경로를 확인하세요.", "The folder was not found. Check the path."),
  access_denied: t("이 폴더를 읽을 권한이 없습니다.", "You do not have permission to read this folder."),
  io_error: t("폴더를 읽는 중 오류가 발생했습니다.", "An error occurred while reading the folder."),
  resource_limit: t("조회에 사용할 수 있는 자원 한도에 도달했습니다.", "The resource limit for this listing was reached."),
  payload_limit: t("조회 결과가 전달 가능한 크기를 초과했습니다.", "The listing exceeds the maximum response size."),
  protocol_error: t("조회 응답을 확인할 수 없습니다. 다시 시도하세요.", "The listing response could not be verified. Try again."),
  worker_unavailable: t("폴더 조회 프로세스를 시작할 수 없습니다.", "The folder listing process could not be started."),
  busy: t("이전 조회를 정리하고 있습니다. 잠시 후 다시 시도하세요.", "The previous listing is being cleaned up. Try again shortly."),
  cancelled: t("조회를 취소했습니다.", "The listing was cancelled."),
  timeout: t("폴더가 제한 시간 안에 응답하지 않았습니다.", "The folder did not respond within the time limit."),
  stale_request: t("이미 종료된 조회의 응답입니다.", "This response belongs to a listing that has already ended."),
  no_association: t("이 파일 형식에 연결된 프로그램이 없습니다.", "No app is associated with this file type."),
  launch_cancelled: t("실행을 취소했습니다.", "The launch was cancelled."),
  launch_failed: t("파일을 열지 못했습니다.", "The file could not be opened."),
  shell_host_exited: t('Windows 메뉴를 열지 못했습니다. 설치된 Windows 확장이 오류를 냈습니다. 다시 열면 새로 시작합니다.', 'The Windows menu could not be opened. An installed Windows extension failed. Open it again to start it afresh.'),
  shell_host_unresponsive: t('Windows 확장이 응답하지 않아 Windows 메뉴를 닫았습니다. 다시 열면 새로 시작합니다.', 'A Windows extension stopped responding, so the Windows menu was closed. Open it again to start it afresh.'),
  shell_host_exits_repeatedly: t('Windows 메뉴를 열지 못했습니다. 이번 실행에서 Windows 확장이 여러 번 오류를 냈습니다. 앱 메뉴를 사용하세요.', 'The Windows menu could not be opened. Windows extensions failed several times in this session. Use the app menu.'),
  shell_command_interrupted: t('Windows 메뉴 명령을 처리하는 중 Windows 확장이 종료되었습니다.', 'A Windows extension ended while the Windows menu command was being handled.'),
  ssh_missing: t('이 PC에 OpenSSH 클라이언트가 없습니다. Windows 설정의 ‘선택적 기능’에서 ‘OpenSSH 클라이언트’를 추가한 뒤 다시 연결하세요.', 'The OpenSSH client is not on this PC. Add “OpenSSH Client” under “Optional features” in Windows Settings, then connect again.'),
  // `NEEDED` in platform/ssh/installed.rs. RemoteFault adds the version that is there.
  ssh_outdated: t('이 PC의 OpenSSH가 오래되어 쓸 수 없습니다. 8.6 이상이 필요합니다. Windows를 업데이트하거나 새 OpenSSH를 설치한 뒤 다시 연결하세요.', 'The OpenSSH on this PC is too old. Version 8.6 or newer is needed. Update Windows or install a newer OpenSSH, then connect again.'),
  ssh_config_invalid: t('Windows의 OpenSSH가 SSH 설정 파일(~/.ssh/config)을 받아들이지 않습니다. 터미널에서 ssh로 이 서버에 접속하면 자세한 이유가 나옵니다.', 'The OpenSSH of Windows does not accept the SSH config file (~/.ssh/config). Connect to this server with ssh in a terminal to see why.'),
  login_needed: t('로그인이 필요합니다. 연결을 눌러 로그인하세요.', 'You need to log in. Choose Connect to log in.'),
  auth_failed: t('서버가 로그인을 받아들이지 않았습니다. 사용자 이름, 비밀번호, 키를 확인하세요.', 'The server did not accept the login. Check the user name, the password and the key.'),
  key_file_missing: t('키 파일이 없습니다. 서버 정보에 적은 키 파일의 위치를 확인하세요.', 'The key file is missing. Check its location in the server’s settings.'),
  key_file_exposed: t('이 PC의 다른 사용자도 키 파일을 읽을 수 있어 OpenSSH가 쓰지 않았습니다. 키 파일을 내 사용자 폴더의 .ssh 폴더로 복사해서 그 파일을 쓰세요.', 'OpenSSH did not use the key file because other users of this PC can read it. Copy it to the .ssh folder in your user folder and use that copy.'),
  host_key_changed: t('서버의 지문이 전에 확인한 것과 다릅니다. 다른 컴퓨터가 이 서버인 척할 수 있어 연결하지 않았습니다. 서버 관리자에게 키가 바뀐 것이 맞는지 확인한 뒤 known_hosts 파일에서 이 서버의 줄을 지우세요.', 'The server’s fingerprint is not the one that was confirmed before. Another computer may be posing as this server, so no connection was made. Ask the server’s administrator whether its key has changed, then remove this server’s line from the known_hosts file.'),
  host_key_rejected: t('서버의 지문을 확인하지 않아 연결하지 않았습니다.', 'No connection was made because the server’s fingerprint was not confirmed.'),
  host_not_found: t('서버의 주소를 찾을 수 없습니다. 주소와 네트워크 연결을 확인하세요.', 'The server’s address was not found. Check the address and your network connection.'),
  host_unreachable: t('서버가 응답하지 않습니다. 주소와 포트, 네트워크나 VPN 연결을 확인하세요.', 'The server does not answer. Check the address, the port, and your network or VPN connection.'),
  host_unsupported: t('이 서버는 이 PC의 OpenSSH가 쓰지 않는 오래된 암호 방식만 지원합니다.', 'This server supports only old encryption that the OpenSSH on this PC does not use.'),
  sftp_unavailable: t('로그인했지만 서버가 SFTP를 지원하지 않거나 꺼 두었습니다.', 'The login worked, but the server does not support SFTP or has it turned off.'),
  remote_noise: t('서버가 로그인할 때 글자를 출력해 SFTP를 열 수 없습니다. 서버의 .bashrc 같은 시작 파일에서 글자를 출력하는 줄을 지우거나 터미널에서만 실행되게 하세요.', 'The server prints text at login, so SFTP cannot be opened. In the server’s startup files, such as .bashrc, remove the lines that print text or run them only in a terminal.'),
  remote_disconnected: t('서버와 연결이 끊어졌습니다.', 'The connection to the server was lost.'),
  remote_changed: t('서버에 있는 파일이 그사이 바뀌었습니다.', 'The file on the server has changed in the meantime.'),
  server_changed: t('이 서버의 설정이 그동안 바뀌어 작업하지 않았습니다. 다시 시도하세요.', 'The settings of this server have changed meanwhile, so nothing was done. Try again.'),
  source_grew: t('복사하는 동안 원본이 바뀌었습니다. 사본에는 처음 본 크기까지만 있습니다.', 'The original changed while it was copied. The copy ends where the original ended at first.'),
  not_all_kept: t('내용은 복사했지만 권한이나 수정 시각을 그대로 옮기지 못했습니다. 서버에 있는 사본은 로그인한 계정만 읽을 수 있는 상태일 수 있습니다.', 'The content was copied, but its permissions or its time could not be kept. A copy on a server may be readable only for the account you logged in with.'),
  // Shown under the path of that file. Others with such a name can belong to transfers that go on, and this one can be
  // somebody else's by now.
  part_left: t('쓰다 만 임시 파일이 위 경로에 남아 있을 수 있습니다. 그사이 다른 파일이 그 자리에 있을 수도 있으니, 그곳에 쓰고 있는 다른 전송이 없고 필요 없는 파일인 것을 확인한 뒤에만 지우세요.', 'A temporary file that was not finished may still be at the path above, or something else by now. Delete it only when no other transfer is writing there and you have made sure that nobody needs it.'),
  partly_written: t('원래 파일에 직접 쓰다가 멈춰 서버의 파일이 덜 써진 채 남았습니다. 다시 올려 덮어쓰세요.', 'Writing into the original file stopped halfway, so the file on the server is incomplete. Upload it again and replace it.'),
  outcome_unknown: t('서버의 답을 받지 못해 됐는지 알 수 없습니다. 폴더를 새로 고쳐 확인하세요.', 'No answer came from the server, so it is not known whether this was done. Refresh the folder and check.'),
  size_unknown: t('원본의 크기를 알 수 없어 복사하지 않았습니다.', 'The size of the original is not known, so it was not copied.'),
  mode_not_restored: t('읽기 전용 표시를 풀고 지우려 했지만 끝내지 못했습니다. 파일이 남아 있다면 읽기 전용 표시가 풀려 있을 수 있습니다.', 'Deleting this was not finished after its read-only mark was taken off. If the file is still there, it may not be marked as read-only any more.'),
  already_so: t('이미 이 권한이라 바꾼 것이 없습니다.', 'It has these permissions already, so nothing was changed.'),
  other_disk: t('서버가 옮기지 못했습니다. 대상 폴더가 다른 디스크에 있어서일 수 있습니다. 그러면 복사한 뒤 원래 항목을 지우세요.', 'The server did not move this. The folder may be on another disk there. If so, copy it, and then delete the original.'),
  link_skipped: t('링크라서 복사하지 않았습니다. 링크가 가리키는 원본을 직접 선택하세요.', 'This is a link, so it was not copied. Select what it leads to instead.'),
  name_not_allowed: t('쓸 수 없는 이름이라 처리하지 않았습니다. 이름이 너무 길거나 Windows에서 쓸 수 없는 이름입니다. Windows에서는 ‘:’ 같은 글자, CON 같은 예약된 이름, 끝의 점이나 공백을 쓸 수 없습니다.', 'This was not done because of the name. It is too long, or Windows cannot use it: on Windows a name cannot have characters such as ‘:’, be a reserved one such as CON, or end with a dot or a space.'),
  name_case_conflict: t('대소문자만 다른 이름이 함께 있어 하나만 복사했습니다. Windows는 두 이름을 같은 것으로 봅니다.', 'Another item has the same name except for upper and lower case, so only one of them was copied. To Windows the two names are the same.'),
  name_not_text: t('이름이 UTF-8이 아니어서 이 PC에 같은 이름으로 만들 수 없습니다.', 'The name is not UTF-8, so nothing can have the same name on this PC.'),
  link_loop: t('링크가 자기가 들어 있는 폴더를 가리켜 따라가지 않았습니다.', 'The link leads to a folder that it is in, so it was not followed.'),
  special_file: t('장치나 소켓 같은 특수 파일이라 복사하지 않았습니다.', 'This is a special file, such as a device or a socket, so it was not copied.'),
  same_file: t('원본과 대상이 같은 항목이라 그대로 두었습니다.', 'The source and the destination are the same item, so it was left as it is.'),
  into_itself: t('폴더를 자기 자신이나 그 안의 폴더로 복사하거나 옮길 수 없습니다.', 'A folder cannot be copied or moved into itself or a folder inside it.'),
  protected_folder: t('서버의 맨 위 폴더, 로그인하면 열리는 폴더, 그 위의 폴더는 옮기거나 지울 수 없습니다.', 'The top folder of a server, the folder a login begins in and the folders above it cannot be moved or deleted.'),
  folder_kept: t('안에 지우지 못한 항목이 있어 폴더가 남았습니다.', 'Something in the folder could not be deleted, so the folder is still there.'),
  newer_data: t('저장한 서버 목록은 더 새로운 ProjectPane이 만든 것이라 이 버전에서는 읽을 수 없습니다. ProjectPane을 업데이트하세요.', 'A newer ProjectPane wrote the list of saved servers, so this version cannot read it. Update ProjectPane.'),
  too_large_to_edit: t('100MB가 넘는 파일은 서버에서 바로 열지 않습니다. 이 PC로 내려받은 뒤 여세요.', 'Files of more than 100 MB are not opened from a server. Download it to this PC first.'),
  program_not_opened: t('프로그램은 서버에서 바로 열지 않습니다. 실행하려면 이 PC로 내려받으세요.', 'Programs are not opened from a server. Download it to this PC to run it.'),
  ipc_error: t("앱과 연결하지 못했습니다. 다시 시도하세요.", "Could not connect to the app. Try again."),
});

export function faultMessage(code: FaultCode): string { return messages()[code]; }

/** Why a server was not added, changed or connected. */
export function serverFaultMessage(code: FaultCode): string {
  switch (code) {
    case 'destination_exists': return t('같은 이름의 서버가 이미 있습니다. 다른 이름을 쓰세요. 대소문자는 구분하지 않습니다.', 'There is already a server with this name. Use another one; upper and lower case count as the same.');
    case 'invalid_request':
    case 'invalid_path': return t('입력한 값 중에 쓸 수 없는 것이 있습니다. 주소, 포트, 사용자, 경로를 확인하세요.', 'Something you entered cannot be used. Check the address, the port, the user and the paths.');
    case 'invalid_state': return t('저장한 서버 목록 파일이 손상되어 읽을 수 없습니다. {folder} 폴더의 servers.json을 다른 곳으로 옮긴 뒤, servers.json.bak이 있으면 이름을 servers.json으로 바꾸세요. 그러면 직전 목록으로 돌아갑니다.', 'The file with the saved servers is damaged and cannot be read. In the folder {folder}, move servers.json somewhere else. If there is a servers.json.bak, rename it to servers.json to go back to the previous list.', { folder: '%LOCALAPPDATA%\\com.swallowkim.projectpane\\foundation\\servers-v1' });
    case 'not_found': return t('이 서버가 목록에 없습니다.', 'This server is no longer in the list.');
    case 'timeout': return t('서버가 제한 시간 안에 응답하지 않았습니다.', 'The server did not answer within the time limit.');
    case 'worker_unavailable': return t('서버에 연결하는 프로그램을 시작하지 못했습니다. 앱을 다시 실행해 보세요.', 'The program that connects to servers could not be started. Try restarting the app.');
    case 'payload_limit': return t('서버와 즐겨찾기는 각각 128개까지 저장할 수 있습니다. 쓰지 않는 것을 지운 뒤 다시 시도하세요.', 'Up to 128 servers and 128 favorites can be saved. Remove some that you do not use, then try again.');
    // Neither of these comes from the server.
    case 'io_error':
    case 'access_denied': return t('이 PC에서 문제가 생겨 처리하지 못했습니다. 디스크에 빈 공간이 있는지 확인하고 다시 시도하세요.', 'This could not be done because something went wrong on this PC. Check that the disk has free space, then try again.');
    case 'busy':
    case 'stale_request':
    case 'protocol_error': return t('요청을 처리하지 못했습니다. 잠시 후 다시 시도하세요.', 'The request could not be processed. Try again shortly.');
    default: return faultMessage(code);
  }
}

/** Why something was not done with files on a server, or with one of them. */
export function serverFileFaultMessage(code: FaultCode): string {
  switch (code) {
    case 'not_found': return t('항목이나 폴더를 찾을 수 없습니다. 목록을 새로 고친 뒤 확인하세요.', 'The item or the folder was not found. Refresh the list and check again.');
    case 'access_denied': return t('권한이 없어 처리하지 못했습니다. 파일과 폴더의 권한을 확인하세요.', 'This was not done because permission was denied. Check the permissions of the file and the folder.');
    case 'io_error': return t('읽거나 쓰는 중 오류가 나서 처리하지 못했습니다. 빈 공간이 부족하거나 다른 프로그램이 쓰는 중일 수 있습니다.', 'This was not done because reading or writing failed. There may be no free space, or another program may be using it.');
    case 'unsupported_provider': return t('이 서버에서는 할 수 없는 작업입니다.', 'This cannot be done on this server.');
    case 'invalid_request':
    case 'invalid_path': return t('이 항목에는 할 수 없는 작업입니다.', 'This cannot be done with this item.');
    case 'stale_request': return t('준비한 내용이 바뀌었습니다. 목록을 새로 고친 뒤 다시 시도하세요.', 'What was prepared has changed. Refresh the list and try again.');
    case 'resource_limit':
    case 'payload_limit': return t('항목이 너무 많아 한 번에 처리할 수 없습니다. 나누어 다시 시도하세요.', 'There are too many items to do this at once. Try again with fewer of them.');
    case 'busy': return t('이미 진행 중인 작업이 많습니다. 하나가 끝난 뒤 다시 시도하세요.', 'Many jobs are running already. Try again when one of them has finished.');
    case 'cancelled': return t('취소되어 처리하지 않았습니다.', 'This was not done because it was cancelled.');
    case 'invalid_state':
    case 'protocol_error': return t('서버의 응답을 확인할 수 없어 처리하지 못했습니다. 다시 시도하세요.', 'This was not done because the answer of the server could not be verified. Try again.');
    case 'timeout':
    case 'worker_unavailable': return serverFaultMessage(code);
    default: return faultMessage(code);
  }
}

/** Why an item on a server did not get the name that was typed. */
export function serverNameFaultMessage(code: FaultCode): string {
  switch (code) {
    case 'name_not_allowed': return t('쓸 수 없는 이름입니다. ‘/’와 줄바꿈 같은 제어 문자, 너무 긴 이름은 쓸 수 없습니다. Windows 서버에서는 ‘:’ 같은 글자, CON 같은 이름, 끝의 점이나 공백도 쓸 수 없습니다.', 'This name cannot be used. A name cannot contain ‘/’ or control characters such as line breaks, or be too long. A server with Windows also refuses characters such as ‘:’, names such as CON, and a dot or a space at the end.');
    case 'destination_exists': return t('같은 이름의 항목이 이미 있습니다. 다른 이름을 쓰세요.', 'There is already an item with this name. Use another name.');
    default: return serverFileFaultMessage(code);
  }
}

/** Why what was saved in a file from a server did not get there. */
export function editFaultMessage(code: FaultCode): string {
  switch (code) {
    case 'remote_disconnected': return t('연결이 끊겼습니다.', 'The connection was lost.');
    case 'login_needed': return t('서버에 로그인해야 합니다.', 'You need to log in to the server.');
    case 'not_found': return t('서버에서 이 파일이 있던 폴더를 찾을 수 없습니다.', 'The folder of this file was not found on the server.');
    case 'invalid_request':
    case 'special_file': return t('서버의 그 자리에 파일이 아닌 것이 있습니다.', 'Something that is not a file is in its place on the server.');
    case 'server_changed': return t('파일을 연 뒤에 이 서버의 주소나 사용자가 바뀌었습니다.', 'The address or the user of this server has changed since the file was opened.');
    case 'partly_written': return t('원래 파일에 직접 쓰다가 멈춰 서버의 파일이 덜 써진 상태입니다. 다시 올리면 온전해집니다.', 'Writing into the original file stopped halfway, so the file on the server is incomplete. Uploading it again makes it whole.');
    case 'outcome_unknown': return t('서버의 답을 받지 못해 올라갔는지 알 수 없습니다.', 'No answer came from the server, so it is not known whether it was uploaded.');
    case 'busy': return t('다른 프로그램이 아직 이 파일에 쓰고 있습니다.', 'Another program is still writing to this file.');
    case 'cancelled': return t('올리기를 멈췄습니다.', 'The upload was stopped.');
    default: return serverFileFaultMessage(code);
  }
}

/** Messages for a failed file launch; codes without a launch-specific message fall back to `faultMessage`. */
export function launchFaultMessage(code: FaultCode): string {
  switch (code) {
    case 'no_association': return t("이 파일 형식에 연결된 프로그램이 없습니다.", "No app is associated with this file type.");
    case 'launch_cancelled': return t("실행을 취소했습니다.", "The launch was cancelled.");
    case 'launch_failed':
    case 'io_error': return t("파일을 열지 못했습니다.", "The file could not be opened.");
    case 'not_found': return t("파일을 찾을 수 없습니다. 목록을 새로 고쳐 주세요. 링크라면 가리키는 대상이 없을 수 있습니다.", "The file was not found. Refresh the list. If it is a link, its target may be missing.");
    case 'access_denied': return t("이 파일을 열 권한이 없습니다.", "You do not have permission to open this file.");
    case 'invalid_path': return t("이 항목은 열 수 없습니다.", "This item cannot be opened.");
    case 'busy': return t("앞선 실행 요청을 처리하고 있습니다. 잠시 후 다시 시도하세요.", "An earlier launch is still in progress. Try again shortly.");
    case 'timeout': return t("프로그램 응답을 기다리고 있습니다. 실행은 계속될 수 있습니다.", "Still waiting for the app. The launch may continue.");
    default: return faultMessage(code);
  }
}
/** Why nobody knows which files from servers are edited. What was saved in them stays where it is. */
export function editListFaultMessage(code: FaultCode): string {
  switch (code) {
    case 'invalid_state':
    case 'newer_data': return t('편집하던 파일의 목록을 읽을 수 없습니다. 더 새로운 ProjectPane이 만든 것이면 ProjectPane을 업데이트하세요. 저장한 파일은 이 PC에 그대로 있습니다.', 'The list of edited files cannot be read. If a newer ProjectPane wrote it, update ProjectPane. What you saved is still on this PC.');
    default: return t('편집하던 파일의 목록을 읽지 못했습니다. 잠시 후 다시 여세요. 저장한 파일은 이 PC에 그대로 있습니다.', 'The list of edited files could not be read. Open it again in a moment. What you saved is still on this PC.');
  }
}
/** Why something in a folder on a server did not open. */
export function remoteLaunchFaultMessage(code: FaultCode): string {
  switch (code) {
    case 'invalid_path': return t('경로로 쓸 수 없는 이름이라 열 수 없습니다.', 'This cannot be opened, because its name cannot be part of a path.');
    case 'name_not_allowed': return t('Windows에서 쓸 수 없는 이름이라 이 PC에서 열 수 없습니다.', 'This cannot be opened on this PC, because Windows cannot use its name.');
    case 'special_file': return t('장치나 소켓 같은 특수 파일이라 열 수 없습니다.', 'This is a special file, such as a device or a socket, so it cannot be opened.');
    case 'size_unknown': return t('파일의 크기를 알 수 없어 열지 않았습니다.', 'The size of the file is not known, so it was not opened.');
    case 'remote_changed': return t('여는 동안 서버에 있는 파일이 바뀌었습니다. 다시 여세요.', 'The file on the server changed while it was opened. Open it again.');
    case 'resource_limit': return t('서버 파일은 한 번에 100개까지 편집할 수 있습니다. 편집 목록에서 다 쓴 파일을 끝낸 뒤 다시 여세요.', 'Up to 100 files on servers can be edited at once. End some that you do not need any more in the list of edits, then open it again.');
    case 'invalid_state':
    case 'newer_data': return editListFaultMessage(code);
    case 'timeout':
    case 'worker_unavailable': return serverFaultMessage(code);
    default: return launchFaultMessage(code);
  }
}
/** Why the current folder did not open in the chosen program. */
export function folderLaunchFaultMessage(code: FaultCode): string {
  switch (code) {
    case 'launch_cancelled':
    case 'busy':
    case 'timeout': return launchFaultMessage(code);
    case 'not_found': return t("폴더나 실행할 프로그램을 찾을 수 없습니다. 목록을 새로 고쳐 폴더가 있는지 확인하세요.", "The folder or the program was not found. Refresh the list to check that the folder still exists.");
    case 'access_denied': return t("이 폴더를 열 권한이 없거나 프로그램 실행이 차단되었습니다.", "You do not have permission to open this folder, or the program is blocked.");
    default: return t("이 폴더를 열지 못했습니다.", "This folder could not be opened.");
  }
}
/** Why a terminal for a server did not open. */
export function terminalFaultMessage(code: FaultCode): string {
  switch (code) {
    case 'launch_cancelled':
    case 'busy':
    case 'timeout': return launchFaultMessage(code);
    case 'not_found':
    case 'ssh_missing':
    case 'ssh_outdated':
    case 'newer_data':
    case 'invalid_state': return serverFaultMessage(code);
    case 'resource_limit': return t('폴더의 경로가 너무 길어 터미널을 열 수 없습니다.', 'The path of the folder is too long to open a terminal in it.');
    default: return t('터미널을 열지 못했습니다.', 'The terminal could not be opened.');
  }
}
/** Why the selected items did not open in `program`. */
export function itemsLaunchFaultMessage(code: FaultCode, program: ItemProgram): string {
  if (code === 'invalid_request' && program === 'visual_studio') return t("Visual Studio는 폴더를 하나씩만 열 수 있습니다.", "Visual Studio can open only one folder at a time.");
  switch (code) {
    case 'launch_cancelled':
    case 'busy':
    case 'timeout': return launchFaultMessage(code);
    case 'not_found': return t("항목이나 실행할 프로그램을 찾을 수 없습니다. 목록을 새로 고쳐 항목이 있는지 확인하세요.", "The item or the program was not found. Refresh the list to check that the item still exists.");
    case 'access_denied': return t("선택한 항목을 열 권한이 없거나 프로그램 실행이 차단되었습니다.", "You do not have permission to open the selected items, or the program is blocked.");
    case 'payload_limit':
    case 'resource_limit': return t("선택한 항목이 많아 한 번에 열 수 없습니다. 선택을 줄여 다시 시도하세요.", "Too many items are selected to open at once. Select fewer items and try again.");
    default: return t("선택한 항목을 열지 못했습니다.", "The selected items could not be opened.");
  }
}
const CONNECTION_FAULTS: ReadonlySet<FaultCode> = new Set(['ssh_missing', 'ssh_outdated', 'ssh_config_invalid', 'login_needed', 'auth_failed', 'key_file_missing', 'key_file_exposed',
  'host_key_changed', 'host_key_rejected', 'host_not_found', 'host_unreachable', 'host_unsupported', 'sftp_unavailable', 'remote_noise', 'remote_disconnected', 'worker_unavailable', 'timeout', 'cancelled']);
/** For a folder on a server: nobody has looked at it, so it says nothing about the folder. */
export const isConnectionFault = (code: FaultCode): boolean => CONNECTION_FAULTS.has(code);

export function isRetryable(code: FaultCode): boolean {
  return code !== 'invalid_request' && code !== 'invalid_path' && code !== 'cancelled' && code !== 'stale_request';
}

export class IpcFault extends Error {
  constructor(readonly code: FaultCode) {
    super(faultMessage(code));
    this.name = 'IpcFault';
  }
}

export function toFaultCode(error: unknown): FaultCode {
  if (error instanceof IpcFault) return error.code;
  const parsed = nativeFaultSchema.safeParse(error);
  return parsed.success ? parsed.data.code : 'ipc_error';
}
