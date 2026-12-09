# ProjectPane 1.7.1 validation

This release changes one thing: copying a file or folder that has alternate data streams (ADS) to a destination that cannot store them, such as a WSL folder or a FAT32/exFAT drive, now copies it without the streams instead of stopping with an unknown error. The source keeps its streams and no `name:stream` side files are created. The change is listed in the [changelog](../CHANGELOG.md).

Product build commit: to be recorded with the release build.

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
- The installer, signing and updater checks of the release build are not part of this record.
