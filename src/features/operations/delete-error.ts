import { t } from '../../shared/i18n';
import { toFaultCode } from '../../shared/fault';

/** A refused delete, in the delete flow's own terms: its limits are open selections and jobs, its results live in the job tray. */
export function deleteErrorText(error: unknown): string {
  switch (toFaultCode(error)) {
    case 'busy': return t("다른 복사·삭제 작업이 진행 중입니다. 끝난 뒤 다시 시도하세요.", "Another copy or delete job is running. Try again when it finishes.");
    case 'resource_limit': case 'payload_limit': return t("대기 중인 선택이나 작업이 너무 많습니다. 다른 복사·삭제 창을 닫거나 진행 중인 작업이 끝난 뒤 다시 시도하세요.", "Too many selections or jobs are pending. Close other copy or delete dialogs, or wait for running jobs to finish, then try again.");
    case 'stale_request': return t("선택한 항목이 바뀌었습니다. 목록을 새로 고친 뒤 다시 선택하세요.", "The selected items have changed. Refresh the list and select them again.");
    case 'invalid_request': case 'invalid_path': return t("선택한 항목을 삭제할 수 없습니다. 링크나 드라이브 루트가 들어 있거나 목록이 바뀌었을 수 있습니다. 목록을 새로 고친 뒤 다시 선택하세요.", "The selected items cannot be deleted. The selection may include a link or a drive root, or the list may have changed. Refresh the list and select again.");
    default: return t("삭제를 시작하지 못했습니다. 위쪽의 복사·삭제 작업에서 상태를 확인하세요.", "The delete could not be started. Check Copy and delete jobs at the top.");
  }
}
