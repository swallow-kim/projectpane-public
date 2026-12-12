# ProjectPane 2.0.2 validation

This release adds a diagnostic log to hand over with a problem report (More → Settings → Reporting a problem shows the log folder and opens it), getting-started guides in Korean and English, and fixes a name filter lost when its tab was closed right after typing. Settings and the storage format are unchanged from 2.0.1. See the [changelog](../CHANGELOG.md).

Product build commit: `1adac1bfe3e00dd2bf9dd49034eb17d7597a73b6`. Built from a fresh clone of clean committed source on 2026-12-12.

## Exact package

- Installer SHA256: `78d4efeebcb14557ef0c994c1c4000662d9e175282866354a1699c39cec3ddb0`.
- Updater signature SHA256: `d1022a187f6bda3e927d1bdbe256d05c8bcf281a8d9fe147b2d07577e76dba54`.
- Extracted app SHA256: `59226cbe8dfc7b425f5eaec0d3fa931398d32e6532e35aeaa654c7336aa0659a`.
- Worker SHA256: `887519aae9ab7c7da08b00031742b99f4e493fad8bb08519cfb39382e045aaf5`.

The package was signed with the same updater key as 2.0.1 (key id `B3451AD5E8E7ACB2`); the public key embedded in 2.0.1 is identical to the one in this build. The build used a target folder outside the checkout with the checkout, user profile and target paths remapped. The extracted NSIS payload matched the compiled binaries and no local build paths were found. The actual updater plugin verified the signed package and rejected a tampered package and a wrong version (1 passed).

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window (title `ProjectPane`) and responded, wrote its data folders and log (the `app_started` line records version 2.0.2 with the Windows and WebView2 versions), and closed normally with exit code 0. No ProjectPane or WebView2 process remained after 1.3 seconds, and the app log had no error lines.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v2.0.2).

After publication on 2026-12-12, the tag pointed to the product build commit, and anonymous downloads of the installer, signature and latest.json matched SHA256SUMS.txt; the latest-release feed points to 2.0.2. The actual updater download test against the published feed matched the verified local package (1 passed). No installed app was upgraded through the updater.

## Automated checks

On the feature commit `6535736` (Windows development machine): typecheck passed; Vitest 925 passed; the script tests 30 passed; `cargo fmt --check` passed; clippy reported 0 warnings; `cargo test` passed; the full Playwright run 518 passed. GitHub Actions CI passed on `6535736`. The built app was also driven through a WebView2 debugging connection: the Reporting a problem section showed the log folder, Open log folder opened it in File Explorer, and a window error was logged with its path masked.
