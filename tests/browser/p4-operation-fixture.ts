import type { z } from 'zod';
import type { copyJobSchema } from '../../src/features/operations/copy-job-client';
import type { Page } from '@playwright/test';
import { installProjects } from './p3-project-fixture';
import type { OperationPreview, OperationReport, OperationSnapshot, TransferPreview } from '../../src/shared/operations';
// The wire shape: the service omits `kind` and `entriesRemoved` for a copy job.
type CopyJob = z.input<typeof copyJobSchema>;

export async function installOperations(page: Page, entryCount = 1) {
  await installProjects(page, true, false, true, entryCount);
  await page.addInitScript(() => {
    type Action = { kind: OperationPreview['kind'] | 'archive'; extract?: boolean; parent?: string; name?: string; destination?: string; selection?: { entryIds: string[] } };
    type Request = { id?: string; projectId: string | null; action?: Action; token?: string; destination?: string; mode?: TransferPreview['mode']; selection?: { entryIds: string[] }; copyName?: string; skipExisting?: boolean; captureId?: string; paths?: string[]; conflictPolicy?: 'fail' | 'skip'; name?: string; offset?: number; limit?: number; filter?: 'all' | 'problems'; marker?: string };
    const bridge = Reflect.get(window, '__TAURI_INTERNALS__') as { invoke: (command: string, args?: unknown) => Promise<unknown> };
    const previous = bridge.invoke;
    const calls: { command: string; args: unknown }[] = [];
    const prepared = new Map<string, OperationPreview>();
    const operations = new Map<string, OperationSnapshot>();
    const reports = new Map<string, OperationReport>();
    const captures = new Map<string, { id: string; count: number; sealed: boolean }>();
    const captureRoots = new Map<string, string[]>();
    const copyJobs = new Map<string, CopyJob>();
    const copyDestinations = new Map<string, string>();
    let next = 0;
    let transfer: TransferPreview | null = null;
    let cutPreview: string | null = null;
    let release: (() => void) | undefined;
    const counts = () => ({ changed: 0, skipped: 0, failed: 0, unknown: 0 });
    Object.assign(window, { p4Calls: calls, p4Operations: operations, p4Reports: reports, p4Prepared: prepared, p4CopyJobs: copyJobs, p4CopyCaptures: captures, p4CopyRoots: captureRoots, p4CopyDestinations: copyDestinations,
      p4Release: () => release?.(),
      p4Finish: () => { for (const item of operations.values()) {
        item.status = 'succeeded'; item.counts.changed = 1;
        const plan = prepared.get(item.id);
        reports.set(item.id, { counts: item.counts, evidence: { performSucceeded: true, aborted: false, outcomesComplete: true, cancellationConfirmed: false }, items: [{ source: plan?.sources[0] ?? 'C:\\Temporary', destination: plan?.destination ?? null, status: 'changed', hresult: 0 }] });
      } },
    });
    bridge.invoke = async (command, args) => {
      if (!['begin_copy_capture', 'append_copy_capture', 'seal_copy_capture', 'discard_copy_capture', 'describe_copy_capture', 'begin_delete_job', 'capture_copy_clipboard', 'export_copy_capture', 'begin_copy_job', 'list_copy_jobs', 'cancel_copy_job', 'read_copy_job_outcomes', 'list_archive_tools', 'launch_archive_tool', 'get_operation_state', 'prepare_operation', 'capture_transfer', 'prepare_transfer', 'execute_operation', 'discard_operation', 'cancel_operation', 'get_operation_report', 'forget_operation', 'export_to_explorer', 'prepare_shell_menu', 'import_from_explorer', 'publish_copy_capture', 'mark_cut_clipboard', 'clipboard_sequence', 'clipboard_state'].includes(command)) return previous(command, args);
      calls.push({ command, args: structuredClone(args) });
      const request = (args as { request?: Request } | undefined)?.request;
      if (command === 'list_copy_jobs') return [...copyJobs.values()];
      if (command === 'begin_copy_capture' || command === 'capture_copy_clipboard') {
        if (command === 'capture_copy_clipboard' && Reflect.get(window, 'p4RejectExternal')) throw { code: 'invalid_request' };
        if (command === 'capture_copy_clipboard' && Reflect.get(window, 'p4ClipboardIntent') === 'move' && !(args as { acceptCut?: boolean } | undefined)?.acceptCut) throw { code: 'invalid_request' };
        // As the core: only the clipboard that the window has looked at.
        const seen = (args as { sequence?: number | null } | undefined)?.sequence ?? null;
        if (command === 'capture_copy_clipboard' && seen !== null && seen !== (Reflect.get(window, 'p4ClipboardSequence') ?? 1)) throw { code: 'stale_request' };
        const capture = { id: `capture-${++next}`, count: command === 'capture_copy_clipboard' ? Reflect.get(window, 'p4ClipboardCount') ?? 1 : 0, sealed: command === 'capture_copy_clipboard' };
        captures.set(capture.id, capture);
        if (command === 'capture_copy_clipboard' && Reflect.get(window, 'p4HoldCopyCapture')) await new Promise<void>(resolve => { release = resolve; });
        return { ...capture };
      }
      if (command === 'append_copy_capture' || command === 'seal_copy_capture') {
        const capture = captures.get(request?.id ?? ''); if (!capture) throw { code: 'stale_request' };
        if (command === 'append_copy_capture') {
          if (Reflect.get(window, 'p4AppendError')) throw { code: Reflect.get(window, 'p4AppendError') };
          const roots = request?.selection?.entryIds ?? request?.paths ?? [];
          if (!roots.length || roots.length > 128 || new TextEncoder().encode(JSON.stringify(request)).length >= 65536) throw { code: 'payload_limit' };
          capture.count += roots.length;
          captureRoots.set(capture.id, [...captureRoots.get(capture.id) ?? [], ...roots]);
        } else {
          if (Reflect.get(window, 'p4HoldCopyCapture')) await new Promise<void>(resolve => { release = resolve; });
          capture.sealed = true;
          if (Reflect.get(window, 'p4WrongCopyCapture')) return { ...capture, count: capture.count + 1 };
        }
        return { ...capture };
      }
      if (command === 'discard_copy_capture') { captures.delete(request?.id ?? ''); captureRoots.delete(request?.id ?? ''); return; }
      if (command === 'describe_copy_capture') {
        const capture = captures.get(request?.id ?? '');
        if (!capture?.sealed) throw { code: 'stale_request' };
        const roots = captureRoots.get(capture.id) ?? [];
        return { count: capture.count, folders: 0, files: capture.count, sample: Reflect.get(window, 'p4SamplePaths') ?? roots.slice(0, 16).map(id => `C:\\Native\\${id}-검증.txt`), fixedLocal: true };
      }
      if (command === 'begin_delete_job') {
        const capture = captures.get(request?.captureId ?? '');
        if (!capture?.sealed || !capture.count) throw { code: 'stale_request' };
        if (Reflect.get(window, 'p4DeleteError')) throw { code: Reflect.get(window, 'p4DeleteError') };
        const job: CopyJob = { id: `delete-${++next}`, projectId: request?.projectId ?? null, status: 'running', counts: counts(), rootsTotal: capture.count, rootsCompleted: 0, outcomeCount: 0, journalSaved: true, bytesCopied: 0, bytesFound: 0, scanComplete: false, kind: (request as { mode?: string } | undefined)?.mode === 'recycle' ? 'recycle' : 'delete' };
        copyJobs.set(job.id, job);
        return { ...job };
      }
      if (command === 'export_copy_capture') {
        if (!captures.get(request?.id ?? '')?.sealed) throw { code: 'stale_request' };
        if ((request as { action?: string } | undefined)?.action !== 'drag') throw { code: 'invalid_request' };
        if (Reflect.get(window, 'p4ExportError')) throw { code: Reflect.get(window, 'p4ExportError') };
        return Reflect.get(window, 'p4ExportAccepted') ?? true;
      }
      if (command === 'begin_copy_job') {
        const capture = captures.get(request?.captureId ?? '');
        if (!capture?.sealed || !request?.destination || Reflect.get(window, 'p4StaleTransfer')) throw { code: 'stale_request' };
        if (Reflect.get(window, 'p4PrepareError')) throw { code: Reflect.get(window, 'p4PrepareError') };
        const newNames = (args as { newNames?: { scope: 'own_folder' | 'all'; language: string } }).newNames;
        if (!request.name && request.conflictPolicy !== 'skip' && newNames?.scope !== 'all' && Reflect.get(window, 'p4TransferError')) throw { code: Reflect.get(window, 'p4TransferError') };
        // A spec sets window.p4TakenNames to the names the destination has.
        if (request.name === 'collision' || (Reflect.get(window, 'p4TakenNames') ?? []).includes(request.name)) throw { code: 'destination_exists' };
        if (Reflect.get(window, 'p4HoldCopyStart')) await new Promise<void>(resolve => { release = resolve; });
        const job: CopyJob = { id: `copy-${++next}`, projectId: request.projectId, status: 'running', counts: counts(), rootsTotal: capture.count, rootsCompleted: 0, outcomeCount: 0, journalSaved: true, bytesCopied: 0, bytesFound: 0, scanComplete: false };
        copyJobs.set(job.id, job);
        copyDestinations.set(job.id, request.name ? `${request.destination}\\${request.name}` : request.destination);
        if (Reflect.get(window, 'p4LoseReply')) { Reflect.set(window, 'p4LoseReply', false); throw new Error('copy reply lost after acceptance'); }
        // The service tells the names of the copies only when it was asked for new ones.
        const copyNames: string[] = newNames ? Reflect.get(window, 'p4CopyNames') ?? [] : [];
        return { ...job, ...(copyNames.length ? { copyNames } : {}) };
      }
      if (command === 'cancel_copy_job') {
        const job = copyJobs.get(request?.id ?? ''); if (!job) throw { code: 'stale_request' };
        if (Reflect.get(window, 'p4CancelCopyError')) throw { code: Reflect.get(window, 'p4CancelCopyError') };
        job.status = 'cancel_requested'; return { ...job };
      }
      if (command === 'read_copy_job_outcomes') {
        const items: { status: string }[] = Reflect.get(window, 'p4CopyOutcomes') ?? [];
        const offset = request?.offset ?? 0; const limit = request?.limit ?? 16;
        const filter = request?.filter ?? 'all'; const budget: number = Reflect.get(window, 'p4CopyScanBudget') ?? Infinity;
        const kept: typeof items = []; let index = offset;
        while (index < items.length && kept.length < limit && index - offset < budget) {
          const item = items[index++];
          if (filter === 'all' || item.status === 'failed' || item.status === 'unknown') kept.push(item);
        }
        return { items: kept, nextOffset: index, done: !Reflect.get(window, 'p4CopyPageActive') && index >= items.length, ...(Reflect.get(window, 'p4CopyPageFault') ? { failure: { code: Reflect.get(window, 'p4CopyPageFault') } } : {}) };
      }
      if (command === 'list_archive_tools') return [{ id: 'seven_zip', label: '7-Zip' }, { id: 'bandizip', label: 'Bandizip' }];
      if (command === 'launch_archive_tool') { if (Reflect.get(window, 'p4ArchiveLaunchFails')) throw { code: 'not_found' }; return true; }
      if (command === 'publish_copy_capture' || command === 'mark_cut_clipboard') {
        const publish = command === 'publish_copy_capture';
        if (publish && !captures.get(request?.id ?? '')?.sealed) throw { code: 'stale_request' };
        const error = Reflect.get(window, publish ? 'p4PublishError' : 'p4MarkError');
        if (error) throw { code: error };
        const sequence = (Reflect.get(window, 'p4ClipboardSequence') ?? 1) + 1;
        Reflect.set(window, 'p4ClipboardSequence', sequence);
        Reflect.set(window, 'p4ClipboardMarker', publish ? request?.marker : (args as { marker?: string } | undefined)?.marker);
        Reflect.set(window, 'p4ClipboardFiles', publish);
        Reflect.set(window, 'p4ClipboardIntent', publish ? 'copy' : 'unspecified');
        return sequence;
      }
      if (command === 'clipboard_sequence') {
        if (Reflect.get(window, 'p4SequenceUnreadable')) throw { code: 'access_denied' };
        return Reflect.get(window, 'p4ClipboardSequence') ?? 1;
      }
      if (command === 'clipboard_state') {
        if (Reflect.get(window, 'p4ClipboardUnreadable')) throw { code: 'access_denied' };
        // As the core: for a server it is about the files that were there with a number, and has their list made. A program that only makes it then raises the number.
        const chosen = (args as { sequence?: number } | undefined)?.sequence;
        if (chosen !== undefined) {
          if (Reflect.get(window, 'p4ListFault')) throw { code: Reflect.get(window, 'p4ListFault') };
          if (chosen !== (Reflect.get(window, 'p4ClipboardSequence') ?? 1)) throw { code: 'stale_request' };
          if (Reflect.get(window, 'p4ListMadeLate')) { Reflect.set(window, 'p4ListMadeLate', false); Reflect.set(window, 'p4ClipboardSequence', (Reflect.get(window, 'p4ClipboardSequence') ?? 1) + 1); }
        }
        const sequence: number = Reflect.get(window, 'p4ClipboardSequence') ?? 1;
        // Another program is quick: what the window is told is old right away, once.
        if (Reflect.get(window, 'p4ClipboardReplaced')) { Reflect.set(window, 'p4ClipboardReplaced', false); Reflect.set(window, 'p4ClipboardSequence', sequence + 1); }
        return { sequence, marker: Reflect.get(window, 'p4ClipboardMarker') ?? null, files: Reflect.get(window, 'p4ClipboardFiles') ?? true, intent: Reflect.get(window, 'p4ClipboardIntent') ?? 'unspecified' };
      }
      if (command === 'prepare_shell_menu') { if (Reflect.get(window, 'p4PrepareShellMenuError')) throw { code: Reflect.get(window, 'p4PrepareShellMenuError') }; return null; }
      if (command === 'export_to_explorer') {
        if (Reflect.get(window, 'p4ExportError')) throw { code: Reflect.get(window, 'p4ExportError') };
        const accepted = Reflect.get(window, 'p4ExportAccepted') ?? true;
        const action = (args as { action?: string } | undefined)?.action;
        if (accepted && (action === 'absolute_path' || action === 'relative_path')) {
          // A path copy replaces the clipboard with text, like the desktop backend.
          Reflect.set(window, 'p4ClipboardSequence', (Reflect.get(window, 'p4ClipboardSequence') ?? 1) + 1);
          Reflect.set(window, 'p4ClipboardMarker', null);
          Reflect.set(window, 'p4ClipboardFiles', false);
          Reflect.set(window, 'p4ClipboardIntent', 'unspecified');
        }
        return accepted;
      }
      if (command === 'import_from_explorer') {
        if (Reflect.get(window, 'p4RejectExternal')) throw { code: 'invalid_request' };
        const paths = (args as { paths: string[] | null }).paths;
        transfer = { token: `external-${++next}`, mode: 'copy', count: paths?.length ?? 1 };
        return transfer;
      }
      if (command === 'get_operation_state') return { operations: [...operations.values()], closeState: 'open', available: true, progress: Reflect.get(window, 'p4Progress') ?? null };
      if (command === 'capture_transfer') {
        if (!request?.mode || !request.selection) throw new Error('Expected capture selection');
        if (Reflect.get(window, 'p4CaptureTransferError')) throw { code: Reflect.get(window, 'p4CaptureTransferError') };
        if (cutPreview) prepared.delete(cutPreview);
        cutPreview = null;
        transfer = { token: `transfer-${++next}`, mode: request.mode, count: request.selection.entryIds.length };
        if (Reflect.get(window, 'p4HoldCapture')) await new Promise<void>(resolve => { release = resolve; });
        return transfer;
      }
      if (command === 'prepare_transfer') {
        if (!transfer || transfer.token !== request?.token || Reflect.get(window, 'p4StaleTransfer')) throw { code: 'stale_request' };
        if (cutPreview) throw { code: 'busy' };
        if (!request.copyName && !request.skipExisting && Reflect.get(window, 'p4TransferError')) throw { code: Reflect.get(window, 'p4TransferError') };
        const preview: OperationPreview = { id: `operation-${++next}`, projectId: request.projectId, kind: request.copyName ? 'copy_as' : request.skipExisting ? 'copy_skip_existing' : transfer.mode,
          sources: Array.from({ length: transfer.count }, (_, i) => `C:\\Temporary\\captured-${i}.txt`), destination: request.copyName ? `${request.destination}\\${request.copyName}` : request.destination ?? null };
        if (request.skipExisting) preview.skippedSources = preview.sources;
        prepared.set(preview.id, preview);
        if (transfer.mode === 'move') cutPreview = preview.id;
        if (Reflect.get(window, 'p4HoldPrepare')) await new Promise<void>(resolve => { release = resolve; });
        return preview;
      }
      if (command === 'prepare_operation') {
        if (!request?.action) throw new Error('Expected prepare action');
        const action = request.action;
        if (Reflect.get(window, 'p4PrepareError')) throw { code: Reflect.get(window, 'p4PrepareError') };
        if (action.name === 'collision') throw { code: 'busy' };
        const id = `operation-${++next}`;
        const preview: OperationPreview = { id, projectId: request.projectId, kind: action.kind === 'archive' ? (action.extract ? 'extract' : 'compress') : action.kind,
          sources: action.kind === 'new_folder' || action.kind === 'new_file' ? [] : (action.kind === 'archive' || action.kind === 'copy_skip_existing' || action.kind === 'move') ? (action.selection?.entryIds ?? []).map((_, index) => `C:\\Temporary\\선택-${index}.txt`) : ['C:\\Temporary\\한글.txt'],
          destination: action.kind === 'new_folder' || action.kind === 'new_file' ? `${action.parent}\\${action.name}` : action.kind === 'rename' ? `C:\\Temporary\\${action.name}`
            : action.kind === 'copy_as' || action.kind === 'archive' ? `${action.destination}\\${Reflect.get(window, 'p4WrongCopyName') ? 'unexpected.txt' : action.name}` : action.destination ?? null };
        if (action.kind === 'copy_skip_existing') preview.skippedSources = preview.sources.slice(preview.sources.length - (Reflect.get(window, 'p4SkipCount') ?? preview.sources.length));
        prepared.set(id, preview);
        if (Reflect.get(window, 'p4HoldPrepare')) await new Promise<void>(resolve => { release = resolve; });
        return preview;
      }
      if (!request?.id) throw new Error('Expected operation ID');
      if (command === 'forget_operation') {
        const item = operations.get(request.id);
        if (item && (!item.journalSaved || !['succeeded', 'partially_succeeded', 'cancelled', 'failed'].includes(item.status))) throw { code: 'busy' };
        if (Reflect.get(window, 'p4FailForget')) throw { code: 'io_error' };
        if (Reflect.get(window, 'p4HoldForget')) await new Promise<void>(resolve => { release = resolve; });
        operations.delete(request.id); reports.delete(request.id); prepared.delete(request.id);
        return request.id;
      }
      if (command === 'discard_operation') {
        if (Reflect.get(window, 'p4FailDiscard')) throw { code: 'io_error' };
        if (Reflect.get(window, 'p4HoldDiscard')) await new Promise<void>(resolve => { release = resolve; });
        if (!operations.has(request.id)) prepared.delete(request.id);
        if (cutPreview === request.id) cutPreview = null;
        return;
      }
      if (command === 'get_operation_report') return reports.get(request.id) ?? null;
      if (command === 'execute_operation') {
        if (!prepared.has(request.id)) throw { code: 'stale_request' };
        if (!operations.has(request.id)) operations.set(request.id, { id: request.id, projectId: null, status: 'queued', counts: counts(), journalSaved: true });
        if (cutPreview === request.id) { transfer = null; cutPreview = null; }
        if (Reflect.get(window, 'p4LoseReply')) { Reflect.set(window, 'p4LoseReply', false); throw { code: 'io_error' }; }
        return operations.get(request.id);
      }
      const item = operations.get(request.id);
      if (!item) throw { code: 'stale_request' };
      item.status = 'cancel_requested';
      return item;
    };
  });
}
