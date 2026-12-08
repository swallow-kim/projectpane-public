# ProjectPane 1.6.1 validation

This release improves everyday navigation and file opening: Backspace and the mouse back and forward buttons, selecting the folder you came from, no re-reading of other panes while one pane navigates, opening files with the Windows default action from their own folder, keeping clicks, opens and the menu usable during a background refresh, a direct Windows menu on Shift+right-click, and the version and release date in the window title. The changes are listed in the [changelog](../CHANGELOG.md).

Product build commit: `06aa5615162845780ac2afe892118f3b8178c9b1`. Built from a fresh clone of clean committed source on 2026-12-08. Later documentation or test-only changes do not alter the package.

## Exact package

- Installer SHA256: `895520909a75f8a1367705145c566d35f1b96068a7a7c212d87b6f9c1b6b51cc`.
- Extracted app SHA256: `90e07be38fc8b37a557d7668912a2cafe3d02494585642972645e01ab50ff3b3`.
- Worker SHA256: `750d9bc30e9a4eabfbb9f47da5a8c662c57c8db10687f935d27ef3169a48c837`.

The build used a target folder outside the checkout and remapped the checkout, user profile and target paths, as 1.6.0 did. The extracted NSIS payload matched compiled binaries, allowing only Tauri's exact bundle marker. All 14 notice resources and relative links passed; no duplicate destinations or local build paths were found. The package is signed with the same updater key as 1.3.0 through 1.6.0. The actual updater accepted the final signed package and rejected tampering, a mismatched version and a missing signature, and did not offer an older version. Updater signatures are separate from Windows Authenticode signing.

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window and responded, and its main window title was `ProjectPane 1.6.1 · 2026-12-08`. It created its data folders and log, and closed normally with exit code 0. No ProjectPane or WebView2 process remained 1.2 s after closing, and the log recorded no errors. The installed application and the user's data were not used. This smoke does not exercise navigation, file opening or menus; they are covered by the automated checks below, and the desktop checks that were not done are listed at the end.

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
- 하지 않음: clean-machine install, upgrading an installed app through the updater, memory and performance measurements, and Windows 11.
- The isolated synthetic updater handoff was not rerun. The installer and updater code are unchanged since 1.5.3 apart from the version and the bundled license file name. The packaged smoke above is an exact-package smoke, not an installed-app upgrade test.
- The results of 1.6.0 (package hashes, signatures, copy measurements) do not apply to 1.6.1 and are not repeated.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v1.6.1).

All four draft assets were downloaded and matched the staged bytes before publication. After publication on 2026-12-08, the tag pointed to the product build commit, and anonymous downloads of the installer, signature, latest.json and SHA256SUMS.txt matched exactly; the latest-release feed points to 1.6.1. The actual updater downloaded the public package and matched the verified local installer (1 passed), without installing it.
