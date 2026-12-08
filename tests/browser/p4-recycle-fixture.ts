import { expect, type Page } from '@playwright/test';
import type { Entry, Identity } from '../../src/shared/contracts';
import { installOperations } from './p4-operation-fixture';

// Knobs over the delete flow of `installOperations`: staging, the capture summary and the job start.
type RecycleControl = {
  holdStage: boolean; holdStart: boolean; stageError: string | null; describeError: string | null; startError: string | null;
  fixedLocal: boolean; loseReply: boolean;
  mismatch: 'kind' | 'project' | 'destination' | 'count' | null;
  calls: { command: string; args: unknown }[];
  release: () => void;
};
declare global { interface Window { recycle: RecycleControl } }

export async function installRecycle(page: Page, options: { readonly count?: number; readonly kind?: Entry['kind'] } = {}) {
  await installOperations(page);
  await page.addInitScript(({ count, kind }) => {
    type Request = { id?: string; captureId?: string; mode?: string; projectId?: string | null };
    type Args = { request?: Request; identity?: Identity; offset?: number | null };
    const bridge: { invoke: (command: string, args?: Args) => Promise<unknown> } = Reflect.get(window, '__TAURI_INTERNALS__');
    const previous = bridge.invoke;
    let release: (() => void) | undefined;
    const hold = () => new Promise<void>(resolve => { release = resolve; });
    window.recycle = { holdStage: false, holdStart: false, stageError: null, describeError: null, startError: null, fixedLocal: true, loseReply: false, mismatch: null, calls: [], release: () => release?.() };
    bridge.invoke = async (command, args) => {
      window.recycle.calls.push({ command, args: structuredClone(args) });
      if (['start_listing', 'read_listing', 'set_listing_view'].includes(command)) {
        const offset = args?.offset ?? 0;
        return { identity: args?.identity, batch: { offset, entries: Array.from({ length: Math.min(64, count - offset) }, (_, i) => ({
          id: `entry-${offset + i}`, name: `파일-${offset + i}.txt`, kind, sizeBytes: 12, modifiedAtMs: 0,
        })), total: count, complete: true, capped: false, snapshotBytes: count * 128, capReason: null, revision: 0 } };
      }
      if (command === 'append_copy_capture' && window.recycle.stageError) throw { code: window.recycle.stageError };
      if (command === 'seal_copy_capture' && window.recycle.holdStage) await hold();
      if (command === 'describe_copy_capture') {
        if (window.recycle.describeError) throw { code: window.recycle.describeError };
        const summary = await previous(command, args) as { count: number };
        return { ...summary, folders: kind === 'folder' ? summary.count : 0, files: kind === 'folder' ? 0 : summary.count, fixedLocal: window.recycle.fixedLocal };
      }
      if (command === 'begin_delete_job') {
        if (window.recycle.startError) throw { code: window.recycle.startError };
        if (window.recycle.holdStart) await hold();
        const job = await previous(command, args) as { kind: string; rootsTotal: number };
        if (window.recycle.loseReply) { window.recycle.loseReply = false; throw new Error('delete reply lost after acceptance'); }
        const mismatches = {
          kind: { kind: job.kind === 'recycle' ? 'delete' : 'recycle' }, project: { projectId: 'foreign-project' }, destination: { destination: 'D:\\unsafe' }, count: { rootsTotal: job.rootsTotal + 1 },
        };
        return { ...job, ...(window.recycle.mismatch ? mismatches[window.recycle.mismatch] : {}) };
      }
      return previous(command, args);
    };
  }, { count: options.count ?? 1, kind: options.kind ?? 'file' });
}

export const recycleButton = (page: Page) => page.getByRole('button', { name: '패널 1 휴지통', exact: true });
export const recycleDialog = (page: Page) => page.getByRole('dialog', { name: '휴지통으로 이동', exact: true });
export const deleteDialog = (page: Page) => page.getByRole('dialog', { name: '영구 삭제', exact: true });
export const confirmRecycle = (page: Page) => recycleDialog(page).getByRole('button', { name: '휴지통으로 보내기', exact: true });
export const confirmDelete = (page: Page) => deleteDialog(page).getByRole('button', { name: '영구 삭제', exact: true });
export const recycleCallCount = (page: Page, command: string) => page.evaluate(command => window.recycle.calls.filter(call => call.command === command).length, command);
export const recycleCalls = (page: Page, command: string) => page.evaluate(command => window.recycle.calls.filter(call => call.command === command).map(call => call.args), command);
/** Waits for the pane-wide watch notice, which otherwise lands under a pointer step. */
export async function gotoRecycle(page: Page) {
  await page.goto('/');
  await expect(page.getByText('자동 갱신을 사용할 수 없습니다.', { exact: false })).toBeVisible();
}
export async function openRecycle(page: Page) {
  await gotoRecycle(page);
  await page.getByRole('listbox', { name: '패널 1 파일 목록', exact: true }).getByRole('option').first().click();
  await recycleButton(page).click();
  await expect(recycleDialog(page)).toBeVisible();
}
