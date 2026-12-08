# ProjectPane 1.7.0 validation

This release adds built-in deleting (Delete to the Recycle Bin, Shift+Delete permanently, no count limit, delete jobs in the job tray), a grouped pane menu with "Open with…", "Run as administrator" and registered "Other commands", a Settings dialog, a history list on the Back and Forward buttons, direct folder navigation, remembered rows when going back, notices that no longer shift the list, a reused folder-reading helper process, calmer automatic refresh of watched folders, and a Windows menu that is built on one thread and prepared ahead of time. The changes are listed in the [changelog](../CHANGELOG.md).

This record covers automated checks and automated measurements only. No installer was built or signed for it, no package hash is recorded, and none of the desktop checks below was done; they are listed at the end under "Not done".

## Automated checks

Run on the Windows development machine on the source of this change, after the version was raised to 1.7.0. No CI workflow result is claimed.

- Typecheck passed. Production build passed.
- Vitest: 59 files, 681 tests passed. Node/security scripts: 27 passed (23 in 1.6.1; the four new ones are the memory summary samples described below).
- Browser (Playwright, trace off, development server on 127.0.0.1:1420): one full run on the final source had 388 passed and 0 failed (2.2 minutes). The pointer-cancel drag test that failed about once in 15 runs earlier in this stage did not fail in this run, and no failure needed a rerun. That test's cause was not fixed.
- Rust formatting check passed. Strict Clippy (`-D warnings`, all targets, `--locked`) reported 0 warnings with default features and with the `desktop` feature.
- `cargo test --locked`: library 559 passed, 32 ignored; all 16 test binaries together 627 passed, 0 failed, 34 ignored. `cargo test --locked --features desktop`: library 559 passed, 32 ignored; desktop binary 27 passed, 4 ignored; all 17 test binaries together 654 passed, 0 failed, 38 ignored.
- The release-date test `the_shipped_changelog_dates_the_current_version` reads the heading `## 1.7.0 — 2026-12-08` of the changelog and passed as part of the Rust runs above. The date is the date this record was written; change the heading to the real release date before the release build, because the window title takes its date from it.

## Memory summary script

`scripts/summarize-local-memory.mjs` used to require exactly four processes named `projectpane-read-worker` in every sample. Since 1.6.1 a sample also contains the watch helper process, which has the same executable name. When the helper rows of a sample carry a `workerMode`, the script now requires 4 rows with `read` and 1 with `watch` (a row with any other mode is refused). When no row carries it, the old count of 4 by name applies. `scripts/test-summarize-local-memory.mjs` has a new sample with 4 read and 1 watch rows that passes, and three samples that are refused (an unknown mode, no watch row, five read rows and one watch row). The existing samples pass unchanged. Its result is part of the Node/security script count above. This only checks the script against synthetic samples; no real sample from an installed app was produced.

## Automated measurements

Each number says what it measured. None of them is a desktop measurement, and none should be read as one.

| What was measured | Before | After |
| --- | --- | --- |
| Folder-reading helper process (not the application): time to open the next folder in a pane | 57.0 ms to start a new helper process and open a folder, median of 22 runs of a separate measuring script on a release build of the helper (the figure the review of 1.6.0 gave was 59 ms). This is what 1.6.1 paid for every folder | 0.35 ms (min 0.31, max 0.42, 20 runs) for `start_view` of the next folder in the same pane in a Rust test with a debug build of the helper and a temporary folder, with 20 of 20 listings served by the waiting helper and 1 helper started. A different harness from the before value, so the two figures are indicative, not a strict before and after |
| Browser fixture (Chromium, development server, folder listings answered by a fixed data set after an artificial 100 ms delay, 20 runs each): time until the first expected row is on screen | going back to a folder: not measured before this change. Opening a folder, which has no remembered rows, took 144.4 ms (median, 131.8 to 165.9) | going back: 38.7 ms (median, 18.1 to 46.4), because the remembered rows are drawn without waiting for the read |
| Same fixture, footer "이동 ms" (ends at the first row of the new read, by design), 100 ms delay | opening a folder 144.1 ms (no before value for going back) | going back 125.7 ms (it follows the read, so this value does not show the remembered rows) |
| Same fixture with no artificial delay | no before value was measured | opening a folder 23.5 ms, going back 27.1 ms (footer values, medians) |

The browser fixture figures are front-end cost only: no disk, no helper process and no Windows. The 144.4 ms and 38.7 ms are two different actions under the same fixture, not a before and after of the same action. The two helper figures come from two different test harnesses and not from the application.

