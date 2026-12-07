# ProjectPane 1.6.1 validation

This release improves everyday navigation and file opening: Backspace and the mouse back and forward buttons, selecting the folder you came from, no re-reading of other panes while one pane navigates, opening files with the Windows default action from their own folder, keeping clicks, opens and the menu usable during a background refresh, a direct Windows menu on Shift+right-click, and the version and release date in the window title. The changes are listed in the [changelog](../CHANGELOG.md).

This record covers the automated checks and the window-title check run on the source for this change. The installer, signing and updater checks of earlier releases were not repeated here; they are done at release time.

## Automated checks

Run on the Windows development machine on the source of this change, after the version was raised to 1.6.1. No CI workflow result is claimed.

- Typecheck passed. Production build passed.
- Vitest: 55 files, 623 tests passed. Node/security scripts: 23 passed.
- Browser (Playwright, trace off, development server on 127.0.0.1:1420): earlier full runs on this change had single failures in the pointer-drag test of `project-tabs-order.spec.ts`, in `column-resize.spec.ts` and in `refresh-continuity.spec.ts`. In each case the test used pointer coordinates before an asynchronous notice moved the page, and those tests now wait for the notice. One failure of the `p2-audit-races.spec.ts` test "a hidden real pane restores its scroll anchor after a delayed restart" was seen once and was not reproduced in 60 repetitions; its cause was not identified, and that test now also waits for the notice before its click. The two full runs on the final source each had 346 passed and 0 failed.
- Rust formatting check passed. Strict Clippy (`-D warnings`, all targets, `--locked`) reported 0 warnings with default features and with the `desktop` feature.
- `cargo test --locked`: library 504 passed, 30 ignored; all integration test binaries passed. `cargo test --locked --features desktop`: library 504 passed, 30 ignored; desktop binary 29 passed, 4 ignored; all integration test binaries passed.
- The ignored native launch test `default_verb_runs_a_cmd_fixture_in_its_own_folder` was run once while the launch change was made and passed: a `.cmd` fixture in a temporary folder with Korean characters and spaces in its path started in its own folder, and the fixture was removed. It was not run again for this record.

## Window title

The development build was started with an isolated data folder, its main window title was read, and the app was closed. The title was `ProjectPane 1.6.1 · 2026-12-07`, matching the version and the date then in the 1.6.1 heading of the changelog. No app process was left running. The release date is read from that heading at build time; the heading was changed to the release date, 2026-12-08, before the release build.

## Not done

- 하지 않음: mouse with physical back and forward buttons in the desktop app. To check: the pane under the pointer navigates, the window does not go blank or to another page, and going up selects the folder you left.
- 하지 않음: file opening in the desktop app. To check: a `.ttf` copied to the temp folder opens the font preview; a file renamed to an unknown extension shows the Windows "Open with" dialog; a `.txt` whose full path is longer than 260 characters either opens, shows the app's "파일을 열지 못했습니다." or "파일을 찾을 수 없습니다. 목록을 새로 고쳐 주세요." message, or shows a Windows error dialog (silently doing nothing is a failure); while a Windows dialog opened by a launch (for example "Open with") is still open, open another file from a second ProjectPane pane or by the keyboard and note whether the "앞선 실행 요청을 처리하고 있습니다" message appears after about 3 seconds, and note whether the main window stays usable while that dialog is open; cancel the "Open with" dialog and note the message shown; for a file with an unknown extension, count the dialogs that appear (one is expected).
- 하지 않음: Shift+right-click in the desktop app. To check: the Windows menu opens and the "Windows 메뉴 준비 중…" notice disappears when the menu appears.
- 하지 않음: Ctrl+Shift+F10 and the Menu key in the desktop app, including during a refresh. To check: Ctrl+Shift+F10 opens the Windows menu and the Menu key opens the app menu while keeping a multi-selection; repeat both while a folder is being refreshed and note what opens and whether the selection is kept.
- 하지 않음: installer build, signing, packaged-app smoke test, clean-machine install, updater path, memory and performance measurements, and Windows 11.
- The results of 1.6.0 (package hashes, signatures, copy measurements) do not apply to 1.6.1 and are not repeated.
