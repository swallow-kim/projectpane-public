import { t } from '../../shared/i18n';
// Exact Shell COPYENGINE HRESULT values and the delete engine's own outcomes;
// retain the original code in the report.
/** `kind` is the delete job's kind, when the outcome comes from one; a permanent delete never involves the Recycle Bin. */
export function nativeResultReason(hresult: number, kind?: 'copy' | 'recycle' | 'delete'): string | null {
  switch (hresult >>> 0) {
    case 0x80070070: case 0x80070027: return t("대상 저장 장치의 여유 공간이 부족합니다. 공간을 확보한 뒤 원본과 대상의 부분 결과를 확인하세요.", "The destination storage is full. Free up space, then check the source and any partial output.");
    case 0x80070005: return t("파일이나 폴더에 접근할 권한이 없습니다. 원본과 대상의 접근 권한을 확인하세요.", "Access to the file or folder was denied. Check source and destination permissions.");
    case 0x80070020: case 0x80070021: return t("파일을 다른 앱에서 사용 중입니다. 해당 앱에서 파일을 닫은 뒤 결과를 확인하세요.", "Another app is using the file. Close it in that app, then check the results.");
    case 0x80270027: return t("원본 파일을 다른 앱이 사용 중입니다. 해당 앱에서 파일을 닫은 뒤 다시 시도하세요.", "Another app is using the source file. Close it in that app before trying again.");
    case 0x80270028: return t("대상 파일을 다른 앱이 사용 중입니다. 해당 앱에서 파일을 닫은 뒤 다시 시도하세요.", "Another app is using the destination file. Close it in that app before trying again.");
    case 0x80270021: return t("원본에 접근할 권한이 없습니다. 원본의 접근 권한을 확인하세요.", "Access to the source was denied. Check its permissions.");
    case 0x80270022: return t("대상에 접근할 권한이 없습니다. 대상 폴더의 접근 권한을 확인하세요.", "Access to the destination was denied. Check the destination folder permissions.");
    case 0x80270023: return t("원본 경로를 찾을 수 없습니다. 목록을 새로 고친 뒤 확인하세요.", "The source path was not found. Refresh the list and check again.");
    case 0x80270024: return t("대상 경로를 찾을 수 없습니다. 대상 폴더를 확인하세요.", "The destination path was not found. Check the destination folder.");
    case 0x80270032: case 0x80270033: return t("대상 저장 장치의 여유 공간이 부족합니다. 공간을 확보하고 원본과 대상의 상태를 확인하세요.", "The destination storage is full. Free up space and check the source and destination.");
    case 0x8027000d: return t("파일 크기가 대상 저장 장치에서 지원하는 한도를 넘었습니다.", "The file exceeds the size limit supported by the destination storage.");
    case 0x8027003f: return t("읽기 전용 항목이라 변경하지 못했습니다. 항목의 속성을 확인하세요.", "The item is read-only and could not be changed. Check its properties.");
    case 0x80004005: return t("알 수 없는 오류로 처리하지 못했습니다. 원본과 대상의 경로·권한·연결 상태를 확인하세요.", "The item could not be processed because of an unknown error. Check the source and destination paths, permissions and connection.");
    case 0x80004004: return t("작업이 취소되었거나 앞선 항목의 실패로 멈춰 이 항목을 끝내지 못했습니다. 대상에 부분 결과가 남았는지 확인하세요.", "The job was cancelled or stopped after an earlier item failed, so this item was not finished. Check the destination for partial output.");
    case 0x80000000: return t("작업이 끝나기 전에 중단되어 이 항목의 결과를 확인하지 못했습니다. 원본과 대상을 확인하세요. 자동으로 다시 복사하지 않습니다.", "The job stopped before this item's result was recorded. Check the source and destination. Nothing is copied again automatically.");
    case 0x8000000c: return t("확인한 뒤 원본이 바뀌어 복사하지 않았습니다. 목록을 새로 고친 뒤 원본을 확인하고 다시 복사하세요.", "The source changed after it was checked, so it was not copied. Refresh the list, check the source and copy again.");
    case 0x80070050: case 0x800700b7: return t("대상에 같은 이름의 항목이 있어 이 항목을 만들지 않았습니다. 기존 항목은 변경하지 않았습니다.", "An item with the same name exists at the destination, so this item was not created. The existing item was not changed.");
    case 0x800704d3: return t("복사가 취소되어 이 항목을 끝내지 못했습니다. 대상에 부분 결과가 남았는지 확인하세요.", "The copy was cancelled before this item finished. Check the destination for partial output.");
    case 0x80070002: case 0x80070003: return t("원본이나 대상 경로를 찾을 수 없습니다. 목록을 새로 고친 뒤 확인하세요.", "The source or destination path was not found. Refresh the list and check again.");
    case 0x800700ce: return t("경로나 이름이 너무 깁니다. 대상 경로를 짧게 하거나 이름을 줄인 뒤 다시 시도하세요.", "The path or name is too long. Shorten the destination path or the name, then try again.");
    case 0x8007007b: return t("이름이나 경로 형식이 대상에서 허용되지 않습니다. 이름을 확인하세요.", "The destination does not allow this name or path format. Check the name.");
    case 0x80070004: case 0x800705aa: return t("열린 파일 수나 시스템 자원이 부족합니다. 다른 작업을 정리하거나 나누어 복사하세요.", "Too many open files or not enough system resources. Close other work or copy in smaller parts.");
    case 0x80070032: return kind === 'delete'
      ? t("이 대상은 지원하지 않습니다. 링크, 드라이브 루트, 휴지통 안의 항목은 영구 삭제할 수 없습니다.", "This item is not supported. Links, drive roots and items inside the Recycle Bin cannot be deleted permanently.")
      : t("이 대상은 지원하지 않습니다. 링크, 드라이브 루트, 휴지통 안의 항목, 휴지통이 없는 드라이브, 링크가 든 폴더는 휴지통으로 보낼 수 없습니다.", "This item is not supported. Links, drive roots, items inside the Recycle Bin, drives without a Recycle Bin and folders that contain links cannot be sent to the Recycle Bin.");
    case 0x800703ee: return t("선택한 뒤 다른 항목으로 바뀌어 건드리지 않았습니다.", "The item changed after it was selected, so it was left alone.");
    case 0x800704c7: return t("취소되어 처리하지 않았습니다.", "Cancelled before this item was processed.");
    case 0x80070091: return t("안에 지우지 못한 항목이 남아 폴더를 지우지 않았습니다.", "The folder was kept because some items inside could not be deleted.");
    default: return null;
  }
}

export function nativeResultCode(hresult: number): string {
  return `0x${(hresult >>> 0).toString(16).padStart(8, '0')}`;
}
