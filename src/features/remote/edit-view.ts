import { editFaultMessage, isConnectionFault } from '../../shared/fault';
import { locale, t } from '../../shared/i18n';
import type { EditView } from '../../shared/remote-edit-ipc';
import { parseRemotePath, remoteParent } from '../../shared/remote-path';

// What the window says about files on servers that are edited on this PC.

/** What the person can do about an edit that does not go on by itself: connect again, upload it, or answer the question about two versions. */
export type EditProblem = 'connect' | 'upload' | 'ask';

export function problemOf({ state }: EditView): EditProblem | null {
  switch (state.kind) {
    case 'conflict': return 'ask';
    case 'leftover': return 'upload';
    case 'failed': return isConnectionFault(state.code) ? 'connect' : 'upload';
    default: return null;
  }
}

/** When something was uploaded, with the day unless it was today. */
function uploadedAt(time: number, now: number): string {
  const date = new Date(time), isToday = date.toDateString() === new Date(now).toDateString();
  const clock = [date.getHours(), date.getMinutes()].map(part => String(part).padStart(2, '0')).join(':');
  if (isToday) return clock;
  const day = date.toLocaleDateString(locale(), { month: 'short', day: 'numeric' });
  return t('{day} {clock}', '{day}, {clock}', { day, clock });
}

/** Where an edit is, to be read after the name of the file. */
export function stripText({ state, uploadedAtMs, broken }: EditView, now: number): string {
  switch (state.kind) {
    case 'opening': return t('여는 중…', 'opening…');
    case 'uploading': return t('올리는 중…', 'uploading…');
    case 'watching': return uploadedAtMs === null ? t('저장하면 올림', 'uploads when saved') : t('{time} 올림', 'uploaded {time}', { time: uploadedAt(uploadedAtMs, now) });
    case 'failed': {
      const reason = editFaultMessage(state.code);
      return broken && state.code !== 'partly_written' ? t('못 올림: {reason} 서버의 파일은 덜 써진 상태입니다. 저장한 내용은 PC에 있습니다.', 'not uploaded: {reason} The file on the server is incomplete. What you saved is on this PC.', { reason })
        : t('못 올림: {reason} 저장한 내용은 PC에 있습니다.', 'not uploaded: {reason} What you saved is on this PC.', { reason });
    }
    case 'conflict': return state.server ? t('안 올림: 서버 파일이 그사이 바뀌었습니다.', 'not uploaded: The file on the server has changed meanwhile.')
      : t('안 올림: 서버에 이 파일이 없습니다.', 'not uploaded: The file is not on the server any more.');
    case 'leftover': return broken ? t('안 올림: 서버의 파일은 덜 써진 상태입니다. 저장한 내용은 PC에만 있습니다.', 'not uploaded: The file on the server is incomplete. What you saved is only on this PC.')
      : t('안 올림: 저장한 내용이 PC에만 있습니다.', 'not uploaded: What you saved is only on this PC.');
  }
}

export const editServer = ({ path }: EditView): string => parseRemotePath(path)?.server ?? '';
export const editName = ({ path }: EditView): string => path.slice(path.lastIndexOf('/') + 1);
export const editFolder = ({ path }: EditView): string => remoteParent(path) ?? path;
export const editsOn = (edits: readonly EditView[], server: string): readonly EditView[] => edits.filter(edit => editServer(edit) === server);
