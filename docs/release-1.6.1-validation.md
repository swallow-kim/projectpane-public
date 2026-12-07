# ProjectPane 1.6.1 validation

This release improves everyday navigation and file opening: Backspace and the mouse back and forward buttons, selecting the folder you came from, no re-reading of other panes while one pane navigates, opening files with the Windows default action from their own folder, keeping clicks, opens and the menu usable during a background refresh, a direct Windows menu on Shift+right-click, and the version and release date in the window title. The changes are listed in the [changelog](../CHANGELOG.md).

This record covers the automated checks and the window-title check run on the source for this change. The installer, signing and updater checks of earlier releases were not repeated here; they are done at release time.

## Automated checks

Run on the Windows development machine on the source of this change, after the version was raised to 1.6.1. No CI workflow result is claimed.

- Typecheck passed. Production build passed.
- Vitest: 55 files, 623 tests passed. Node/security scripts: 23 passed.
- Browser (Playwright, trace off, development server on 127.0.0.1:1420): the first full run had 332 passed and 1 failed: `project-tabs-order.spec.ts`, "desktop pointer drag works with mouse movement and leaves the active tab selected". The test measured the tab positions before an asynchronous notice above the tabs moved them, so the drag sometimes never started (12 of 60 repetitions failed before the fix). It now waits for the notice, as the test next to it does; no product code changed. After the fix, 60 repetitions of that test passed. Two full runs after the fix each had failures in other tests: the first run `p2-audit-races.spec.ts` ("a hidden real pane restores its scroll anchor after a delayed restart") and `refresh-continuity.spec.ts` ("navigating away drops the queued open"), 2 failed and 331 passed; the second run `column-resize.spec.ts` ("all four columns resize, align with rows and persist without changing selection"), 1 failed and 332 passed. The first pair passed when run on their own (13 passed); the third test was not re-run on its own. Three more runs on the same source followed: a full run with 333 passed and 0 failed; the three specs that had failed (`p2-audit-races`, `refresh-continuity`, `column-resize`) repeated 10 times each, 150 passed and 0 failed; and a second full run with 333 passed and 0 failed. The three failures did not recur in these runs, and their cause was not identified.
- Rust formatting check passed. Strict Clippy (`-D warnings`, all targets, `--locked`) reported 0 warnings with default features and with the `desktop` feature.
- `cargo test --locked`: library 503 passed, 30 ignored; all integration test binaries passed. `cargo test --locked --features desktop`: library 503 passed, 30 ignored; desktop binary 29 passed, 4 ignored; all integration test binaries passed.
- The ignored native launch test `default_verb_runs_a_cmd_fixture_in_its_own_folder` was run once while the launch change was made and passed: a `.cmd` fixture in a temporary folder with Korean characters and spaces in its path started in its own folder, and the fixture was removed. It was not run again for this record.

## Window title

The development build was started with an isolated data folder, its main window title was read, and the app was closed. The title was `ProjectPane 1.6.1 · 2026-12-07`, matching the version and the date in the 1.6.1 heading of the changelog. No app process was left running. The release date is read from that heading at build time, so if the release day differs, edit the heading before building the installer.

## Not done

- 하지 않음: mouse with physical back and forward buttons in the desktop app. To check: the pane under the pointer navigates, the window does not go blank or to another page, and going up selects the folder you left.
- 하지 않음: file opening in the desktop app. To check: a `.ttf` copied to the temp folder opens the font preview; a file renamed to an unknown extension shows the Windows "Open with" dialog; a `.txt` whose full path is longer than 260 characters either opens, shows the app's "파일을 열지 못했습니다." message or shows a Windows error dialog (silently doing nothing is a failure); while a Windows error dialog is open, double-clicking another file shows "앞선 실행 요청을 처리하고 있습니다" after about 3 seconds and the main window stays responsive.
- 하지 않음: Shift+right-click in the desktop app. To check: the Windows menu opens and the "Windows 메뉴 준비 중…" notice disappears when the menu appears.
- 하지 않음: installer build, signing, packaged-app smoke test, clean-machine install, updater path, memory and performance measurements, and Windows 11.
- The results of 1.6.0 (package hashes, signatures, copy measurements) do not apply to 1.6.1 and are not repeated.
