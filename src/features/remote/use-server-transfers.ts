import { useEffect, useRef, type RefObject } from 'react';
import { serverFileFaultMessage, toFaultCode } from '../../shared/fault';
import { locale, t } from '../../shared/i18n';
import type { OperationSelection } from '../../shared/operations';
import { cancelTransfer, createOnServer, deleteOnServer, moveOnServer, planTransfer, renameOnServer, setServerMode, startTransfer, type ServerItems, type TransferChoice, type TransferItems, type TransferPlan } from '../../shared/remote-files-ipc';
import { isRemotePath, joinRemote } from '../../shared/remote-path';
import { jobTexts } from '../operations/job-text';
import { ownChanges } from '../operations/own-changes';
import type { ServerJob } from '../operations/server-job-client';
import type { ModeChange } from './mode-bits';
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
  | { readonly ask: 'move'; readonly items: ServerItems; readonly target: string }
  | { readonly ask: 'delete'; readonly items: ServerItems }
  /** The permissions of each item, null where they are not known. */
  | { readonly ask: 'mode'; readonly items: ServerItems; readonly modes: readonly (number | null)[]; readonly folders: boolean; readonly links: boolean }
  | { readonly ask: 'create'; readonly folder: string; readonly kind: 'file' | 'folder' }
  | { readonly ask: 'rename'; readonly folder: string; readonly name: string; readonly kind: 'file' | 'folder' };
/** An item of `folder` that gets a name: a new one, or the one that is called `old`. `pane` shows it, if not the active one. */
export interface Naming { readonly folder: string; readonly old?: string; readonly pane?: number }

/** Shown while the core looks at what is to be copied, which can be cancelled. */
export const PLANNING = '보낼 항목 확인';
/** Whoever has pressed a key so short a time ago may press the next one. */
const PAUSE_MS = 1500;
const WAIT_MS = 100;
export const cannotMoveAcross = () => t('PC와 서버 사이, 서로 다른 서버 사이에서는 옮길 수 없습니다. 대신 복사하세요.', 'Items cannot be moved between this PC and a server or between two servers. Copy them instead.');
export const alreadyHere = () => t('이미 이 폴더에 있는 항목입니다.', 'The items are in this folder already.');
/** Whether `items` cannot go to the folder `target` that way. */
export const refusesDrop = (items: PaneItems, target: string, move: boolean) => typeof transferKind(folderOf(items), target, move ? 'cut' : 'copy') !== 'string';

/** What is done with files on servers. The transfers of the window keep the clipboard and let one copy be prepared at a time. */
export function useServerTransfers({ generation, ask, setStage, tellError, tellNotice, jobStarted, naming }: {
  /** Raised when what was asked for before does not start any more. */
  readonly generation: RefObject<number>;
  readonly ask: (action: ServerAction) => void;
  readonly setStage: (stage: string) => void;
  readonly tellError: (message: () => string) => void;
  readonly tellNotice: (message: () => string) => void;
  readonly jobStarted: () => void;
  /** Asked before an item gets a name, as another folder can be on the screen afterwards. What it answers is told the name. */
  readonly naming: (item: Naming) => (name: string) => void;
}) {
  const planning = useRef<string | null>(null);
  const pressedAt = useRef(0);
  useEffect(() => {
    const pressed = (event: Event) => { if (!(event instanceof KeyboardEvent && event.repeat)) pressedAt.current = performance.now(); };
    window.addEventListener('keydown', pressed, true);
    window.addEventListener('input', pressed, true);
    return () => { window.removeEventListener('keydown', pressed, true); window.removeEventListener('input', pressed, true); };
  }, []);
  /** Something else is asked, chosen or typed since then. A question that came up now would get the keys that are meant for that. */
  const isInUse = (since: number) => document.querySelector('dialog[open], .rename-field, [role="menu"]') !== null
    || (pressedAt.current > since && performance.now() - pressedAt.current < PAUSE_MS);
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
  /** Begins a job with `items` of a server. */
  const job = async (kind: ServerJob['kind'], items: ServerItems, begin: (id: string) => Promise<unknown>) => {
    await begin(crypto.randomUUID());
    started(kind, items.names.length);
  };
  /** Begins at once, or asks once about the names that are taken. */
  const copy = async (items: TransferItems, target: string, count: number) => {
    const kind = 'capture' in items ? 'upload' : isRemotePath(target) ? 'server_copy' : 'download';
    const id = crypto.randomUUID(), epoch = generation.current, since = performance.now();
    setStage(PLANNING); planning.current = id;
    try {
      const plan = await planTransfer(id, items, target);
      while (plan.conflictCount > 0 && epoch === generation.current && isInUse(since)) await new Promise(done => setTimeout(done, WAIT_MS));
      if (epoch !== generation.current) return;
      const planned = { kind, plan, target, count } as const;
      if (plan.conflictCount > 0) ask({ ask: 'conflicts', planned }); else await start(planned, 'skip');
    } catch (error) {
      if (epoch === generation.current) tellError(() => `${jobTexts(kind).name}: ${serverFileFaultMessage(toFaultCode(error))}`);
    } finally { if (planning.current === id) planning.current = null; }
  };
  return {
    copy, start, giveUp,
    move: (items: ServerItems, target: string) => job('server_move', items, id => moveOnServer(id, items, target)),
    remove: (items: ServerItems) => job('server_delete', items, id => deleteOnServer(id, items)),
    setMode: (items: ServerItems, change: ModeChange, inside: boolean) => job('server_mode', items, id => setServerMode(id, items, change, inside)),
    create: async (folder: string, name: string, kind: 'file' | 'folder') => {
      const named = naming({ folder });
      await createOnServer(folder, name, kind);
      named(name);
    },
    /** What it answers is to be called when the new name can be shown. */
    rename: async (item: Naming & { readonly old: string }, name: string) => {
      const named = naming(item);
      await renameOnServer(joinRemote(item.folder, item.old), name);
      return () => named(name);
    },
    /** Ends looking at what is to be copied: it is not wanted any more. */
    stopPlanning: () => { if (planning.current) giveUp(planning.current); planning.current = null; },
  };
}
export type ServerTransfers = ReturnType<typeof useServerTransfers>;
