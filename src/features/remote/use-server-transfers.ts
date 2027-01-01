import { useRef, type RefObject } from 'react';
import { IpcFault, serverFileFaultMessage, toFaultCode } from '../../shared/fault';
import { locale, t } from '../../shared/i18n';
import type { OperationSelection } from '../../shared/operations';
import { cancelTransfer, createOnServer, deleteOnServer, moveOnServer, planTransfer, renameOnServer, setServerMode, startTransfer, type KnownItems, type ServerItems, type TransferChoice, type TransferItems, type TransferPlan } from '../../shared/remote-files-ipc';
import { isRemotePath, parseRemotePath } from '../../shared/remote-path';
import { jobTexts } from '../operations/job-text';
import { ownChanges } from '../operations/own-changes';
import type { ServerJob } from '../operations/server-job-client';
import type { ModeChange } from './mode-bits';
import { onServerChange } from './server-changes';
import { transferKind } from './transfer-plan';

/** What was chosen in a pane: entries in a folder of this PC, or items on a server. */
export type PaneItems = OperationSelection | ServerItems;
/** The folder they are in; of a folder of this PC only that it is one. */
export const folderOf = (items: PaneItems) => 'folder' in items ? items.folder : '';

/** A copy that can begin. */
export interface PlannedTransfer {
  readonly kind: 'upload' | 'download' | 'server_copy';
  readonly plan: TransferPlan;
  readonly target: string;
  /** How many items were chosen. */
  readonly count: number;
}
/** What the row of each item shows. The rows of a long list are not all kept, so some can have to be read first. */
type Kinds = Promise<KnownItems['kinds']>;
/** What a dialog asks about files on a server. */
export type ServerAction =
  | { readonly ask: 'conflicts'; readonly planned: PlannedTransfer }
  | { readonly ask: 'move'; readonly items: ServerItems; readonly target: string; readonly isAnother: () => boolean }
  | { readonly ask: 'delete'; readonly items: ServerItems; readonly kinds: Kinds }
  /** The permissions of each item, null where they are not known. */
  | { readonly ask: 'mode'; readonly items: ServerItems; readonly kinds: Kinds; readonly modes: readonly (number | null)[]; readonly folders: boolean; readonly links: boolean }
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
/** Watches until `stop` whether somebody does something else. A question that came up then would get the keys that are meant for that. */
function watchUse() {
  let pressedAt = Number.NEGATIVE_INFINITY;
  const watching = new AbortController(), options = { capture: true, signal: watching.signal };
  const pressed = (event: Event) => { if (!(event instanceof KeyboardEvent && event.repeat)) pressedAt = performance.now(); };
  window.addEventListener('keydown', pressed, options);
  window.addEventListener('input', pressed, options);
  return {
    isInUse: () => document.querySelector('dialog[open], .rename-field, [role="menu"]') !== null || performance.now() - pressedAt < PAUSE_MS,
    stop: () => watching.abort(),
  };
}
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
  /** Begins a job with `items` of a server. Answers its id. It is given up when the person has `left` before that. */
  const job = async (kind: ServerJob['kind'], items: ServerItems, begin: (id: string) => Promise<unknown>, left?: AbortSignal) => {
    const id = crypto.randomUUID();
    left?.addEventListener('abort', () => giveUp(id));
    await begin(id);
    if (!left?.aborted) started(kind, items.names.length);
    else {
      jobStarted();
      tellNotice(() => t('{name}: 취소하기 전에 이미 시작되었습니다. 복사·삭제 작업에서 결과를 확인하세요.', '{name}: this had already begun when it was cancelled. Check Copy and delete jobs for the results.', { name: jobTexts(kind).name ?? '' }));
    }
    return id;
  };
  /** The same for what is only done when each item still is what its row shows. It does not begin before that is known. */
  const knownJob = async (kind: ServerJob['kind'], items: ServerItems, kinds: Kinds, begin: (id: string, items: KnownItems) => Promise<unknown>, left: AbortSignal) => {
    const known = { ...items, kinds: await kinds };
    if (!left.aborted) await job(kind, items, id => begin(id, known), left);
  };
  /** Begins at once, or asks once about the names that are taken. Nothing is sent when `isAnother` says that one of the servers is not the one that was meant. */
  const copy = async (items: TransferItems, target: string, count: number, isAnother: () => boolean) => {
    const kind = 'capture' in items ? 'upload' : isRemotePath(target) ? 'server_copy' : 'download';
    const id = crypto.randomUUID(), epoch = generation.current, use = watchUse();
    const names = ['folder' in items ? items.folder : '', target].map(path => parseRemotePath(path)?.server);
    let isStale = false;
    const stopListening = onServerChange(server => { isStale ||= names.includes(server); });
    setStage(PLANNING); planning.current = id;
    try {
      if (isAnother()) throw new IpcFault('server_changed');
      const plan = await planTransfer(id, items, target);
      while (plan.conflictCount > 0 && epoch === generation.current && !isStale && use.isInUse()) await new Promise(done => setTimeout(done, WAIT_MS));
      if (epoch !== generation.current) return;
      // It is about files of the server that was meant then.
      if (isStale) { giveUp(id); throw new IpcFault('server_changed'); }
      const planned = { kind, plan, target, count } as const;
      if (plan.conflictCount > 0) ask({ ask: 'conflicts', planned }); else await start(planned, 'skip');
    } catch (error) {
      if (epoch === generation.current) tellError(() => `${jobTexts(kind).name}: ${serverFileFaultMessage(isStale ? 'server_changed' : toFaultCode(error))}`);
    } finally { use.stop(); stopListening(); if (planning.current === id) planning.current = null; }
  };
  return {
    copy, start, giveUp,
    /** `isAnother` as for `copy`. */
    move: (items: ServerItems, target: string, isAnother: () => boolean, left?: AbortSignal) => job('server_move', items, async id => {
      if (isAnother()) throw new IpcFault('server_changed');
      await moveOnServer(id, items, target);
    }, left),
    remove: (items: ServerItems, kinds: Kinds, left: AbortSignal) => knownJob('server_delete', items, kinds, deleteOnServer, left),
    setMode: (items: ServerItems, kinds: Kinds, change: ModeChange, inside: boolean, left: AbortSignal) => knownJob('server_mode', items, kinds, (id, known) => setServerMode(id, known, change, inside), left),
    create: async (folder: string, name: string, kind: 'file' | 'folder') => {
      const named = naming({ folder });
      await createOnServer(folder, name, kind);
      named(name);
    },
    /** What it answers is to be called when the new name can be shown. */
    rename: async (item: Naming & { readonly old: string }, name: string) => {
      const named = naming(item);
      await renameOnServer(item.folder, item.old, name);
      return () => named(name);
    },
    /** Ends looking at what is to be copied: it is not wanted any more. */
    stopPlanning: () => { if (planning.current) giveUp(planning.current); planning.current = null; },
  };
}
export type ServerTransfers = ReturnType<typeof useServerTransfers>;
