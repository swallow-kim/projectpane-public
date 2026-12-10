# ProjectPane 1.11.0 validation

This release moves the Windows menu (Shift+right-click, Ctrl+Shift+F10, "Windows menu") out of the app. The menu is now built and shown by a separate helper process, `projectpane-read-worker.exe --shell-menu`. Windows shell extension DLLs and their memory are loaded in the helper, not in the app. If an extension crashes or hangs while the menu is being built, the app keeps running and shows a message, and the next time the menu is opened a fresh helper starts. The helper starts the first time it is needed and stays until the app closes. After 3 abnormal helper exits in one run, warm-up and prebuild are skipped, but a Windows menu the user opens is still tried with a new helper. Building the menu is limited to 10 seconds; there is no limit while the user is choosing. If the app is not the foreground window when the menu is ready, the menu is not shown (this used to be reported as busy). A new phase, "invoking", is reported while the chosen command is handed to the extension. The helper is per-monitor-v2 DPI aware, set when it starts. No settings changed and no dependency was added; the only additions are extra features of an existing Windows API crate (`Win32_System_ProcessStatus` for a measurement test and `Win32_UI_HiDpi` for the helper's DPI mode) and tokio's `test-util` as a development feature.

Product commit of the checks below: `0b5f023`, the commit before this record, which is the last code commit of the `shell-menu-host` branch. The checks ran on that commit plus the release preparation changes that are committed together with this record (version 1.11.0, notices, changelog, guide, README and this record), which contain no code. Nothing here was checked on an installed app; the figures below are automated checks, one prototype check and one local package check, and none of the desktop checks listed under "Not done" was done.

## Gate before implementation

A prototype check on the Windows development machine confirmed that a menu owned by a separate process appears at the requested position, takes the foreground when the app calls `AllowSetForegroundWindow`, returns focus to the app window when it closes, and closes on a click outside it. It was run over a remote desktop session, the click outside was sent by a script and not by a person, and only a display scale of 100% was used.

## Native tests

Two native tests that show a real menu are marked ignored. They were run on an unlocked desktop: 2 passed, and 2 passed again after the DPI fix below.

- The menu window belongs to the helper process, and focus returns to the test window after the menu is cancelled.
- Killing the helper while the menu is up removes the menu and leaves the parent window responsive.

No menu command was executed in any test.

## Measurement

Release build of the helper, 3 runs of `shell_host_memory_after_warm`:

- After start: 7.3 MB working set, 1.9 MB private memory.
- After the first menu build: 49.8 to 50.3 MB working set, 33.2 MB private memory; the build took 766 to 1322 ms (1322 ms was the first, cold run).
- After the second menu build: 51.5 to 52.4 MB working set, 34.8 to 35.6 MB private memory; the build took 137 to 149 ms.

This was measured with the helper started by a test, not inside an installed app.

## Local package check

An unsigned local NSIS installer was built. Its file list is identical to the 1.10.0 installer. `src-tauri/installer/template.nsi`, `scripts/verify-nsis-payload.mjs` and `src-tauri/tauri.conf.json` had not changed on this branch before the release preparation commit. The payload verification script stops at its local-build-path check on a local build that is not path-remapped; the signed release build is remapped and must pass that check.

This check found one defect, which is fixed: the helper inside the installer is built with the desktop feature and did not carry the DPI setting from its manifest. The helper now sets the mode itself when it starts, and a test checks it in both builds.

## Automated checks

Run once on the Windows development machine with the version already at 1.11.0, one command at a time. No CI workflow result is claimed.

- Typecheck passed. Production build passed (the existing warning about a chunk above 500 kB only).
- Vitest: 65 files, 804 tests passed. Node/security scripts: 29 passed (`node --test` on the local-memory, security and evidence scripts), 0 failed.
- Rust formatting check (`cargo fmt -- --check`) passed. `cargo clippy --locked --all-targets -- -D warnings` and `cargo clippy --locked --all-targets --features desktop -- -D warnings` reported 0 warnings. `cargo clippy --locked --lib --target x86_64-unknown-linux-gnu -- -D warnings` reported 0 warnings.
- `cargo test --locked`: the first full run stopped at the library tests with one failure, `platform::file_operations::move_tree_tests::settled_folders_are_not_rescanned_on_every_callback` (684 passed, 1 failed, 48 ignored), a known timing-sensitive test. It passed when run alone (1 passed), and a second full run passed: library 685 passed, 48 ignored; all 21 test runs that report a result together 774 passed, 0 failed, 53 ignored.
- `cargo test --locked --features desktop` (one full run, nothing else running): library 685 passed, 48 ignored; desktop binary 47 passed, 4 ignored; all 22 test runs that report a result together 820 passed, 0 failed, 57 ignored. The two test programs with their own harness, `slow_progress` and `worker_lifetime`, passed in this full run (the run ended with exit code 0); they print progress lines and no "test result" line.
- Browser (Playwright, trace off, development server of this checkout on 127.0.0.1:1420): one full run of 440 tests, 440 passed, 0 failed, run on its own with no Rust check running.

Known flaky tests seen during this work: `tests/browser/explorer-usability.spec.ts:85`, `tests/browser/shell-menu.spec.ts:95`, `tests/browser/shell-menu-warm.spec.ts:36` and `:52`, `tests/browser/file-transfer.spec.ts:115`, `tests/browser/project-tabs-order.spec.ts:176`, and the Rust timing tests in `copy_scheduler`, `move_tree`, `native_launch` and the `folder_recycle` relocation test. In the runs above only the `move_tree` test failed once, as described. Its cause was not investigated.

## Not done

Everything under this heading was not done by anyone. None of it was run before this record was written, and none of it may be read as passed.

- [ ] 하지 않음: D1. With the Windows menu up after Shift+right-click, end the `--shell-menu` process in Task Manager: the menu disappears and the message "다시 열면 새로 시작합니다" appears; Shift+right-click again opens the menu.
- [ ] 하지 않음: D2. Click another app within 0.5 seconds after Shift+right-click: the menu does not appear over the other app and the "준비 중" indicator goes away.
- [ ] 하지 않음: D3. With the menu up, click outside it (an empty part of the app, the desktop): the menu closes and focus returns to the app, so the arrow keys move in the file list.
- [ ] 하지 않음: D4. With the Windows menu up for one file, close the app window: the menu disappears and no `projectpane-read-worker.exe --shell-menu` process remains within 2 seconds.
- [ ] 하지 않음: D5. Open the "보내기" and "연결 프로그램" submenus: the items and icons are filled in (close with Esc without choosing).
- [ ] 하지 않음: D6. On one `.txt` file, a person chooses "속성": the properties window opens above the app, focus returns to the app when it is closed, and the app stays responsive while the window is open.
- [ ] 하지 않음: D7. At display scales 125% and 150%, Shift+right-click: the menu's top-left corner is at the cursor and the text is not blurry.
- [ ] 하지 않음: D8. After using the Windows menu once, the module list of `projectpane.exe` (Process Explorer or similar) has no shell extension DLL (for example an archive or cloud extension), and the `--shell-menu` process has it.
- 하지 않음: display scales 125% and 150% for the menu position, apart from D7 above; the prototype check used 100% only.
- 하지 않음: no installer was signed or published for this record, and no installed app was upgraded through the updater.
