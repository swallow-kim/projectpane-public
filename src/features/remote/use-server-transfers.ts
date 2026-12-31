import { useRef, type RefObject } from 'react';
import { serverFileFaultMessage, toFaultCode } from '../../shared/fault';
import { locale, t } from '../../shared/i18n';
import type { OperationSelection } from '../../shared/operations';
import { cancelTransfer, moveOnServer, planTransfer, startTransfer, type ServerItems, type TransferChoice, type TransferItems, type TransferPlan } from '../../shared/remote-files-ipc';
import { isRemotePath } from '../../shared/remote-path';
import { jobTexts } from '../operations/job-text';
import { ownChanges } from '../operations/own-changes';
import type { ServerJob } from '../operations/server-job-client';
import { transferKind } from './transfer-plan';

/** What was chosen in a pane: entries in a folder of this PC, or items on a server. */
export type PaneItems = OperationSelection | ServerItems;
/** The folder they are in; of a folder of this PC only that it is one. */
const folderOf = (items: PaneItems) => 'folder' in items ? items.folder : '';

/** A copy that can begin. */
export interface PlannedTransfer {
  readonly kind: 'upload' | 'download' | 'server_copy';
  readonly plan: TransferPlan;
  readonly target: string;
  /** How many items were chosen. */
  readonly count: number;
}
/** What a dialog asks about files on a server. */
export type ServerAction =
  | { readonly ask: 'conflicts'; readonly planned: PlannedTransfer }
  | { readonly ask: 'move'; readonly items: ServerItems; readonly target: string };

/** Shown while the core looks at what is to be copied, which can be cancelled. */
export const PLANNING = '보낼 항목 확인';
export const cannotMoveAcross = () => t('PC와 서버 사이, 서로 다른 서버 사이에서는 옮길 수 없습니다. 대신 복사하세요.', 'Items cannot be moved between this PC and a server or between two servers. Copy them instead.');
export const alreadyHere = () => t('이미 이 폴더에 있는 항목입니다.', 'The items are in this folder already.');
/** Whether `items` cannot go to the folder `target` that way. */
export const refusesDrop = (items: PaneItems, target: string, move: boolean) => typeof transferKind(folderOf(items), target, move ? 'cut' : 'copy') !== 'string';

/** Copies and moves with servers, for the transfers of the window: they keep the clipboard and let one thing run at a time. */
export function useServerTransfers({ generation, ask, setStage, tellError, tellNotice, jobStarted }: {
  /** Raised when what was asked for before does not start any more. */
  readonly generation: RefObject<number>;
  readonly ask: (action: ServerAction) => void;
  readonly setStage: (stage: string) => void;
  readonly tellError: (message: () => string) => void;
  readonly tellNotice: (message: () => string) => void;
  readonly jobStarted: () => void;
}) {
  const planning = useRef<string | null>(null);
  const started = (kind: ServerJob['kind'], count: number) => {
    jobStarted();
    tellNotice(() => t('{name} 작업 {count}개 시작. 복사·삭제 작업에서 진행 상황과 결과를 확인하세요.', 'Started: {name} · {count} items. Check Copy and delete jobs for progress and results.', { name: jobTexts(kind).name ?? '', count: count.toLocaleString(locale()) }));
  };
  const giveUp = (id: string) => { void cancelTransfer(id).catch(() => { /* The core forgets the oldest plans by itself. */ }); };
  const start = async ({ kind, plan: { id }, target, count }: PlannedTransfer, choice: TransferChoice) => {
    const begin = () => startTransfer(id, choice);
    await (kind === 'download' ? ownChanges.run('transfer', [target], begin, () => id) : begin());
    started(kind, count);
  };
  const move = async (items: ServerItems, target: string) => {
    await moveOnServer(crypto.randomUUID(), items, target);
    started('server_move', items.names.length);
  };
  /** Begins at once, or asks once about the names that are taken. */
  const copy = async (items: TransferItems, target: string, count: number) => {
    const kind = 'capture' in items ? 'upload' : isRemotePath(target) ? 'server_copy' : 'download';
    const id = crypto.randomUUID(), epoch = generation.current;
    setStage(PLANNING); planning.current = id;
    try {
      const plan = await planTransfer(id, items, target);
      if (epoch !== generation.current) return;
      const planned = { kind, plan, target, count } as const;
      if (plan.conflictCount > 0) ask({ ask: 'conflicts', planned }); else await start(planned, 'skip');
    } catch (error) {
      if (epoch === generation.current) tellError(() => `${jobTexts(kind).name}: ${serverFileFaultMessage(toFaultCode(error))}`);
    } finally { if (planning.current === id) planning.current = null; }
  };
  return {
    copy, start, move, giveUp,
    /** Ends looking at what is to be copied: it is not wanted any more. */
    stopPlanning: () => { if (planning.current) giveUp(planning.current); planning.current = null; },
  };
}
export type ServerTransfers = ReturnType<typeof useServerTransfers>;
