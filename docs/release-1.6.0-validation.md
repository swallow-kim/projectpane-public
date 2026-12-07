# ProjectPane 1.6.0 validation

This release replaces the copy-job engine for speed: batched journal syncs, no per-file flush, per-volume workers, CopyFile2 for larger files, and folder listing by handle. The behavior and safety contract are described in the [large-copy validation record](large-copy-validation-20261109.md) under "1.6.0 fast copy changes".

Product build commit: `c24b32acc932308a29d5de8674b640879a391296`. Built from a fresh clone of clean committed source on 2026-12-07. Later documentation or test-only changes do not alter the package.

## Exact package

- Installer SHA256: `bb97da5fbe31c647a60cb9bca78da0e5e49a003581d1ee26f28fea761eeec478`.
- Extracted app SHA256: `9af76ea14dbd2c8b0873741384f5ec6218ed860286870be9035f67a65b0ea8c0`.
- Worker SHA256: `58969fb613d99f23c827e3cccd9896e2871b1e857e25d4c07bb3c6cb86209a44`.

The build used a target folder outside the checkout and remapped the checkout, user profile and target paths, as 1.5.3 did. The extracted NSIS payload matched compiled binaries, allowing only Tauri's exact bundle marker. All 14 notice resources and relative links passed; no duplicate destinations or local build paths were found. The package is signed with the same updater key as 1.3.0 through 1.5.3. The actual updater accepted the final signed package and rejected tampering, a mismatched version and a missing signature, and did not offer an older version. Updater signatures are separate from Windows Authenticode signing.

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window and responded, created its data folders and log, and closed normally with exit code 0. No ProjectPane or WebView2 process remained 2.4 s after closing, and the log recorded no errors. The installed application and the user's data were not used. Copy behavior is covered by the automated checks and measurements below.

## Automated checks

Run on the Windows build machine at source commit `c859923`, before the version bump; later commits up to the product build change only versions and documentation. No CI workflow result is claimed.

- Rust formatting passed. Strict Clippy (`-D warnings`, desktop and default features, all targets) reported 0 warnings.
- Rust library: 492 passed, 29 ignored (default and desktop features). Desktop binary: 29 passed, 4 ignored. All 15 integration test binaries passed.
- Vitest: 595 passed. Node/security: 23 passed. Typecheck and production build passed.
- Browser: 309 passed.
- Ignored native test `wsl_case_only_siblings_skip_under_skip_and_stop_a_fail_copy` passed against a fresh WSL folder. It copies from WSL with listing-identity checks enforced, skips case-only siblings under skip-existing, and stops under fail-on-existing. Its first run failed: the WSL provider reports a different creation time after a file's first data read, so the post-copy source check rejected never-read WSL files. That check (already present in 1.5.3) now leaves out the creation time on WSL sources; data changes still move the last-write time, which is checked.

## Copy performance

Harness `copy_job_p0_benchmark` (release test binary, run alone, 3 runs each, median), comparing 1.5.3 (v1.5.3 source with test-only measurement hooks) and 1.6.0. Validation PC: Windows 10 Pro 19045, Intel i5-10400, 16 GB RAM, C: SATA SSD, D: 7200 rpm SATA hard disk, WSL Ubuntu (9P). Sources are created in `%TEMP%`; targets and journals are new folders per run. Every run checked every target file's SHA-256, exact counts, and the reopened journal.

| Set | Source → target | 1.5.3 | 1.6.0 | Change | Workers |
|---|---|---|---|---|---|
| 600 × 4 KiB | C: → D: | 46,660 ms | 2,346 ms | −95.0% | 1 |
| 600 × 4 KiB | C: → C: | 4,572 ms | 340 ms | −92.6% | 8 |
| 300 × 4 KiB | C: → WSL | 4,353 ms | 713 ms | −83.6% | 8 |
| 300 × 4 KiB | WSL → C: | 10,081 ms | 2,006 ms | −80.1% | 8 |
| 300 × 4 KiB | WSL → WSL | — | 2,229 ms | — | 8 |
| 512 MiB × 2 | C: → D: | 12,298 ms | 12,098 ms | −1.6% | 1 |
| Tree: 2,051 files, 73 folders | C: → D: | 162,489 ms | 17,495 ms | −89.2% | 1 |

- Journal syncs per job fell from one per item (603 for 600 files) to 6–22 for the flat sets and about 212 for the tree, where each folder closes a batch.
- 4 KiB files use the byte copy (CopyFile2 starts at 64 KiB), so the small-file gains come from batching, the removed per-file flush and workers.
- The hard-disk runs vary from run to run (tree 11.9–20.1 s), which looks like lazy-writer interference. The first 512 MiB run (7.8 s) was helped by the cache; the median is disk-bound, as before.
- The source is in the OS cache, so the numbers are write-side costs. Ending times are taken when the job's terminal state is on disk. Copied data may still be in the write cache at that point, because 1.6.0 no longer flushes each file.

## Listing identity

A read-only probe compared each child's file ID from the folder listing with the file index from opening that child. All matched: local NTFS 60/60; the Windows loopback share `\\localhost\D$` 60/60 and 8/8; `\\localhost\C$` 6/6; WSL 191/191 and 91/91. 1.6.0 enforces this comparison only on local NTFS and WSL sources. Other sources, including SMB servers other than Windows, keep the volume and folder-bit checks but skip the file-ID comparison.

## Boundaries

- The per-file flush is removed by design. After abrupt power loss during or shortly after a copy, files recorded as copied can be empty or partial, and the record cannot tell which. The source is untouched.
- ReFS and Dev Drive could not be tested on Windows 10 Pro. Samba or NAS shares, removable drives and FAT volumes were not measured; they run one worker and skip the listing file-ID comparison.
- A job of many separate file roots was not measured; the harness copies one root folder per job.
- Windows 11, physical Explorer input and the existing file-operation limitations are unchanged.
- The isolated synthetic updater handoff was not rerun. The installer and updater code are unchanged since 1.5.3 apart from the version and the bundled license file name. This is an exact-package smoke, not an installed-app upgrade test.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v1.6.0).

All four draft assets were downloaded and matched the staged bytes before publication. After publication on 2026-12-07, the tag pointed to the product build commit, and anonymous downloads of the installer, signature, latest.json and SHA256SUMS.txt matched exactly; the latest-release feed points to 1.6.0. The actual updater downloaded the public package and matched the verified local installer (1 passed), without installing it.
