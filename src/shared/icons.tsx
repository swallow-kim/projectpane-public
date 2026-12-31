// Fluent System Icons (MIT). Each icon is one SVG file imported by name, so the
// bundle holds only the drawings listed here.
import addSvg from '@fluentui/svg-icons/icons/add_16_regular.svg?raw';
import addCircleSmallSvg from '@fluentui/svg-icons/icons/add_circle_12_regular.svg?raw';
import arrowBidirectionalSmallSvg from '@fluentui/svg-icons/icons/arrow_bidirectional_up_down_12_regular.svg?raw';
import arrowCircleUpSmallSvg from '@fluentui/svg-icons/icons/arrow_circle_up_12_regular.svg?raw';
import arrowClockwiseSvg from '@fluentui/svg-icons/icons/arrow_clockwise_16_regular.svg?raw';
import arrowDownloadSvg from '@fluentui/svg-icons/icons/arrow_download_16_regular.svg?raw';
import arrowEnterSvg from '@fluentui/svg-icons/icons/arrow_enter_16_regular.svg?raw';
import arrowLeftSvg from '@fluentui/svg-icons/icons/arrow_left_16_regular.svg?raw';
import arrowRightSvg from '@fluentui/svg-icons/icons/arrow_right_16_regular.svg?raw';
import arrowUndoSvg from '@fluentui/svg-icons/icons/arrow_undo_16_regular.svg?raw';
import arrowUpSvg from '@fluentui/svg-icons/icons/arrow_up_16_regular.svg?raw';
import checkmarkSvg from '@fluentui/svg-icons/icons/checkmark_16_regular.svg?raw';
import circleHalfSmallSvg from '@fluentui/svg-icons/icons/circle_half_fill_12_regular.svg?raw';
import chevronDownSvg from '@fluentui/svg-icons/icons/chevron_down_12_regular.svg?raw';
import chevronLeftSvg from '@fluentui/svg-icons/icons/chevron_left_16_regular.svg?raw';
import chevronRightSvg from '@fluentui/svg-icons/icons/chevron_right_16_regular.svg?raw';
import clipboardPasteSvg from '@fluentui/svg-icons/icons/clipboard_paste_16_regular.svg?raw';
import copySvg from '@fluentui/svg-icons/icons/copy_16_regular.svg?raw';
import cutSvg from '@fluentui/svg-icons/icons/cut_16_regular.svg?raw';
import deleteSvg from '@fluentui/svg-icons/icons/delete_16_regular.svg?raw';
import dismissSmallSvg from '@fluentui/svg-icons/icons/dismiss_12_regular.svg?raw';
import dismissSvg from '@fluentui/svg-icons/icons/dismiss_16_regular.svg?raw';
import documentAddSvg from '@fluentui/svg-icons/icons/document_add_16_regular.svg?raw';
import documentSvg from '@fluentui/svg-icons/icons/document_16_regular.svg?raw';
import documentQuestionSvg from '@fluentui/svg-icons/icons/document_question_mark_16_regular.svg?raw';
import filterSvg from '@fluentui/svg-icons/icons/filter_16_regular.svg?raw';
import hardDriveSvg from '@fluentui/svg-icons/icons/hard_drive_16_regular.svg?raw';
import cdSvg from '@fluentui/svg-icons/icons/cd_16_regular.svg?raw';
import globeSvg from '@fluentui/svg-icons/icons/globe_16_regular.svg?raw';
import consoleSvg from '@fluentui/svg-icons/icons/window_console_20_regular.svg?raw';
import desktopSvg from '@fluentui/svg-icons/icons/desktop_16_regular.svg?raw';
import folderSvg from '@fluentui/svg-icons/icons/folder_16_filled.svg?raw';
import folderAddSvg from '@fluentui/svg-icons/icons/folder_add_16_regular.svg?raw';
import linkSvg from '@fluentui/svg-icons/icons/link_16_regular.svg?raw';
import lockClosedSvg from '@fluentui/svg-icons/icons/lock_closed_16_regular.svg?raw';
import lockClosedSmallSvg from '@fluentui/svg-icons/icons/lock_closed_12_regular.svg?raw';
import moreHorizontalSvg from '@fluentui/svg-icons/icons/more_horizontal_16_regular.svg?raw';
import renameSvg from '@fluentui/svg-icons/icons/rename_16_regular.svg?raw';
import searchSvg from '@fluentui/svg-icons/icons/search_16_regular.svg?raw';
import serverSvg from '@fluentui/svg-icons/icons/server_16_regular.svg?raw';
import serverSmallSvg from '@fluentui/svg-icons/icons/server_12_regular.svg?raw';
import squareSvg from '@fluentui/svg-icons/icons/square_16_regular.svg?raw';
import squareMultipleSvg from '@fluentui/svg-icons/icons/square_multiple_16_regular.svg?raw';
import subtractSvg from '@fluentui/svg-icons/icons/subtract_16_regular.svg?raw';
import starSvg from '@fluentui/svg-icons/icons/star_16_regular.svg?raw';
import starFilledSvg from '@fluentui/svg-icons/icons/star_16_filled.svg?raw';
import starListSvg from '@fluentui/svg-icons/icons/star_line_horizontal_3_16_regular.svg?raw';

