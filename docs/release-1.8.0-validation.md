# ProjectPane 1.8.0 validation

This release adds Windows file-type icons and type names in the file list, sorting by clicking a column title, a setting that makes typing in the list move the selection by name, push notifications from the app's core to the window in place of polling on a timer, one scroll-position write after scrolling stops, opening junctions and symbolic links by double-click or Enter, an optional setting that prepares the Windows menu when the app menu opens, and a fix that keeps compressed and extracted ZIP results free of `name:Zone.Identifier` side files in destinations that cannot store alternate data streams. The changes are listed in the [changelog](../CHANGELOG.md).

Product commit of the checks below: `21cd890`, the last code commit of the fixes made before release. Those fixes (`6edf634` and `21cd890`, followed by the README change `3f918f8`) read a watched pane at once after the user's own copy, move or delete job finishes, but not for jobs that had already finished when the window loaded, and make a single letter typed while no row is focused search from the top of the list. They come after the fixes from the final review of this release (`bee9b6f` to `082b8b0`, first recorded in `e651d95`), which sit on top of the release preparation commit `c460e68` that raised the version to 1.8.0 and changed the documentation. This record is updated in the commit after them. Nothing here was measured on the desktop; the figures below are automated checks only, and none of the desktop checks listed under "Not done" was done.

Product build commit: `8106efb4791313714a69410b4893c070e8e04387`. Built from a fresh clone of clean committed source on 2026-12-09. It differs from the source of the automated checks below (`3f918f8`) only in this record. The desktop checks under "Not done" were not done before the release.

## Exact package

- Installer SHA256: `9a7490e8772bc594b0da885efb7b66f478e5ccc0570bfcbcb6443ff56a4ec7ea`.
- Extracted app SHA256: `7a20861bd41f9f2675d8e5e3b0b8159744fd1f8093451eac8c57c94e73d3c146`.
- Worker SHA256: `720068285028d1afe4020d79da7feabffe1363c32a57c481b5511879d0f83689`.

The build used a target folder outside the checkout and remapped the checkout, user profile and target paths, as 1.7.1 did. The extracted NSIS payload matched compiled binaries, allowing only Tauri's exact bundle marker. All 14 notice resources and relative links passed; no duplicate destinations or local build paths were found. The package is signed with the same updater key as 1.3.0 through 1.7.1. The actual updater accepted the final signed package and rejected tampering, a mismatched version and a missing signature, and did not offer an older version. Updater signatures are separate from Windows Authenticode signing.

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window and responded, and its main window title was `ProjectPane 1.8.0 · 2026-12-09`. It created its data folders and log, and closed normally with exit code 0. No ProjectPane or WebView2 process remained 1.2 s after closing, and the log recorded no errors. The installed application and the user's data were not used. This smoke does not open folders, sort, type or copy anything; those changes are covered by the automated tests below, and the desktop checks that were not done are listed under "Not done".

## Automated checks

Run once on the Windows development machine at `3f918f8`, which differs from `21cd890` only in the two README files. No CI workflow result is claimed.

- Typecheck passed. Production build passed (the existing warning about a chunk above 500 kB only).
- Vitest: 63 files, 747 tests passed. Node/security scripts: 27 passed (`node scripts/test-security.mjs` alone: 14 passed).
- Browser (Playwright, trace off, development server on 127.0.0.1:1420): one full run of 410 tests, 410 passed and none failed (2.3 minutes), so nothing was run again. No failure rate was measured.
- Rust formatting check (`cargo fmt -- --check`) passed. `cargo clippy --locked --all-targets -- -D warnings` and `cargo clippy --locked --all-targets --features desktop -- -D warnings` reported 0 warnings. Both were run on Windows only.
- `cargo test --locked`: library 584 passed, 33 ignored; all 17 test runs that report a result together 660 passed, 0 failed, 35 ignored (the two test binaries without the test harness, `worker_lifetime` and `slow_progress`, report none and exited successfully). `cargo test --locked --features desktop`: library 584 passed, 33 ignored; desktop binary 45 passed, 4 ignored; all 18 test runs that report a result together 705 passed, 0 failed, 39 ignored.
- The release-date test `the_shipped_changelog_dates_the_current_version` reads the heading `## 1.8.0 — 2026-12-09` of the changelog and passed as part of the Rust runs above. That date is the release date and stays as it is; the window title shows it.

Known flaky tests from earlier stages: `tests/browser/shell-menu.spec.ts:95` and `tests/browser/explorer-usability.spec.ts:85` (a click that can land on the status bar when a late notice shifts the layout), and the Rust test `folder_recycle::tests::relocation_evidence_requires_root_children_and_original_absence` (a PermissionDenied rename race). None of them failed in the runs above. Their causes were not fixed.

