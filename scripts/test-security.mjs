import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { test } from 'node:test';

const readJson = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url), 'utf8'));
const config = readJson('../src-tauri/tauri.conf.json');
const p2Commands = [
  'list_archive_tools', 'launch_archive_tool', 'startup_config', 'start_listing', 'read_listing', 'cancel_listing',
  'set_listing_view', 'sync_listing', 'locate_entry', 'find_entry', 'activate_entry', 'release_info', 'set_window_project', 'set_window_theme', 'show_window_menu', 'start_name_search', 'read_name_search', 'cancel_name_search', 'read_tree_folder', 'cancel_tree_read', 'close_tree', 'export_to_explorer', 'import_from_explorer', 'mark_cut_clipboard', 'clipboard_sequence', 'clipboard_state',
  'list_static_verbs', 'run_static_verb', 'show_folder_menu', 'open_folder_in', 'open_items_in', 'installed_menu_programs', 'list_extension_items', 'run_extension_item', 'warm_shell_menu', 'prepare_shell_menu', 'file_icons',
  'pick_folder', 'pick_key_file', 'list_places', 'place_details',
];
const projectCommands = [
  'list_favorites', 'save_favorites',
  'list_projects', 'reorder_projects', 'create_project', 'load_project', 'edit_project', 'rename_project',
  'duplicate_project', 'remove_project', 'save_project_preset', 'delete_project_preset', 'set_project_color',
  'save_project_session', 'project_close_ready',
];
const operationCommands = ['get_operation_state', 'prepare_operation', 'capture_transfer', 'prepare_transfer', 'execute_operation', 'cancel_operation', 'discard_operation', 'get_operation_report', 'forget_operation', 'operation_close_choice'];
const copyCommands = ['begin_copy_capture', 'append_copy_capture', 'seal_copy_capture', 'discard_copy_capture', 'capture_copy_clipboard', 'publish_copy_capture', 'export_copy_capture', 'begin_copy_job', 'get_copy_job', 'list_copy_jobs', 'cancel_copy_job', 'read_copy_job_outcomes', 'begin_delete_job', 'describe_copy_capture'];
const updateCommands = ['update_status', 'check_update', 'download_update', 'cancel_update_download', 'install_update', 'open_update_page'];
const rootCommands = ['classify_project_roots'];
// The local diagnostic log: its folder, opening it, and the window's own failures.
const diagnosticCommands = ['log_location', 'open_log_folder', 'record_client_event'];
// Servers over SSH: the list of them, their connections, what a login asks, their files, and those that are edited here.
const remoteCommands = ['list_servers', 'save_server', 'remove_server', 'connect_server', 'disconnect_server', 'server_start_folder', 'open_server_terminal', 'save_server_favorite', 'remove_server_favorite', 'set_server_tabs', 'forget_server_login', 'try_server', 'end_server_trial', 'login_prompts', 'answer_login_prompt', 'outdated_ssh_version', 'open_optional_features',
  'plan_transfer', 'start_transfer', 'cancel_transfer', 'list_transfers', 'read_transfer_outcomes', 'remote_create', 'remote_rename', 'remote_move', 'remote_delete', 'remote_set_mode',
  'begin_edit', 'cancel_edit_opening', 'list_edits', 'reopen_edit', 'resolve_edit', 'compare_edit', 'upload_edit', 'finish_edit', 'discard_edit'];
const appCommands = [...p2Commands, ...projectCommands, ...rootCommands, ...operationCommands, ...copyCommands, ...updateCommands, ...diagnosticCommands, ...remoteCommands, 'poll_watch'].sort();
const eventPermissions = ['core:event:allow-listen', 'core:event:allow-unlisten'];
// The custom title bar: its window buttons, and dragging or double-clicking the bar (data-tauri-drag-region).
const windowPermissions = ['core:window:allow-minimize', 'core:window:allow-toggle-maximize', 'core:window:allow-internal-toggle-maximize',
  'core:window:allow-is-maximized', 'core:window:allow-close', 'core:window:allow-start-dragging'];

test('updater accepts version-bound signatures and a fixed public HTTPS feed only', () => {
  const updater = config.plugins.updater;
  assert.equal(updater.requireSignedVersion, true);
  assert.equal(updater.allowDowngrades, false);
  assert.deepEqual(updater.endpoints, ['https://github.com/swallow-kim/projectpane-public/releases/latest/download/latest.json']);
  assert.equal(updater.windows.installMode, 'passive');
  assert.notEqual(updater.dangerousInsecureTransportProtocol, true);
  assert.notEqual(updater.dangerousAcceptInvalidCerts, true);
  assert.notEqual(updater.dangerousAcceptInvalidHostnames, true);
});