Desktop measurements that were planned and were not made (all are desktop measurements, 하지 않음):

- 하지 않음: footer "이동 ms" medians in the desktop app for opening a folder (46-item folder and `C:\Windows\System32`, 20 round trips), before and after. It would show how much of the 1.6.1 time the direct navigation and the reused helper process save in the real app.
- 하지 않음: the same medians for Back and Forward. It would show the effect of the remembered rows and of no longer asking the departing folder to locate rows.
- 하지 않음: the share of folder opens that start a new helper process (counted by polling process IDs). It decides whether the spare helper process is worth adding; it was held back and is not part of this release.
- 하지 않음: the second read of a pane that moved, and whether it is still noticeable. It would confirm or reject the decision to keep that second read.
- 하지 않음: the number of footer reads ("조회 N회") over the four panes after moving one pane's folder (1.6.0: 5, expected 2 since 1.6.1), and after copying a file into a folder that another pane shows.
- 하지 않음: the time from the request to the Windows menu showing, cold, after the first-listing warm-up, and with 20 files selected. It would show what the one-thread host and the warm-up save.

## Delete engine

- A real Recycle Bin run (an ignored test with a dedicated fixture folder under the temporary folder): 101 roots (one folder holding 3,000 files and 100 loose files) were all moved to the Recycle Bin by one `delete_roots` call in 3,253 ms, in two batches of 64 and 37 roots. All 101 outcomes were "changed", the originals were gone and a sentinel file beside them was untouched. The run is past the former limits of about 60 loose files and 2,047 items in a folder. The items it recycled were left in the Recycle Bin and were not emptied or restored.
- Windows stops the whole request when a root is refused before its delete; the engine hands the roots that were not judged over again in a new request, and a test covers that.
- Job records: delete and recycle jobs use header schema 3 and copy jobs keep header schema 2, with copy records unchanged byte for byte (a characterization test with exact strings). Tests reopen the service after success, failure, cancel and interruption. 1.6.0 and 1.6.1 read a schema 3 header as a damaged record, as the changelog says; a downgrade was not run on a real data folder.

## Desktop checks

All of these were not done.

- 하지 않음: Delete and Shift+Delete in the desktop app. To check: the confirmation shows the right counts and the first sample paths, Delete moves a folder with many files to the Recycle Bin and the originals are gone, Shift+Delete removes a temporary folder, the job appears under "복사·삭제 작업" with the deleted item count, and cancelling a larger delete leaves already deleted items deleted.
- 하지 않음: a folder that contains a link. To check: Delete reports that the item is not supported and leaves everything in place; Shift+Delete removes the link and leaves the target folder and its files.
- 하지 않음: a drive without a Recycle Bin (a USB drive or a network share). To check: the dialog says the Recycle Bin is not available and points to Shift+Delete, and its send button is disabled.
- 하지 않음: the grouped menu, "Open with…", "Run as administrator" (with a harmless `.cmd` file in a temporary folder, and cancelling the UAC prompt) and "Other commands ▸" in the desktop app.
- 하지 않음: the Settings dialog, the default right-click menu set to Windows and back, and the Back and Forward history list.
- 하지 않음: the "변경 감지됨" notice and that returning to the window does not re-read watched panes, in the desktop app.
- 하지 않음: the Windows menu warm-up in the desktop app (no `shell_menu_warm_failed` in the terminal output after 3 idle seconds).

## Not done

- 하지 않음 (출시 전 소유자 확인): building the installer (`npm run desktop:build`), using the 1.7.0 build for 10 minutes in four panes, and counting its processes. It would show 4 read helpers (4 to 5 if the spare helper were added) and 1 watch helper told apart by their command line, with the memory sum of the processes beside the earlier record in `docs/validation.md`. Whether to run the installed-app smoke with the 1.7.0 build is for the owner to decide.
- 하지 않음: the three hands-on checks of 1.6.1 that its record left open and that were not repeated here: the mouse with physical back and forward buttons, opening files (`.ttf`, an unknown extension, a path longer than 260 characters, a second launch while the "Open with" dialog is open, cancelling that dialog, and the number of dialogs), and Shift+right-click with Ctrl+Shift+F10 and the Menu key, including during a refresh. Their steps are in the [1.6.1 record](release-1.6.1-validation.md).
- 하지 않음: clean-machine install, upgrading an installed app through the updater, signing, package hashes, memory and performance measurements of the installed app, and Windows 11.
- No installer, signature or published package is part of this record. The updater and installer code are unchanged apart from the version and the bundled license file name.