## WSL checks

Run against the Ubuntu distribution through `\\wsl.localhost` with `PROJECTPANE_WSL_FIXTURE_PARENT` set to a folder under `\\wsl.localhost\Ubuntu\var\tmp`, with a background `wsl.exe -d Ubuntu -- sleep 900` keeping the distribution alive. Each test makes its own fixture folder under that parent and removes it; no fixture was left behind. These two tests were run at `c460e68`, before the final-review fixes, and were not run again at `082b8b0`; the fixes do not change archive or copy code.

- `wsl_destination_gets_archives_without_zone_side_files`: passed (1 passed). Compressing and extracting a ZIP into a WSL folder, which cannot store streams, wrote the results without a `Zone.Identifier` side file.
- `wsl_target_copies_stream_sources_without_streams`: passed (1 passed). The 1.7.1 copy behaviour still holds with this release.

The NTFS case of the archive fix, where the download mark is kept, is covered by two ordinary (not ignored) library tests that passed in both Rust runs above, with the temporary folder on an NTFS volume: `compressing_a_marked_file_on_ntfs_marks_the_zip` (a ZIP made from a marked file gets the mark) and `windows_zip_roundtrip_multiple_unicode_files_hidden_file_empty_folder_and_zone` (files extracted from a marked ZIP get the mark).

## Not done

Everything under this heading is 하지 않음 and is the owner's desktop checklist. None of it was run before this record was written.

- 하지 않음: installing the 1.8.0 package and using it for 10 minutes in four panes. It would count the processes by `CommandLine` (4 read helpers and 1 watch helper) and sum their private memory beside the earlier record in `docs/validation.md`. The installed-app smoke was not run with the 1.8.0 package; only the exact packaged native smoke above was run.
- 하지 않음: icons in the desktop app. To check: scrolling a folder with many file types such as `C:\Windows\System32` stays smooth and the icons fill in, and the edges of icons that have an alpha channel look clean.
- 하지 않음: column-title sorting in the desktop app's WebView2 (the ▲/▼ arrows) and a screen reader reading the sort state from the title buttons, jump typing in a real folder, and focus returning to the Settings button when the Settings dialog closes.
- 하지 않음: the idle CPU of the WebView over 5 minutes, compared with 1.7.0. The changelog therefore makes no claim about how much lower it is.
- 하지 않음: the WebView CPU during a running copy, with the 250 ms operation emitter.
- 하지 않음: push event delivery in the desktop app: watched-folder refresh after a change from outside, a new folder, rename, paste or delete in a watched pane appearing at once without "변경 감지됨", no flash when navigating, the job trays updating, and closing the window during work.
- 하지 않음: scroll-position restore on the desktop: scroll, leave the folder, come back, switch tabs and projects.
- 하지 않음: a junction in the temporary folder, going in and out of it. Also not done: symbolic links (creating them needs Developer Mode or an administrator; they were not tested here at all), and a link to an unreachable network host (it may take a while before it fails).
- 하지 않음: the app menu followed by the Windows menu, with the prebuild setting on and off, and the time it takes. Also not done: a prepared menu when no owner window is available, the "보내기" and "연결 프로그램" submenus from a prepared menu, running an extension command from it, the release of the prepared menu after 10 seconds, and Delete, Rename and Move right after opening the app menu with the setting on.
- 하지 않음: the stage-2 desktop checklist that was carried forward (the desktop checks of the [1.7.0 record](release-1.7.0-validation.md) and the hands-on checks of the [1.6.1 record](release-1.6.1-validation.md)).
- 하지 않음: the respawn measurement that decides the spare folder-reading helper process (planned for 1.7.0 and still held). It is held, not part of this release.
- 하지 않음: ZIP creation and extraction in a real FAT32 or exFAT destination (the native tests used WSL only), and pasting a downloaded file into a WSL folder in the desktop app.
- 하지 않음: clean-machine install, upgrading an installed app through the updater, memory and performance measurements of the installed app, and Windows 11.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v1.8.0).

All four draft assets were downloaded and matched the staged bytes before publication. After publication on 2026-12-09, the tag pointed to the product build commit, and anonymous downloads of the installer, signature, latest.json and SHA256SUMS.txt matched exactly; the latest-release feed points to 1.8.0. The actual updater downloaded the public package and matched the verified local installer (1 passed), without installing it.

## Deferred to a later release

- Per-file icons for `.exe`, `.lnk` and `.ico` files. Their rows show the generic icon for the extension, because a file's own icon needs the file read on the body side and a per-entry request; it is left out of this release.
