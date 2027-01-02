import type { Page } from '@playwright/test';

/**
 * Opt-in listings that arrive the way the desktop backend sends them, instead
 * of at once and whole: the start answers after `startDelayMs` with only the
 * first `firstPageRows` rows enumerated, each progress read (`read_listing`
 * without an offset) enumerates `step` more after `progressDelayMs`, and a
 * window read answers after `readDelayMs`, or `farDelayMs` from offset
 * `farFrom` on. Each folder has `rows` files named `<label>-file-NNNN.txt`,
 * where the label is the project's initial and the folder name (C:\Beta\p1
 * gives "Bp1"). A start for a path in `never` never answers. As in the
 * backend, a pane has one listing: a newer start of the pane makes the older
 * listing's reads fail as stale. `workspaces` become the projects' saved
 * sessions. The options can be changed later through `window.p3Stream`.
 */
export type StreamOptions = {
  readonly rows: number; readonly startDelayMs: number; readonly firstPageRows: number; readonly step: number;
  readonly progressDelayMs: number; readonly readDelayMs: number; readonly farFrom: number; readonly farDelayMs: number;
  readonly never?: readonly string[]; readonly workspaces?: Readonly<Record<string, unknown>>;
};

export async function installProjects(page: Page, ephemeral = false, readOnly = false, withEntry = false, entryCount = 1, projectCount = 2, stream: StreamOptions | null = null) {
  await page.addInitScript(({ ephemeral, readOnly, withEntry, entryCount, projectCount, stream }) => {
    if (stream) Reflect.set(window, 'p3Stream', stream);
    // Emulates the version 2 backend contract: a preset exists only once saved, metadata carries
    // hasPreset and color, and a project without a session or preset opens with two clean panes.
    const workspace = (root: string, layout: 1 | 2 | 3 | 4 = 1) => ({ layout, columns: 60, rows: 40, activePane: 0, tallSide: 'left' as 'left' | 'right',
      panes: [0, 1, 2, 3].map(index => ({ id: `pane-${index}`, activeTabId: `${root}-tab-${index}`, tabs: [
        { id: `${root}-tab-${index}`, path: { kind: 'relative', value: index === 0 ? 'missing' : '' },
          view: { sort: 'name', direction: 'asc', foldersFirst: true, filter: '' }, scroll: { entryId: null, index: 0, intraRowOffset: 0 } },
      ] })) });
    type Stored = { id: string; name: string; rootPath: string; revision: number; color: string | null };
    const initial = (): ReturnType<typeof workspace> => ({ layout: 2, columns: 50, rows: 50, activePane: 0, tallSide: 'left',
      panes: [0, 1, 2, 3].map(index => ({ id: `pane-${index}`, activeTabId: `tab-${index}`, tabs: [
        { id: `tab-${index}`, path: { kind: 'relative', value: '' },
          view: { sort: 'name', direction: 'asc', foldersFirst: true, filter: '' }, scroll: { entryId: null, index: 0, intraRowOffset: 0 } },
      ] })) });
    const colors = ['teal', 'blue', 'violet', 'pink', 'red', 'amber', 'green', 'slate'];
    const a: Stored = { id: 'alpha', name: 'Alpha', rootPath: 'C:\\Alpha', revision: 0, color: null };
    const b: Stored = { id: 'beta', name: 'Beta', rootPath: 'C:\\Beta', revision: 0, color: null };
    const projects = new Map([['alpha', a], ['beta', b]]);
    // The fixture projects keep saved presets; only created projects start without one.
    const presets = new Map([['alpha', workspace('alpha')], ['beta', workspace('beta', 2)]]);
    for (let i = 2; i < projectCount; i++) {
      const id = `project-${i}`;
      projects.set(id, { id, name: `아주 긴 프로젝트 이름 ${i} · 디자인과 문서 정리`, rootPath: `C:\\Project-${i}`, revision: 0, color: null });
      presets.set(id, workspace(id));
    }
    const sessions = new Map<string, { revision: number; workspace: ReturnType<typeof workspace> }>();
    for (const [id, saved] of Object.entries(stream?.workspaces ?? {})) sessions.set(id, { revision: 0, workspace: saved as ReturnType<typeof workspace> });
    // The streamed listings (see StreamOptions): enumerated rows per request, and each pane's current request.
    const streamed = new Map<string, { path: string; enumerated: number }>();
    const paneListing = new Map<number, string>();
    const label = (path: string) => { const parts = path.split('\\'); return `${(parts.at(-2) ?? '').charAt(0)}${parts.at(-1) ?? ''}`; };
    const streamEntry = (path: string, index: number) => ({ id: `${label(path)}-${index}`, name: `${label(path)}-file-${String(index).padStart(4, '0')}.txt`, kind: 'file', sizeBytes: 0, modifiedAtMs: 0 });
    const pause = (milliseconds: number) => new Promise<void>(resolve => setTimeout(resolve, milliseconds));
    const streamReply = (options: StreamOptions, identity: unknown, listing: { path: string; enumerated: number }, offset: number, withRows: boolean) => ({ identity, batch: {
      offset, entries: withRows ? Array.from({ length: Math.max(0, Math.min(offset + 64, listing.enumerated) - offset) }, (_, index) => streamEntry(listing.path, offset + index)) : [],
      total: listing.enumerated, complete: listing.enumerated >= options.rows, capped: false, snapshotBytes: 128, capReason: null, revision: streamRevision(options, listing) } });
    // As the backend's worker: rows are listed in directory order as revision 1, and the folder is sorted once
    // it has been read in full, as revision 2. Every page read before that belongs to the old revision.
    const streamRevision = (options: StreamOptions, listing: { enumerated: number }) => listing.enumerated >= options.rows ? 2 : 1;
    const calls: { command: string; args: unknown }[] = [];
    const callbacks = new Map<number, (event: unknown) => void>();
    const listeners = new Map<string, Set<number>>();
    let operationClose = 'open';
    let closeAttempt = 0;
    let closeReply: Promise<void> | null = null;
    let releaseCloseReply: (() => void) | null = null;
    let callbackId = 0;
    const emit = (event: string, payload: unknown) => { for (const id of [...listeners.get(event) ?? []]) callbacks.get(id)?.({ event, id, payload }); };
    // The folder's rows; a p3Sync hook changes them and moves the revision.
    type Change = { insertAt: number; name: string } | { removeAt: number };
    type Hook = { insertAt?: number; name?: string; removeAt?: number; fullReason?: string };
    const rows = Array.from({ length: entryCount }, (_, index) => ({ id: `entry-${index}`, name: index === 0 ? '한글.txt' : `파일-${index}.txt`, kind: 'file', sizeBytes: 12, modifiedAtMs: 0 }));
    let revision = 0;
    // What a test changed in the folder: listed from the next read of it on.
    Reflect.set(window, 'p3ChangeRows', (at: number, removed: number, added: typeof rows) => { rows.splice(at, removed, ...added); revision++; });
    const tracked = new Set<string>();
    let pendingChange: Change | null = null;
    const changeOf = (hook: Hook): Change | null => hook.removeAt !== undefined ? { removeAt: hook.removeAt } : hook.insertAt !== undefined ? { insertAt: hook.insertAt, name: hook.name ?? 'inserted' } : null;
    const applyChange = (change: Change) => {
      if ('removeAt' in change) rows.splice(change.removeAt, 1);
      else rows.splice(change.insertAt, 0, { id: `inserted-${change.name}`, name: change.name, kind: 'file', sizeBytes: 12, modifiedAtMs: 0 });
      revision++;
    };
    let lastProjectId: string | null = 'alpha';
    let restoredOrder = false;
    const orderStorageKey = 'projectpane.test.project-order';
    // Opt-in stored sessions: a spec sets window.p3PersistSessions before loading so that saved
    // sessions and the last project survive a reload of the page, like the desktop store. With
    // window.p3PersistProjects the projects themselves do too, with what was created or edited.
    const sessionStorageKey = 'projectpane.test.sessions';
    let restoredSessions = false;
    const persistSessions = () => {
      if (Reflect.get(window, 'p3PersistSessions')) sessionStorage.setItem(sessionStorageKey, JSON.stringify({ lastProjectId, sessions: [...sessions],
        ...(Reflect.get(window, 'p3PersistProjects') ? { projects: [...projects], presets: [...presets] } : {}) }));
    };
    // Opt-in colors: a spec sets window.p3ProjectColors = { [projectId]: color } before loading.
    let colored = false;
    const metadata = (id: string) => {
      if (!colored) {
        colored = true;
        const given: Record<string, string> = Reflect.get(window, 'p3ProjectColors') ?? {};
        for (const [key, color] of Object.entries(given)) { const project = projects.get(key); if (project) projects.set(key, { ...project, color }); }
      }
      const project = projects.get(id);
      return project && { ...project, hasPreset: presets.has(id) };
    };
    // As the backend: no session file is normal and opens the preset or the initial workspace without a warning.
    // Opt-in damaged sessions: a spec sets window.p3SessionFaults = { [projectId]: code } before loading; such a
    // session is not used, the project opens read-only from its preset and the load warns with that code.
    const load = (id: string, source = 'session') => {
      const fault = (Reflect.get(window, 'p3SessionFaults') as Record<string, string> | undefined)?.[id];
      const stored = fault ? undefined : sessions.get(id), session = source === 'session' ? stored : undefined;
      if (!projects.has(id)) throw { code: 'not_found' };
      if (source === 'preset' && !presets.has(id)) throw { code: 'no_preset' };
      lastProjectId = id; persistSessions();
      const warnings = [...(readOnly && id === 'alpha' ? [{ code: 'recovered_workspace', projectId: id }] : []), ...(fault ? [{ code: fault, projectId: id }] : [])];
      return { project: metadata(id), workspace: session ? session.workspace : presets.get(id) ?? initial(),
        sessionRevision: stored?.revision ?? 0, source: session ? 'session' : 'preset', readOnly: (readOnly && id === 'alpha') || fault !== undefined, warnings };
    };
    Object.assign(window, { isTauri: true, p3Calls: calls, p3Sessions: sessions, p3Emit: emit, p3Close: () => emit('projectpane-close-requested', { attempt: ++closeAttempt, timeoutMs: 2500 }),
      p3OperationClose: (closeState: string) => { operationClose = closeState; emit('projectpane-operation-close', { closeState }); },
      p3HoldCloseReply: () => { closeReply = new Promise<void>(resolve => { releaseCloseReply = resolve; }); },
      p3ReleaseCloseReply: () => { releaseCloseReply?.(); closeReply = null; },
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} }, __TAURI_INTERNALS__: {
      transformCallback: (handler: (event: unknown) => void) => { callbackId++; callbacks.set(callbackId, handler); return callbackId; },
      invoke: async (command: string, args: { event?: string; handler?: number; eventId?: number; choice?: string; saved?: boolean; attempt?: number; request?: { paths?: string[]; expectedOrder?: string[]; projectIds?: string[]; projectId: string; expectedRevision: number; expectedProjectRevision: number; expectedSessionRevision: number; name: string; rootPath: string; color?: string | null; workspace?: ReturnType<typeof workspace>; source: string }; identity?: { pane: number }; path?: string; offset?: number | null; entryId?: string }) => {
        calls.push({ command, args: structuredClone(args) });
        const request = args?.request;
        const streaming = Reflect.get(window, 'p3Stream') as StreamOptions | undefined;
        if (streaming && ['start_listing', 'read_listing', 'cancel_listing', 'locate_entry'].includes(command)) {
          const identity = args.identity as { pane: number; requestId: string };
          if (command === 'cancel_listing') { streamed.delete(identity.requestId); return; }
          if (command === 'start_listing') {
            const path = args.path ?? '';
            if (streaming.never?.includes(path)) return new Promise(() => {});
            // The backend keeps one listing per pane: this start ends the pane's earlier one.
            const previous = paneListing.get(identity.pane);
            if (previous) streamed.delete(previous);
            paneListing.set(identity.pane, identity.requestId);
            const listing = { path, enumerated: 0 };
            streamed.set(identity.requestId, listing);
            await pause(streaming.startDelayMs);
            if (!streamed.has(identity.requestId)) throw { code: 'stale_request' };
            listing.enumerated = Math.min(streaming.rows, streaming.firstPageRows);
            return streamReply(streaming, args.identity, listing, 0, true);
          }
          const listing = streamed.get(identity.requestId);
          if (!listing) throw { code: 'stale_request' };
          if (command === 'locate_entry') {
            const match = /^(.*)-(\d+)$/.exec(args.entryId ?? '');
            const index = match && match[1] === label(listing.path) ? Number(match[2]) : -1;
            return { identity: args.identity, revision: streamRevision(streaming, listing), index: index >= 0 && index < listing.enumerated ? index : null };
          }
          const offset = args.offset ?? null;
          if (offset === null) {
            await pause(streaming.progressDelayMs);
            if (!streamed.has(identity.requestId)) throw { code: 'stale_request' };
            // The read that ends the enumeration answers for the sorted view from its top, without rows.
            const offset = listing.enumerated;
            listing.enumerated = Math.min(streaming.rows, listing.enumerated + streaming.step);
            return streamReply(streaming, args.identity, listing, listing.enumerated >= streaming.rows ? 0 : offset, false);
          }
          if (offset > listing.enumerated) throw { code: 'invalid_request' };
          await pause(offset >= streaming.farFrom ? streaming.farDelayMs : streaming.readDelayMs);
          if (!streamed.has(identity.requestId)) throw { code: 'stale_request' };
          return streamReply(streaming, args.identity, listing, offset, true);
        }
        if (command === 'plugin:event|listen' && args.event && args.handler !== undefined) { listeners.set(args.event, (listeners.get(args.event) ?? new Set<number>()).add(args.handler)); return args.handler; }
        if (command === 'list_copy_jobs') return [];
        if (command === 'get_operation_state') return { operations: [], closeState: operationClose, available: operationClose === 'open', progress: null };
        if (command === 'operation_close_choice') { operationClose = args.choice === 'continue' ? 'open' : ['exit_without_results', 'leave_edits'].includes(args.choice as string) ? 'stopping' : args.choice === 'upload_edits' ? operationClose : 'waiting'; await closeReply; return; }
        if (command === 'project_close_ready') { if (!args.saved) emit('projectpane-close-failed', { attempt: args.attempt }); return; }
        if (command === 'plugin:event|unlisten') { listeners.get(args.event!)?.delete(args.eventId!); return; }
        // Opt-in pushed changes: a spec sets window.p3Push = { watch, operations, copyJobs } before loading; default polls.
        if (command === 'startup_config') {
          const push = Reflect.get(window, 'p3Push');
          // As on a PC where the app was never used: a spec sets window.p3FirstLanguage to the language of its Windows.
          const firstLanguage = Reflect.get(window, 'p3FirstLanguage');
          return { folders: ephemeral ? ['C:\\Temporary'] : [], error: null, warnings: [], ...(push ? { push } : {}), ...(firstLanguage ? { firstLanguage } : {}) };
        }
        if (command === 'list_projects') {
          if (!restoredOrder && Reflect.get(window, 'p3PersistOrder')) {
            restoredOrder = true;
            const stored = sessionStorage.getItem(orderStorageKey);
            const order: unknown = stored ? JSON.parse(stored) : null;
            if (Array.isArray(order) && order.length === projects.size && new Set(order).size === order.length && order.every(id => projects.has(id))) {
              const ordered = order.map(id => projects.get(id)!); projects.clear();
              for (const project of ordered) projects.set(project.id, project);
            }
          }
          if (!restoredSessions && Reflect.get(window, 'p3PersistSessions')) {
            restoredSessions = true;
            const stored = sessionStorage.getItem(sessionStorageKey);
            if (stored) {
              const saved = JSON.parse(stored) as { lastProjectId: string | null; sessions: [string, { revision: number; workspace: ReturnType<typeof workspace> }][];
                projects?: [string, Stored][]; presets?: [string, ReturnType<typeof workspace>][] };
              if (saved.projects) { projects.clear(); for (const [id, project] of saved.projects) projects.set(id, project); }
              if (saved.presets) { presets.clear(); for (const [id, preset] of saved.presets) presets.set(id, preset); }
              for (const [id, session] of saved.sessions) if (projects.has(id)) sessions.set(id, session);
              if (saved.lastProjectId === null || projects.has(saved.lastProjectId)) lastProjectId = saved.lastProjectId;
            }
          }
          return { projects: [...projects.keys()].map(metadata), lastProjectId, warnings: [] };
        }
        if (command === 'reorder_projects' && request) {
          if (Reflect.get(window, 'p3HoldReorder')) await new Promise<void>(resolve => Reflect.set(window, 'p3ReleaseReorder', resolve));
          if (Reflect.get(window, 'p3FailReorder')) throw { code: 'io_error' };
          const current = [...projects.keys()], expected = request.expectedOrder, next = request.projectIds;
          if (!expected || JSON.stringify(expected) !== JSON.stringify(current)) throw { code: 'revision_conflict' };
          if (!next || next.length !== current.length || new Set(next).size !== next.length || next.some(id => !projects.has(id))) throw { code: 'invalid_request' };
          const ordered = next.map(id => projects.get(id)!); projects.clear();
          for (const project of ordered) projects.set(project.id, project);
          if (Reflect.get(window, 'p3PersistOrder')) sessionStorage.setItem(orderStorageKey, JSON.stringify(next));
          return { projectIds: [...next] };
        }
        if (command === 'classify_project_roots' && request?.paths) {
          const kinds: Record<string, string> = Reflect.get(window, 'p3RootKinds') ?? {};
          const reply = request.paths.map(path => ({ path, kind: kinds[path] ?? (/^\\\\(?:wsl\$|wsl\.localhost)\\/i.test(path) ? 'wsl' : path.startsWith('\\\\') ? 'network' : /^[A-Za-z]:\\/.test(path) ? 'windows' : 'unknown') }));
          if (Reflect.get(window, 'p3HoldRootKinds')) {
            Reflect.set(window, 'p3HoldRootKinds', false);
            await new Promise<void>(resolve => Reflect.set(window, 'p3ReleaseRootKinds', resolve));
          }
          if (Reflect.get(window, 'p3RootKindError')) throw { code: 'io_error' };
          return reply;
        }
        if (command === 'list_favorites') return { schemaVersion: 1, revision: 0, folders: [] };
        if (command === 'load_project' && request) return load(request.projectId, request.source);
        if (command === 'save_project_session' && request) {
          const project = projects.get(request.projectId);
          const revision = sessions.get(request.projectId)?.revision ?? 0;
          if (Reflect.get(window, 'p3FailSave') || (readOnly && request.projectId === 'alpha') || !project || project.revision !== request.expectedProjectRevision || revision !== request.expectedSessionRevision) throw { code: 'revision_conflict' };
          if (!request.workspace) throw { code: 'invalid_request' };
          sessions.set(project.id, { revision: revision + 1, workspace: request.workspace }); persistSessions();
          return { projectId: project.id, projectRevision: project.revision, sessionRevision: revision + 1 };
        }
        if (command === 'create_project' && request) {
          if ('preset' in request || (request.color != null && !colors.includes(request.color))) throw { code: 'invalid_request' };
          // No preset. A given workspace (a recovered one saved as a new project) becomes the first session.
          const id = `created-${projects.size}`;
          projects.set(id, { id, name: request.name, rootPath: request.rootPath, revision: 0, color: request.color ?? null });
          if (request.workspace) sessions.set(id, { revision: 1, workspace: request.workspace });
          return load(id);
        }
        if (command === 'duplicate_project' && request) {
          const original = projects.get(request.projectId), preset = presets.get(request.projectId), working = sessions.get(request.projectId);
          if (!original) throw { code: 'not_found' };
          if (original.revision !== request.expectedRevision) throw { code: 'revision_conflict' };
          // The copy keeps the preset and color and opens with the original's working state.
          const id = `copy-${projects.size}`;
          projects.set(id, { ...original, id, name: request.name, revision: 0 });
          if (preset) presets.set(id, preset);
          if (working) sessions.set(id, { revision: 1, workspace: working.workspace });
          return load(id);
        }
        if (command === 'edit_project' && request) {
          const old = projects.get(request.projectId);
          if (!old || old.revision !== request.expectedRevision) throw { code: 'revision_conflict' };
          const rebase = (value: ReturnType<typeof workspace>) => ({ ...value, panes: value.panes.map(pane => ({ ...pane, tabs: pane.tabs.map(tab => ({ ...tab, path: tab.path.kind === 'relative' ? { kind: 'absolute', value: old.rootPath + (tab.path.value ? '\\' + tab.path.value : '') } : tab.path })) })) });
          const preset = presets.get(old.id);
          if (preset) presets.set(old.id, rebase(preset));
          const session = sessions.get(old.id);
          if (session) sessions.set(old.id, { revision: session.revision + 1, workspace: rebase(session.workspace) });
          projects.set(old.id, { ...old, name: request.name, rootPath: request.rootPath, revision: old.revision + 1 });
          return load(old.id);
        }
        if ((command === 'rename_project' || command === 'save_project_preset') && request) {
          const old = projects.get(request.projectId);
          if (!old || old.revision !== request.expectedRevision) throw { code: 'revision_conflict' };
          const project = { ...old, name: command === 'rename_project' ? request.name : old.name, revision: old.revision + 1 };
          projects.set(project.id, project);
          if (command === 'save_project_preset') { if (!request.workspace) throw { code: 'invalid_request' }; presets.set(project.id, request.workspace); }
          return metadata(project.id);
        }
        if ((command === 'delete_project_preset' || command === 'set_project_color') && request) {
          const old = projects.get(request.projectId);
          if (!old) throw { code: 'not_found' };
          if (old.revision !== request.expectedRevision) throw { code: 'revision_conflict' };
          if (command === 'delete_project_preset') { if (!presets.delete(old.id)) throw { code: 'no_preset' }; }
          else if (request.color === undefined || (request.color !== null && !colors.includes(request.color))) throw { code: 'invalid_request' };
          projects.set(old.id, { ...old, revision: old.revision + 1, color: command === 'set_project_color' ? request.color ?? null : old.color });
          return metadata(old.id);
        }
        if (command === 'remove_project' && request) { projects.delete(request.projectId); presets.delete(request.projectId); sessions.delete(request.projectId); if (lastProjectId === request.projectId) lastProjectId = null; persistSessions(); return { removedProjectId: request.projectId }; }
        if (command === 'cancel_listing') return;
        if (command === 'locate_entry') {
          const index = rows.findIndex(row => row.id === args.entryId);
          return { identity: args.identity, revision, index: withEntry && index >= 0 ? index : null };
        }
        if (command === 'start_listing' && args.path?.endsWith('missing')) throw { code: 'not_found' };
        // Opt-in incremental sync: a spec sets window.p3Sync = { insertAt, name } or { removeAt } (answered by sync_listing as
        // one applied change) or { fullReason, insertAt?, name?, removeAt? } (sync_listing says to read the folder in full).
        // A change not yet applied by a sync reaches the rows with the next start_listing. Each hook answers once; with
        // none set sync_listing reports nothing changed. A listing started without trackChanges, or one answered after
        // window.p3NotTrackedOnce was set, is "not_tracked".
        if (command === 'sync_listing') {
          const untracked = Reflect.get(window, 'p3NotTrackedOnce'); Reflect.deleteProperty(window, 'p3NotTrackedOnce');
          if (untracked || !tracked.has(JSON.stringify(args.identity))) return { identity: args.identity, revision, total: rows.length, applied: 0, fullReason: 'not_tracked' };
          const hook = Reflect.get(window, 'p3Sync') as Hook | undefined;
          if (!hook) return { identity: args.identity, revision, total: rows.length, applied: 0, fullReason: null };
          Reflect.deleteProperty(window, 'p3Sync');
          const change = changeOf(hook);
          if (hook.fullReason) { pendingChange = change; return { identity: args.identity, revision, total: rows.length, applied: 0, fullReason: hook.fullReason }; }
          if (change) applyChange(change);
          return { identity: args.identity, revision, total: rows.length, applied: change ? 1 : 0, fullReason: null };
        }
        if (command === 'start_listing' && !args.path?.endsWith('missing')) {
          if ((args as { trackChanges?: boolean }).trackChanges === true) tracked.add(JSON.stringify(args.identity)); else tracked.delete(JSON.stringify(args.identity));
          const hook = Reflect.get(window, 'p3Sync') as Hook | undefined;
          if (hook && !hook.fullReason && changeOf(hook)) { Reflect.deleteProperty(window, 'p3Sync'); pendingChange = changeOf(hook); }
          if (pendingChange) { applyChange(pendingChange); pendingChange = null; }
        }
        if (command === 'start_listing' || command === 'read_listing' || command === 'set_listing_view') return { identity: args.identity, batch: { offset: args.offset ?? 0,
          entries: withEntry ? rows.slice(args.offset ?? 0, (args.offset ?? 0) + 64) : [],
          total: withEntry ? rows.length : 0, complete: true, capped: false, snapshotBytes: 128, capReason: null, revision } };
        // Opt-in watch service: a spec sets window.p3Watch = { changed: [], unavailable: [] } to answer poll_watch.
        // A path in `changed` reports its bit once; a path in `unavailable` keeps reporting it. Default stays "reject".
        if (command === 'poll_watch') {
          const watch = Reflect.get(window, 'p3Watch') as { changed: string[]; unavailable: string[] } | undefined;
          const paths = (args as { paths?: string[] }).paths ?? [];
          if (watch) {
            let changed = 0, unavailable = 0;
            paths.forEach((path, slot) => {
              if (watch.unavailable.includes(path)) unavailable |= 1 << slot;
              else if (watch.changed.includes(path)) { changed |= 1 << slot; }
            });
            watch.changed = watch.changed.filter(path => !paths.includes(path));
            return { changed, unavailable };
          }
        }
        throw { code: 'unavailable' };
      },
    } });
  }, { ephemeral, readOnly, withEntry, entryCount, projectCount, stream });
}
