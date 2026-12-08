import { expect, it } from 'vitest';
import { nativeResultCode, nativeResultReason } from './native-result';

it('explains Win32 disk-full, access and sharing failures while retaining signed HRESULT bits', () => {
  for (const code of [0x80070070, 0x80070027]) {
    expect(nativeResultReason(code | 0)).toContain('여유 공간이 부족');
    expect(nativeResultCode(code | 0)).toBe(`0x${code.toString(16)}`);
  }
  expect(nativeResultReason(0x80070005 | 0)).toContain('접근할 권한이 없습니다');
  for (const code of [0x80070020, 0x80070021]) expect(nativeResultReason(code | 0)).toContain('다른 앱에서 사용 중');
});

it('explains the observed signed native sharing HRESULT without losing its bits', () => {
  expect(nativeResultCode(-2144927705)).toBe('0x80270027');
  expect(nativeResultReason(-2144927705)).toContain('원본 파일을 다른 앱이 사용 중입니다');
});

it('explains stop, unknown-recovery and CopyFile2 codes with signed bits', () => {
  expect(nativeResultReason(-2147483648)).toContain('결과를 확인하지 못했습니다');
  expect(nativeResultReason(0x80004004 | 0)).toContain('취소되었거나');
  expect(nativeResultReason(0x8000000c | 0)).toContain('원본이 바뀌어');
  expect(nativeResultCode(-2147483648)).toBe('0x80000000');
});

it('delete reasons have their own text', () => {
  // Not supported, changed after selection, cancelled, folder kept because it is not empty.
  const codes = [0x80070032, 0x800703ee, 0x800704c7, 0x80070091];
  const reasons = codes.map(code => nativeResultReason(code | 0));
  expect(reasons.every(reason => reason !== null)).toBe(true);
  expect(new Set(reasons).size).toBe(codes.length);
  expect(nativeResultReason(0x80070032 | 0)).toContain('휴지통으로 보낼 수 없습니다');
  expect(nativeResultReason(0x800704c7 | 0)).toBe('취소되어 처리하지 않았습니다.');
});

it('a permanent delete names no Recycle Bin when an item is not supported', () => {
  const permanent = nativeResultReason(0x80070032 | 0, 'delete');
  expect(permanent).toBe('이 대상은 지원하지 않습니다. 링크, 드라이브 루트, 휴지통 안의 항목은 영구 삭제할 수 없습니다.');
  expect(permanent).not.toContain('휴지통으로 보낼');
  expect(nativeResultReason(0x80070032 | 0, 'recycle')).toBe(nativeResultReason(0x80070032 | 0));
  expect(nativeResultReason(0x80070032 | 0, 'recycle')).toContain('휴지통으로 보낼 수 없습니다');
  // Every other reason is the same whatever the job kind.
  expect(nativeResultReason(0x800703ee | 0, 'delete')).toBe(nativeResultReason(0x800703ee | 0));
});

it('keeps unknown codes visible without inventing a failure reason or cancellation', () => {
  for (const code of [0, 0x270005, -2144927744]) {
    expect(nativeResultReason(code)).toBeNull();
    expect(nativeResultCode(code)).toMatch(/^0x[0-9a-f]{8}$/);
  }
});