export type IconProps = { readonly size?: number; readonly className?: string; readonly 'aria-label'?: string };

function icon(source: string) {
  const box = / viewBox="([^"]+)"/.exec(source)?.[1] ?? '0 0 16 16';
  const paths = [...source.matchAll(/ d="([^"]+)"/g)].map(match => match[1]!);
  const natural = Number(box.split(' ')[2]) || 16;
  return function Icon({ size = natural, className, 'aria-label': label }: IconProps) {
    return <svg className={className} width={size} height={size} viewBox={box} fill="currentColor" focusable="false"
      {...(label ? { role: 'img', 'aria-label': label } : { 'aria-hidden': true })}>{paths.map((d, index) => <path key={index} d={d} />)}</svg>;
  };
}

export const AddIcon = icon(addSvg);
export const RefreshIcon = icon(arrowClockwiseSvg);
export const UpdateIcon = icon(arrowDownloadSvg);
export const GoIcon = icon(arrowEnterSvg);
export const BackIcon = icon(arrowLeftSvg);
export const ForwardIcon = icon(arrowRightSvg);
export const ReopenIcon = icon(arrowUndoSvg);
export const UpIcon = icon(arrowUpSvg);
export const CheckIcon = icon(checkmarkSvg);
export const ChevronDownIcon = icon(chevronDownSvg);
export const ChevronLeftIcon = icon(chevronLeftSvg);
export const ChevronRightIcon = icon(chevronRightSvg);
export const PasteIcon = icon(clipboardPasteSvg);
export const CopyIcon = icon(copySvg);
export const CutIcon = icon(cutSvg);
export const DeleteIcon = icon(deleteSvg);
export const CloseIcon = icon(dismissSmallSvg);
export const FileIcon = icon(documentSvg);
export const UnknownFileIcon = icon(documentQuestionSvg);
export const FilterIcon = icon(filterSvg);
export const FolderIcon = icon(folderSvg);
export const DriveIcon = icon(hardDriveSvg);
export const DiscIcon = icon(cdSvg);
export const NetworkIcon = icon(globeSvg);
export const WslIcon = icon(consoleSvg);
export const ServerIcon = icon(serverSvg);
export const ServerSmallIcon = icon(serverSmallSvg);
export const ThisPcIcon = icon(desktopSvg);
export const NewFileIcon = icon(documentAddSvg);
export const NewFolderIcon = icon(folderAddSvg);
export const LinkIcon = icon(linkSvg);
export const LockIcon = icon(lockClosedSvg);
export const LockSmallIcon = icon(lockClosedSmallSvg);
export const MoreIcon = icon(moreHorizontalSvg);
export const RenameIcon = icon(renameSvg);
export const SearchIcon = icon(searchSvg);
export const StarIcon = icon(starSvg);
export const StarFilledIcon = icon(starFilledSvg);
export const FavoritesIcon = icon(starListSvg);
// Compare two panes: one shape for each way an entry can differ.
export const CompareOnlyIcon = icon(addCircleSmallSvg);
export const CompareNewerIcon = icon(arrowCircleUpSmallSvg);
export const CompareSizeIcon = icon(arrowBidirectionalSmallSvg);
export const CompareKindIcon = icon(circleHalfSmallSvg);
// The window buttons of the title bar.
export const MinimizeWindowIcon = icon(subtractSvg);
export const MaximizeWindowIcon = icon(squareSvg);
export const RestoreWindowIcon = icon(squareMultipleSvg);
export const CloseWindowIcon = icon(dismissSvg);
