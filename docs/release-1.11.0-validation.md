# ProjectPane 1.11.0 validation

This release moves the Windows menu (Shift+right-click, Ctrl+Shift+F10, "Windows menu") out of the app. The menu is now built and shown by a separate helper process, `projectpane-read-worker.exe --shell-menu`. Windows shell extension DLLs and their memory are loaded in the helper, not in the app. If an extension crashes or hangs while the menu is being built, the app keeps running and shows a message, and the next time the menu is opened a fresh helper starts. The helper starts the first time it is needed and stays until the app closes. After 3 abnormal helper exits in one run, warm-up and prebuild are skipped, but a Windows menu the user opens is still tried with a new helper. A menu request the helper has not started building after 10 seconds, or that takes more than 10 seconds to build, ends the helper with a message; the 10 seconds start again when building begins, and there is no limit while the user is choosing. When Windows does not let the menu's window come to the front, the menu is not shown and this is no longer reported as busy; the check that the app is the foreground window existed before. A new phase, "invoking", is reported internally while the chosen command is handed to the extension; no new text appears on screen. Programs opened from the Windows menu keep running after the app closes, as before this release. If the app is closed while a Windows menu request has not returned, the helper is ended after 5 seconds. The helper is per-monitor-v2 DPI aware, set when it starts. No settings changed and no dependency was added; the only additions are extra features of an existing Windows API crate (`Win32_System_ProcessStatus` for a measurement test and `Win32_UI_HiDpi` for the helper's DPI mode) and tokio's `test-util` as a development feature.

Product commit of the Rust checks below: `f23a21e`, the last code commit of the final-review fixes on the `shell-menu-host` branch, made after the release preparation commit; the documentation commit that follows it contains no code. The first checks, including the TypeScript and browser checks, ran on `0b5f023` plus the release preparation changes (version 1.11.0, notices, changelog, guide, README and this record), which contain no code. The final-review fixes changed no TypeScript, frontend or browser-test file, so those checks were not run again. Nothing here was checked on an installed app; the figures below are automated checks, one prototype check, one local package check and the checks of the signed package, and none of the desktop checks listed under "Not done" was done.

Product build commit: `0ea01cb1848c74ff05ae8803dbaca50cdf2c3643`. Built from a fresh clone of clean committed source on 2026-12-10. It is the documentation commit that follows the source of the Rust checks below (`f23a21e`) and differs from it by documentation only. The desktop checks under "Not done" were not done before the release and are still not done.

## Exact package

- Installer SHA256: `3f7c39be143cd665d870064d355a801770957eaa7bd445d97500371c5505833a`.
- Extracted app SHA256: `6345864f874e2d5e6ca0c04a6cabd5fdf8af541ffccd0d5bb7abd3e74e3bd354`.
- Worker SHA256: `d0f48568e401545365e719436edcae8e5a95ceac72e2f54533462afe115116ba`.

The build used a target folder outside the checkout and remapped the checkout, user profile and target paths, as 1.10.0 did. The extracted NSIS payload matched the compiled binaries, allowing only Tauri's exact bundle marker. All 14 notice resources passed; no duplicate destinations or local build paths were found. The actual updater plugin verified the signed package and rejected a tampered package and a wrong version (1 passed). The helper extracted from the signed installer, started with `--shell-menu`, reported ready, was per-monitor DPI aware, and exited with code 0 when its input was closed; no menu was shown in that check.

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window and responded, and its main window title was `ProjectPane 1.11.0 · 2026-12-10`. It created its data folders and log, and closed normally with exit code 0. No ProjectPane or WebView2 process remained after 1.5 seconds, and the app log had no error lines. The Windows menu was not opened in this run.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v1.11.0).

After publication on 2026-12-10, the tag pointed to the product build commit, and anonymous downloads of the installer, signature and latest.json matched SHA256SUMS.txt; the latest-release feed points to 1.11.0. The actual updater download test against the published feed matched the verified local package (1 passed). No installed app was upgraded through the updater.

## Gate before implementation

A prototype check on the Windows development machine confirmed that a menu owned by a separate process appears at the requested position, takes the foreground when the app calls `AllowSetForegroundWindow`, returns focus to the app window when it closes, and closes on a click outside it. It was run over a remote desktop session, the click outside was sent by a script and not by a person, and only a display scale of 100% was used.

