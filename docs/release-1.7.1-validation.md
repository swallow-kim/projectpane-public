# ProjectPane 1.7.1 validation

This release changes one thing: copying a file or folder that has alternate data streams (ADS) to a destination that cannot store them, such as a WSL folder or a FAT32/exFAT drive, now copies it without the streams instead of stopping with an unknown error. The source keeps its streams and no `name:stream` side files are created. The change is listed in the [changelog](../CHANGELOG.md).

Product build commit: `eb06fad9174378e53735f5a3cdce7159f767a68b`. Built from a fresh clone of clean committed source on 2026-12-09. It differs from the source of the automated checks below only in documentation. The desktop checks under "Not done" were not done before the release.

## Exact package

- Installer SHA256: `7972c0caa71280050a8642fdf0f88ec0c523f6637bf0854fb6fcab45d4d37c99`.
- Extracted app SHA256: `844fd588811460c9b56a359eab2bcb0f7da17279f92a4acef69b912bf165a454`.
- Worker SHA256: `982c143baa9949d1967af086d501bfe2640212f9c6c3e884a290110e814babeb`.

The build used a target folder outside the checkout and remapped the checkout, user profile and target paths, as 1.7.0 did. The extracted NSIS payload matched compiled binaries, allowing only Tauri's exact bundle marker. All 14 notice resources and relative links passed; no duplicate destinations or local build paths were found. The package is signed with the same updater key as 1.3.0 through 1.7.0. The actual updater accepted the final signed package and rejected tampering, a mismatched version and a missing signature, and did not offer an older version. Updater signatures are separate from Windows Authenticode signing.

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window and responded, and its main window title was `ProjectPane 1.7.1 · 2026-12-09`. It created its data folders and log, and closed normally with exit code 0. No ProjectPane or WebView2 process remained 1.2 s after closing, and the log recorded no errors. The installed application and the user's data were not used. This smoke does not copy anything; the copy change is covered by the automated and native tests below, and the desktop check that was not done is listed under "Not done".

## Automated checks

Run on the Windows development machine on the source of this change, after the version was raised to 1.7.1. No CI workflow result is claimed.

- Typecheck passed. Production build passed.
- Vitest: 59 files, 688 tests passed. Node/security scripts: 27 passed.
- Browser (Playwright, trace off, development server on 127.0.0.1:1420): 390 passed, 0 failed.
- Rust formatting check passed. Strict Clippy (`-D warnings`, all targets, `--locked`) reported 0 warnings with default features and with the `desktop` feature.
- `cargo test --locked`: library 561 passed, 32 ignored; all integration test binaries passed. `cargo test --locked --features desktop`: library 561 passed, 32 ignored; desktop binary 28 passed, 4 ignored; all integration test binaries passed. The library count includes `copy_batch::tests::dropped_streams_copy_only_the_primary_bytes`, which runs on NTFS in the default run: a file with `Zone.Identifier` and a custom stream is copied with the streams dropped, the target lists no stream, and the source keeps its bytes and both streams; a control copy without dropping keeps both streams.
- Ignored native tests, run against a WSL Ubuntu folder through `\\wsl.localhost`, passed with the copy change in place: `wsl_target_copies_stream_sources_without_streams` (a plain file, a small file with `Zone.Identifier`, a file above the CopyFile2 size with two streams, and a folder with its own stream holding a file with a stream: every item finished as changed, the target bytes matched, no name containing a colon appeared at the destination, and every source stream was still readable), `wsl_case_only_siblings` (neighbouring WSL test, passed), and `explicit_no_stream_provider_copies_child_without_streams` (a no-stream provider target: the child was copied with its primary bytes, the target listed exactly the copied folder and file, and the source child kept its bytes and its `Zone.Identifier`). Each was run on this change after the copy fix (the first of them also several times while the change was developed) and once more on the final source after the comment and test-only edits, whose code is the code of the product build; all three passed again. Each test removed its fixtures, or they were removed by hand after inspection.

## Not done

- 하지 않음: pasting a downloaded file into a WSL folder in the desktop app. To check: the copy finishes, the file opens in WSL, no `name:Zone.Identifier` file appears next to it, and the source in Downloads keeps its mark (its Properties still show the "Unblock" checkbox).
- 하지 않음: copying to a real FAT32 or exFAT drive. The native tests used WSL only; the drive goes through the same volume-capability decision.
- 하지 않음: clean-machine install, upgrading an installed app through the updater, memory and performance measurements, and Windows 11.
- The isolated synthetic updater handoff was not rerun. The installer and updater code are unchanged since 1.5.3 apart from the version and the bundled license file name. The packaged smoke above is an exact-package smoke, not an installed-app upgrade test.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v1.7.1).

All four draft assets were downloaded and matched the staged bytes before publication. After publication on 2026-12-09, the tag pointed to the product build commit, and anonymous downloads of the installer, signature, latest.json and SHA256SUMS.txt matched exactly; the latest-release feed points to 1.7.1. The actual updater downloaded the public package and matched the verified local installer (1 passed), without installing it.
