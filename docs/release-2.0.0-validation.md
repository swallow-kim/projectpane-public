# ProjectPane 2.0.0 validation

This release adds a new look (one top row, a status bar, Fluent System Icons, themes and project colors), three-pane layouts, per-project presets that exist only after "Save preset", file name search inside a project (Ctrl+Shift+F), two-pane compare (Ctrl+Shift+D) and a project switch that changes the screen in one frame. Projects and working states are saved in storage format 2; the first save of a format 1 file keeps the original as `<id>.project.v1.json` or `<id>.session.v1.json`. See the [changelog](../CHANGELOG.md) for the full list and the upgrade notes.

Product build commit: `7cdd5f52897e5b275aba3d09a12279afe992fc3e`. Built from a fresh clone of clean committed source on 2026-12-11. It differs from the last code commit (`0b04bbf`) by the changelog and README only.

## Exact package

- Installer SHA256: `dc8dfbfe878f7490898f3ac4decdf809869518c682aebfa3eb6496249f0523a5`.
- Updater signature SHA256: `9ccf3c4a5de0ab548c9741816dc64ae4f1ffb5d41451c3c3dfcdcf271f6fb6fd`.
- Extracted app SHA256: `3a753b43fd1ec2445b63eba56e2c4b6c2e4a2ce704fa077d4818d7f15a49a649`.
- Worker SHA256: `d52e196f1f464bf0c3477f2b99a9c033a2f0fbd08cba675c650e405a69b292dd`.

The build used a target folder outside the checkout and remapped the checkout, user profile and target paths, as 1.11.0 did. The extracted NSIS payload matched the compiled binaries, allowing only Tauri's exact bundle marker. All 14 notice resources passed; no duplicate destinations or local build paths were found. The actual updater plugin verified the signed package and rejected a tampered package and a wrong version (1 passed).

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window and responded; with no project open its title was `ProjectPane` (2.0.0 shows the open project's name in the title and the version in the status bar). It created its data folders and log, and closed normally with exit code 0. No ProjectPane or WebView2 process remained after 1.3 seconds, and the app log had no error lines.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v2.0.0).

After publication on 2026-12-11, the tag pointed to the product build commit, and anonymous downloads of the installer, signature and latest.json matched SHA256SUMS.txt; the latest-release feed points to 2.0.0. The actual updater download test against the published feed matched the verified local package (1 passed).

## Project switch measurement

Recorded on the Windows development machine at 60 frames per second, with two projects of four panes each (3,000 files per folder, two panes saved at row 1200) and four tab switches per run.

- 1.11.0 (installer payload): about 200 ms of changing frames per switch, up to 5 frames with an empty list in a pane, and 2 to 4 frames with a selected first row.
- 2.0.0 release build of `0b04bbf`: in every switch, tabs, layout and all four lists changed in the same frame; 0 frames with an empty list, a "Loading..." row, a selected first row or top rows of a pane saved at row 1200. After that frame only the status text at the bottom of the panes changed.

Two earlier builds of this branch still showed empty lists, "Loading..." rows and a status line that pushed the list down for a few frames on the real backend; the browser fixtures had answered every listing at once. The fixture now streams listings like the read worker (partial first page, delayed window reads, re-sorted revision when the folder is complete), and `tests/browser/project-switch-stream.spec.ts` checks every animation frame of a switch.

## Desktop checks

Run on the development machine (Windows 10, display scale 100%) with the release build of `0b04bbf`, scratch data folders and separate WebView2 profiles, driven by scripted input and screen capture. No item failed.

- Presets (disabled restore and delete with the reason while none is saved, save, restore, delete, kept apart per project, kept after restart); three-pane layouts on both sides with splitters, project switch, restart, F6 and hidden-pane tabs; themes, project colors, window title, status bar version, minimum window size 800x560 in every layout.
- Display scale 125% and 150% approximated with `--force-device-scale-factor` (web content only).
- Find files on the real backend (2,000-result cap on a 2,500-match tree, junctions not entered, Esc); compare (badges, "Select differing", turned off when a pane is hidden).
- No "Changes detected" notice for the app's own copy, paste and delete; a file made by PowerShell still shows it.
- Data written by 1.11.0 opened in 2.0.0: the `.v1.json` copies match the originals byte for byte, and only files saved again are format 2. 1.11.0 started on that data again changed no file; it left one project out of its list and opened the other read-only in recovery mode.
- 1.11.0 checks D1 to D6, D8 and D9 (Windows menu helper): passed.
- 1.10.0 incremental watch checks: create, rename and delete applied within about a second with selection and scroll kept; 3,000 new files in one batch; renaming the shown folder (same as with the setting off: no automatic notice, refresh shows "folder not found"); size sort with a file being written; UNC path without automatic refresh; setting off; 4 read and 1 watch helper with four panes.
- Idle with four panes of 3,000 files for 60 seconds: 2.0.0 432 MB working set, 249 MB private, 234 ms CPU; 1.11.0 440 MB, 267 MB, 422 ms.

## Automated checks

Run on the Windows development machine, one command at a time.

- On `0b04bbf`: typecheck passed; Vitest 917 passed and Node/security scripts 29 passed; the full Playwright run 498 passed, 0 failed (one earlier full run had one failure in `tests/browser/focus-refresh.spec.ts:115`, which passed three times alone and in the next full run); `cargo test --locked --lib projects` 82 passed; `cargo fmt --check` passed.
- On `075dc0b` (the commit before the switch fix, whose Rust change is limited to the optional `scroll.focusId` field and its validation): `cargo test --locked` 848 passed; clippy reported 0 warnings.
- On `7cdd5f5`: the release-date test `the_shipped_changelog_dates_the_current_version` passed.

A GitHub Actions workflow (`.github/workflows/ci.yml`) was added in this release; no result of it is claimed here.

## Not done

- High-contrast themes and the switch of the Windows theme while the app runs (both need a system setting change).
- Real display scales 125% and 150%, including 1.11.0 check D7 (the Windows scale was not changed).
- FAT32 or exFAT removable drives for the incremental watch (no such drive).
- A 10-minute run for the helper count (about 6 minutes were run).
- Cancelling a long search on the backend (the searches finished too quickly).
- No installed app was upgraded through the updater before this record was written.
