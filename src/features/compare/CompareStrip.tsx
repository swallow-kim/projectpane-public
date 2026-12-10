import { locale, t, useLanguage } from '../../shared/i18n';
import { CompareKindIcon, CompareNewerIcon, CompareOnlyIcon, CompareSizeIcon } from '../../shared/icons';
import { MAX_COMPARE_ENTRIES, type DiffKind } from './compare-diff';
import type { CompareMarks, CompareStatus } from './compare-runner';

/** What a pane shows of the comparison it is part of. */
export type PaneCompare = Readonly<{
  /** The index of the pane this one is compared with. */
  other: number;
  status: CompareStatus;
  /** This pane's entries that differ, by entry id. */
  marks: CompareMarks;
  /** The pane's listing changed, so the comparison may have. */
  changed: () => void;
  off: () => void;
}>;

const icons = { only: CompareOnlyIcon, newer: CompareNewerIcon, size: CompareSizeIcon, kind: CompareKindIcon };

export function compareMarkText(kind: DiffKind): string {
  switch (kind) {
    case 'only': return t("한쪽에만", "only here");
    case 'newer': return t("더 최신", "newer");
    case 'size': return t("크기 다름", "size differs");
    default: return t("종류 다름", "kind differs");
  }
}

/**
 * The mark after the name of an entry that differs: an icon of its own shape
 * and the words. It is hidden from the accessibility tree because the row
 * carries the same words as its description.
 */
export function CompareBadge({ kind }: { readonly kind: DiffKind }) {
  const Icon = icons[kind];
  return <span className="compare-badge" data-kind={kind} aria-hidden="true"><Icon />{compareMarkText(kind)}</span>;
}

/** The row above a compared pane's bottom row: what it is compared with, how many entries differ, and the two actions. */
export function CompareStrip({ pane, compare, selectDiffering }: { readonly pane: number; readonly compare: PaneCompare; readonly selectDiffering: () => void }) {
  useLanguage();
  const other = 'ABCD'[compare.other] ?? '';
  const count = compare.marks.size;
  const detail = compare.status === 'ready' ? t('다름 {count}개', count === 1 ? '{count} differs' : '{count} differ', { count: count.toLocaleString(locale()) })
    : compare.status === 'too_many' ? t("항목이 너무 많아 비교하지 않습니다", "Too many items to compare")
    : compare.status === 'unavailable' ? t("비교할 폴더 목록이 없습니다", "No folder listing to compare")
    : t("확인 중…", "Checking…");
  const text = `${t('{pane}와 비교 중', 'Comparing with {pane}', { pane: other })} · ${detail}`;
  const limit = t('한 폴더에 항목이 {limit}개를 넘으면 비교하지 않습니다.', 'A folder with more than {limit} items is not compared.', { limit: MAX_COMPARE_ENTRIES.toLocaleString(locale()) });
  return <div className="compare-strip" role="group" aria-label={t('패널 {number} 비교', 'Pane {number} compare', { number: pane + 1 })} onKeyDown={event => event.stopPropagation()}>
    <span className="compare-status" role="status" data-level={compare.status === 'too_many' || compare.status === 'unavailable' ? 'warn' : undefined}
      title={compare.status === 'too_many' ? `${text} · ${limit}` : text}>{text}</span>
    <button type="button" className="text-button" disabled={compare.status !== 'ready' || count === 0}
      title={t("이 패널에서 다른 항목만 선택합니다. 복사해서 다른 패널에 붙여넣을 수 있습니다.", "Selects this pane’s differing items, ready to copy to the other pane.")} onClick={selectDiffering}>{t("다른 항목만 선택", "Select differing")}</button>
    <button type="button" className="text-button" onClick={compare.off}>{t("비교 끄기", "Turn off compare")}</button>
  </div>;
}