test('Cargo owns the worker bundle and notice paths retain their relative links', () => {
  assert.equal(config.bundle.externalBin, undefined, 'the Cargo bin must not be bundled a second time as a sidecar');
  for (const [source, destination] of Object.entries(config.bundle.resources)) {
    const relative = source.startsWith('../') ? source.slice(3) : `src-tauri/${source}`;
    assert.equal(destination, `licenses/${relative}`);
  }
  const version = readJson('../package.json').version;
  assert.equal(config.version, version);
  assert.equal(readJson('../package-lock.json').packages[''].version, version);
  const manifest = readFileSync(new URL('../src-tauri/Cargo.toml', import.meta.url), 'utf8');
  assert.equal(manifest.match(/^version = "([^"]+)"/m)?.[1], version);
});

test('Shell unit tests cannot replace or inspect the interactive system clipboard', () => {
  // OleGetClipboard returns a live wrapper, not a durable backup after replacement.
  // Test the bounded CF_HDROP parser and IDataObject directly; use a separate
  // disposable Windows session for live clipboard/Explorer acceptance tests.
  for (const file of ['explorer.rs', 'explorer/context_menu.rs']) {
    const source = readFileSync(new URL(`../src-tauri/src/platform/${file}`, import.meta.url), 'utf8');
    const tests = source.split(/#\[cfg\(test\)\]\s*mod tests\s*\{/)[1];
    assert.ok(tests, 'Shell regression tests must remain present');
    assert.doesNotMatch(tests, /\b(?:OleGetClipboard|OleSetClipboard|OleFlushClipboard|clipboard_paths|copy_to_clipboard|InvokeCommand|TrackPopupMenuEx|SendInput)\s*\(/);
  }
});

test('external move protocol remains test-only and never obtains the user clipboard', () => {
  const root = readFileSync(new URL('../src-tauri/src/platform/explorer.rs', import.meta.url), 'utf8');
  assert.match(root, /#\[cfg\(test\)\]\s*pub\(crate\) mod external_move;/);
  for (const file of ['external_move.rs', 'external_move/tests.rs']) {
    const source = readFileSync(new URL(`../src-tauri/src/platform/explorer/${file}`, import.meta.url), 'utf8');
    assert.doesNotMatch(source, /\b(?:OleGetClipboard|OleSetClipboard|OleFlushClipboard|clipboard_paths|copy_to_clipboard|SendInput)\s*\(/);
    if (file === 'external_move.rs') assert.doesNotMatch(source, /\b(?:rename|remove_file|remove_dir_all|copy)\s*\(/);
  }
});

test('guarded external move service and executor are absent from product builds', () => {
  for (const [path, module] of [
    ['services/operations/runtime/mod.rs', 'external_move'],
    ['platform/file_operations/mod.rs', 'guarded_move'],
  ]) {
    const source = readFileSync(new URL(`../src-tauri/src/${path}`, import.meta.url), 'utf8');
    assert.match(source, new RegExp(`#\\[cfg\\(test\\)\\]\\s*(?:pub\\(crate\\) )?mod ${module};`));
  }
  for (const path of [
    'services/operations/runtime/external_move.rs',
    'services/operations/runtime/external_move/tests.rs',
    'services/operations/runtime/external_move/boundary_tests.rs',
    'platform/file_operations/guarded_move.rs',
  ]) {
    const source = readFileSync(new URL(`../src-tauri/src/${path}`, import.meta.url), 'utf8');
    assert.doesNotMatch(source, /\b(?:OleGetClipboard|OleSetClipboard|OleFlushClipboard|clipboard_paths|copy_to_clipboard|SendInput)\s*\(/);
  }
});

test('installer refuses busy targets and cannot invoke legacy force-close or delete app data', () => {
  assert.equal(config.bundle.windows.allowDowngrades, false);
  assert.equal(config.bundle.windows.nsis.installMode, 'currentUser');
  assert.equal(config.bundle.windows.nsis.template, 'installer/template.nsi');
  assert.equal(config.bundle.windows.nsis.installerHooks, 'installer/safety.nsh');
  const template = readFileSync(new URL('../src-tauri/installer/template.nsi', import.meta.url), 'utf8');
  const guard = readFileSync(new URL('../src-tauri/installer/safety.nsh', import.meta.url), 'utf8');
  assert.equal(/!insertmacro CheckIfAppIsRunning|ExecWait '\$R1'|RmDir\s+\/r(?:\s|$)/i.test(template), false);
  assert.doesNotMatch(guard, /RmShutdown|TerminateProcess|taskkill/i);
  for (const section of ['Install', 'Uninstall']) {
    const body = template.match(new RegExp(`Section ${section}\\r?\\n([\\s\\S]*?)SectionEnd`))?.[1];
    assert.ok(body);
    const host = body.indexOf('!insertmacro ProjectPaneCheckClosed "$INSTDIR\\${MAINBINARYNAME}.exe"');
    const worker = body.indexOf('!insertmacro ProjectPaneCheckClosed "$INSTDIR\\projectpane-read-worker.exe"');
    const mutation = body.search(/^  (?:File |Delete )/m);
    assert.ok(host >= 0 && worker > host && mutation > worker, `${section} must guard both targets before mutation`);
  }
});

test('maintenance offers a safe update and rechecks versions for silent installers', () => {
  const template = readFileSync(new URL('../src-tauri/installer/template.nsi', import.meta.url), 'utf8');
  const maintenance = template.slice(template.indexOf('Var InstalledVersion'), template.indexOf('; 5. Choose install directory page'));
  assert.doesNotMatch(maintenance, /NSD_CreateRadioButton|ExecWait|ExecShell|DeleteReg|Delete /);
  assert.match(maintenance, /ReadRegStr \$InstalledVersion SHCTX "\$\{UNINSTKEY\}" "DisplayVersion"/);
  assert.match(maintenance, /Pop \$MaintenanceComparison/);
  assert.match(template, /현재 설치 버전 \(레지스트리\): \$InstalledVersionLabel/);
  assert.match(template, /이번 설치 버전: \$\{VERSION\}/);
  const checks = template.match(/Section EarlyChecks\r?\n([\s\S]*?)SectionEnd/)?.[1];
  assert.match(checks, /Call DetectMaintenance[\s\S]*Call MaintenanceCheck/);
  assert.match(checks, /SetErrorLevel 2\s+Abort/);
});

test('installer is in English where Windows is in none of its languages', () => {
  // NSIS takes the first of its languages then.
  assert.deepEqual(config.bundle.windows.nsis.languages, ['English', 'Korean']);
});

test('only the local main window receives the explicit application permissions', () => {
  const files = readdirSync(new URL('../src-tauri/capabilities/', import.meta.url));
  assert.deepEqual(files, ['main.json']);
  const capability = readJson('../src-tauri/capabilities/main.json');
  assert.equal(capability.local, true);
  assert.equal(capability.remote, undefined);
  assert.deepEqual(capability.windows, ['main']);
  assert.equal(capability.webviews, undefined);
  assert.deepEqual([...capability.permissions].sort(), [
    ...appCommands.map((name) => `allow-${name.replaceAll('_', '-')}`),
    ...eventPermissions,
    ...windowPermissions,
  ].sort());
  assert.equal(config.app.security.capabilities, undefined);
});

test('packaged CSP allows only local scripts and IPC connections', () => {
  const directives = new Map(config.app.security.csp.split(';').map((part) => {
    const [name, ...values] = part.trim().split(/\s+/);
    return [name, values];
  }));
  assert.deepEqual(directives.get('default-src'), ["'self'"]);
  assert.deepEqual(directives.get('script-src'), ["'self'"]);
  assert.deepEqual(directives.get('connect-src'), ['ipc:', 'http://ipc.localhost']);
  assert.equal(config.app.security.dangerousDisableAssetCspModification, undefined);
  assert.equal(config.app.security.assetProtocol, undefined);
  assert.equal(config.app.withGlobalTauri, undefined);
  assert.equal(config.app.windows.length, 1);
  assert.equal(config.app.windows[0].create, false);
  assert.equal(config.app.windows[0].url, undefined);
});

test('Windows accepts native file drops through the guarded copy preview', () => {
  assert.equal(config.app.windows[0].dragDropEnabled, true);
});

test('the main window draws its own title bar and keeps the native shadow and resize borders', () => {
  assert.equal(config.app.windows[0].decorations, false);
  assert.equal(config.app.windows[0].shadow, true);
  assert.equal(config.app.windows[0].resizable, undefined);
});

test('custom command permissions are generated through AppManifest', () => {
  const build = readFileSync(new URL('../src-tauri/build.rs', import.meta.url), 'utf8');
  const manifest = build.match(/AppManifest::new\(\)\.commands\(&\[([\s\S]*?)\]\)/);
  assert.ok(manifest, 'application commands must have generated permissions');
  const names = [...manifest[1].matchAll(/"([a-z0-9_]+)"/g)]
    .map((match) => match[1]).sort();
  assert.deepEqual(names, appCommands);
});

test('registered IPC commands match the explicit listing, project and operation contracts', () => {
  const desktop = readFileSync(new URL('../src-tauri/src/desktop/mod.rs', import.meta.url), 'utf8');
  const handler = desktop.match(/tauri::generate_handler!\[([\s\S]*?)\]/);
  assert.ok(handler);
  const registered = [...handler[1].matchAll(/(?:commands|projects|project_roots|operations|operation_close|copy_jobs|watch|explorer|places|archive_tools|updates|diagnostics|remote|remote_files|remote_edits)::([a-z0-9_]+)/g)]
    .map((match) => match[1]).sort();
  assert.deepEqual(registered, appCommands);
  const projects = readFileSync(new URL('../src-tauri/src/desktop/projects.rs', import.meta.url), 'utf8');
  const defined = [...projects.matchAll(/#\[tauri::command\]\s+pub\s+(?:async\s+)?fn\s+([a-z0-9_]+)/g)]
    .map((match) => match[1]).sort();
  assert.deepEqual(defined, [...projectCommands].sort());
  const roots = readFileSync(new URL('../src-tauri/src/desktop/project_roots.rs', import.meta.url), 'utf8');
  const rootDefined = [...roots.matchAll(/#\[tauri::command\]\s+pub\s+(?:async\s+)?fn\s+([a-z0-9_]+)/g)].map(match => match[1]).sort();
  assert.deepEqual(rootDefined, rootCommands);
  const operations = ['operations.rs', 'operation_close.rs'].map(file => readFileSync(new URL(`../src-tauri/src/desktop/${file}`, import.meta.url), 'utf8')).join('\n');
  const mutations = [...operations.matchAll(/#\[tauri::command\]\s+pub\s+(?:async\s+)?fn\s+([a-z0-9_]+)/g)].map(match => match[1]).sort();
  assert.deepEqual(mutations, [...operationCommands].sort());
  const diagnostics = readFileSync(new URL('../src-tauri/src/desktop/diagnostics.rs', import.meta.url), 'utf8');
  const logDefined = [...diagnostics.matchAll(/#\[tauri::command\]\s+pub\s+(?:async\s+)?fn\s+([a-z0-9_]+)/g)].map(match => match[1]).sort();
  assert.deepEqual(logDefined, [...diagnosticCommands].sort());
  // Every diagnostic command answers the main window only, and the window's events are bounded and redacted.
  assert.equal(diagnostics.match(/main_window\(&window\)\?/g)?.length, 3);
  assert.match(diagnostics, /deny_unknown_fields/);
  assert.match(diagnostics, /CLIENT_EVENT_BUDGET/);
  assert.match(diagnostics, /redact_detail/);
  const remote = ['remote.rs', 'remote_files.rs', 'remote_edits.rs'].map(file => readFileSync(new URL(`../src-tauri/src/desktop/${file}`, import.meta.url), 'utf8')).join('\n');
  const remoteDefined = [...remote.matchAll(/#\[tauri::command\]\s+pub\s+(?:async\s+)?fn\s+([a-z0-9_]+)/g)].map(match => match[1]).sort();
  assert.deepEqual(remoteDefined, [...remoteCommands].sort());
  assert.equal(remote.match(/main_window\(&window\)\?/g)?.length, remoteCommands.length);
});

test('project root classification remains bounded, read-only and main-window only', () => {
  const ipc = readFileSync(new URL('../src-tauri/src/desktop/project_roots.rs', import.meta.url), 'utf8');
  const core = readFileSync(new URL('../src-tauri/src/platform/project_roots.rs', import.meta.url), 'utf8');
  assert.match(ipc, /window\.label\(\) != "main"/);
  assert.match(ipc, /deny_unknown_fields/);
  assert.match(ipc, /Semaphore::const_new\(1\)/);
  assert.match(ipc, /spawn_blocking/);
  assert.match(core, /MAX_ROOTS: usize = 512/);
  assert.match(core, /MAX_ROOT_BYTES: usize = 256 \* 1024/);
  assert.match(core, /GetDriveTypeW\(root\.as_ptr\(\)\)/);
  assert.doesNotMatch(core, /\b(?:CreateFileW|FindFirstFileW|read_dir|write|remove_file|remove_dir_all|rename)\s*\(/);
  const projects = readFileSync(new URL('../src-tauri/src/desktop/projects.rs', import.meta.url), 'utf8');
  assert.match(projects, /window\.label\(\) != "main"/);
  assert.match(projects, /pub async fn reorder_projects[\s\S]*?execute\(window, state, \|service\| service\.reorder\(request\)\)/);
});

test('broad core, event emission, filesystem and opener permissions remain unavailable', () => {
  const capability = readJson('../src-tauri/capabilities/main.json');
  for (const permission of capability.permissions) {
    assert.equal(typeof permission, 'string');
    assert.doesNotMatch(permission, /(?:default|\*|^(?:fs|opener|shell):)/);
  }
  assert.deepEqual(capability.permissions.filter((permission) => permission.startsWith('core:')).sort(), [...eventPermissions, ...windowPermissions].sort());
});