## Native tests

Two native tests that show a real menu are marked ignored. They were run on an unlocked desktop: 2 passed, 2 passed again after the DPI fix below, and 2 passed again after the final-review fixes.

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

Run on the Windows development machine with the version already at 1.11.0, one command at a time. No CI workflow result is claimed. The TypeScript, Vitest, Node and browser figures are from `0b5f023` with the release preparation changes; the Rust figures are from `f23a21e`.

- Typecheck passed. Production build passed (the existing warning about a chunk above 500 kB only).
- Vitest: 65 files, 804 tests passed. Node/security scripts: 29 passed (`node --test` on the local-memory, security and evidence scripts), 0 failed. After the final-review fixes, `node --test scripts/test-security.mjs` was run again: 14 passed, 0 failed.
- Rust formatting check (`cargo fmt -- --check`) passed. `cargo clippy --locked --all-targets -- -D warnings` and `cargo clippy --locked --all-targets --features desktop -- -D warnings` reported 0 warnings. `cargo clippy --locked --lib --target x86_64-unknown-linux-gnu -- -D warnings` reported 0 warnings.
- `cargo test --locked` on `f23a21e` (one full run, nothing else running): library 691 passed, 48 ignored; all 21 test runs that report a result together 780 passed, 0 failed, 53 ignored. On `0b5f023`, the first full run had stopped at the library tests with one failure, `platform::file_operations::move_tree_tests::settled_folders_are_not_rescanned_on_every_callback` (684 passed, 1 failed, 48 ignored), a known timing-sensitive test that passed when run alone (1 passed) and in the next full run.
- `cargo test --locked --features desktop` on `f23a21e` (one full run, nothing else running): library 691 passed, 48 ignored; desktop binary 48 passed, 4 ignored; all 22 test runs that report a result together 827 passed, 0 failed, 57 ignored. `cargo test --locked --test shell_host` passed in both builds (8 passed, 1 ignored each). The two test programs with their own harness, `slow_progress` and `worker_lifetime`, passed in this full run (the run ended with exit code 0); they print progress lines and no "test result" line.
- Browser (Playwright, trace off, development server of this checkout on 127.0.0.1:1420): one full run of 440 tests, 440 passed, 0 failed, run on its own with no Rust check running.

Known flaky tests seen during this work: `tests/browser/explorer-usability.spec.ts:85`, `tests/browser/shell-menu.spec.ts:95`, `tests/browser/shell-menu-warm.spec.ts:36` and `:52`, `tests/browser/file-transfer.spec.ts:115`, `tests/browser/project-tabs-order.spec.ts:176`, and the Rust timing tests in `copy_scheduler`, `move_tree`, `native_launch` and the `folder_recycle` relocation test. In the runs above only the `move_tree` test failed once, on `0b5f023`, as described; none failed in the runs on `f23a21e`. Its cause was not investigated.

## Final-review fixes

The final review of the branch led to these changes, made after the release preparation commit:

- The helper's job object now lets processes the helper starts leave it (`JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK`), so a program opened from the Windows menu is no longer ended when the app closes or a helper is replaced. The helper itself stays in the job and still ends with the app. The read and watch helpers keep the job without this flag. A test closes each kind of job after a hidden process in it has started another one: the strict job ends that process and the helper's job leaves it running.
- The 10-second limit now starts when the menu request is sent and starts again when the helper begins building, so a helper stuck in an earlier warm-up or prepare is ended with a message instead of leaving the request waiting.
- Closing the app while a Windows menu request has not returned ends the helper after 5 seconds, so the request returns and closing goes on. Ending it this way does not count as an abnormal exit.
- The app sends the final menu phase to the window before it releases the menu request, as before this release. A helper that cannot be started writes one line with the error kind to the log.
- The changelog, guide and this record said a new "명령 실행 중" label appears and that the not-foreground case was reported as busy before; both are corrected.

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
- [ ] 하지 않음: D9. Open a program from the Windows menu (for example Notepad with "연결 프로그램"), close the app, and see that the program stays open.
- 하지 않음 (known effect, not checked on a desktop): ending the helper, by the time limit or when the app closes, also ends any extension window and background work running inside it.
- 하지 않음: display scales 125% and 150% for the menu position, apart from D7 above; the prototype check used 100% only.
- 하지 않음: no installed app was upgraded through the updater.
