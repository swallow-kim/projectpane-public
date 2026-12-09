# ProjectPane 1.8.0 validation

This release adds Windows file-type icons and type names in the file list, sorting by clicking a column title, a setting that makes typing in the list jump to the next matching name, push notifications from the app's core to the window in place of frequent polling, one scroll-position write after scrolling stops, opening junctions and symbolic links by double-click or Enter, an optional setting that prepares the Windows menu when the app menu opens, and a fix that keeps compressed and extracted ZIP results free of `name:Zone.Identifier` side files in destinations that cannot store alternate data streams. The changes are listed in the [changelog](../CHANGELOG.md).

Product commit of the checks below: `eb588e1`, the head the release preparation started from, with the version raised to 1.8.0 and the documentation changed in the preparation commit. No installer was built for this record, so it has no package hashes, no packaged smoke and no updater result. Nothing here was measured on the desktop; the figures below are automated checks only, and none of the desktop checks listed under "Not done" was done.

## Automated checks

Run on the Windows development machine after the version was raised to 1.8.0. No CI workflow result is claimed.

- Typecheck passed. Production build passed (the existing warning about a chunk above 500 kB only).
- Vitest: 63 files, 739 tests passed. Node/security scripts: 27 passed (`node scripts/test-security.mjs` alone: 14 passed).
- Browser (Playwright, trace off, development server on 127.0.0.1:1420): one full run, 406 passed, 0 failed (2.3 minutes). No test needed a rerun, so none of the known flaky tests below failed in this run and no failure rate was measured for them.
- Rust formatting check passed. Strict Clippy (`-D warnings`, all targets, `--locked`) reported 0 warnings with default features and with the `desktop` feature.
- `cargo test --locked`: library 583 passed, 33 ignored; all 17 test binaries together 659 passed, 0 failed, 35 ignored. `cargo test --locked --features desktop`: library 583 passed, 33 ignored; desktop binary 44 passed, 4 ignored; all 18 test binaries together 703 passed, 0 failed, 39 ignored.
- The release-date test `the_shipped_changelog_dates_the_current_version` reads the heading `## 1.8.0 — 2026-12-09` of the changelog and passed as part of the Rust runs above. The date is the date of this preparation; it must be changed to the release date before a release build, because the window title shows it.

Known flaky tests from earlier stages, none of which failed in the runs above: `tests/browser/shell-menu.spec.ts:95` and `tests/browser/explorer-usability.spec.ts:85` (a click that can land on the status bar when a late notice shifts the layout), and the Rust test `folder_recycle::tests::relocation_evidence_requires_root_children_and_original_absence` (a PermissionDenied rename race). Their causes were not fixed.

## WSL checks

Run against the Ubuntu distribution through `\\wsl.localhost` with `PROJECTPANE_WSL_FIXTURE_PARENT` set to a folder under `\\wsl.localhost\Ubuntu\var\tmp`, with a background `wsl.exe -d Ubuntu -- sleep 900` keeping the distribution alive. Each test makes its own fixture folder under that parent and removes it; no fixture was left behind.

- `wsl_destination_gets_archives_without_zone_side_files`: passed (1 passed). Compressing and extracting a ZIP into a WSL folder, which cannot store streams, wrote the results without a `Zone.Identifier` side file.
- `wsl_target_copies_stream_sources_without_streams`: passed (1 passed). The 1.7.1 copy behaviour still holds with this release.

The NTFS case of the archive fix, where the download mark is kept, is covered by the ordinary (not ignored) Rust tests in the runs above.

## Not done

Everything under this heading is 하지 않음 and is the owner's desktop checklist. None of it was run before this record was written.

- 하지 않음: building the installer and using it for 10 minutes in four panes. It would count the processes by `CommandLine` (4 read helpers and 1 watch helper) and sum their private memory beside the earlier record in `docs/validation.md`. The installed-app smoke was not run with a 1.8.0 build.
- 하지 않음: icons in the desktop app. To check: scrolling a folder with many file types such as `C:\Windows\System32` stays smooth and the icons fill in, and the edges of icons that have an alpha channel look clean.
- 하지 않음: column-title sorting in the desktop app's WebView2 (the ▲/▼ arrows), jump typing in a real folder, and focus returning to the Settings button when the Settings dialog closes.
- 하지 않음: the idle CPU of the WebView over 5 minutes, compared with 1.7.0. The changelog therefore makes no claim about how much lower it is.
- 하지 않음: the WebView CPU during a running copy, with the 100 ms operation emitter.
- 하지 않음: push event delivery in the desktop app: watched-folder refresh after a change from outside, no flash when navigating, the job trays updating, and closing the window during work.
- 하지 않음: scroll-position restore on the desktop: scroll, leave the folder, come back, switch tabs and projects.
- 하지 않음: a junction in the temporary folder, going in and out of it. Also not done: symbolic links (creating them needs Developer Mode or an administrator; they were not tested here at all), and a link to an unreachable network host (it may take a while before it fails).
- 하지 않음: the app menu followed by the Windows menu, with the prebuild setting on and off, and the time it takes. Also not done: a prepared menu when no owner window is available, the "보내기" and "연결 프로그램" submenus from a prepared menu, running an extension command from it, the release of the prepared menu after 10 seconds, and Delete, Rename and Move right after opening the app menu with the setting on.
- 하지 않음: the stage-2 desktop checklist that was carried forward (the desktop checks of the [1.7.0 record](release-1.7.0-validation.md) and the hands-on checks of the [1.6.1 record](release-1.6.1-validation.md)).
- 하지 않음: the respawn measurement that decides the spare folder-reading helper process (planned for 1.7.0 and still held). It is held, not part of this release.
- 하지 않음: ZIP creation and extraction in a real FAT32 or exFAT destination (the native tests used WSL only), and pasting a downloaded file into a WSL folder in the desktop app.
- 하지 않음: clean-machine install, upgrading an installed app through the updater, signing, memory and performance measurements of the installed app, and Windows 11.

## Deferred to a later release

- Per-file icons for `.exe`, `.lnk` and `.ico` files. Their rows show the generic icon for the extension, because a file's own icon needs the file read on the body side and a per-entry request; it is left out of this release.
