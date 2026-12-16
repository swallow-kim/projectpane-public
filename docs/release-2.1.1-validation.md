# ProjectPane 2.1.1 validation

This release fixes panes that stayed at "Reading…" after a project switch, lets 2.0.x read what is saved after the folder tree or New file was used, and prepares the Windows menu with the app menu by default. See the [changelog](../CHANGELOG.md).

Product build commit: `3103189bfe918e75001cc79ee5601b3bf49e0f34`. Built from a fresh clone of clean committed source on 2026-12-16.

## Exact package

- Installer SHA256: `34576810b79cd9e88da83ffd92fbb86ec88fd99552dd77f214f9c4fab8152da3`.
- Updater signature SHA256: `198c36b7841f585bb078f19a34fcda36525bce13ca85f6c6c5fa5a00072453af`.
- Extracted app SHA256: `39b989edce19de9f414eb9106837b3156f21845ecdb7a109bae3f44a79a19612`.
- Worker SHA256: `136779018990bd519153879d0e4cea308517c49f1e4e3ca0fec82b7ee4827c65`.

The package was signed with the same updater key as 2.1.0 (key id `B3451AD5E8E7ACB2`). The build used a target folder outside the checkout. The extracted NSIS payload matched the compiled binaries. The actual updater plugin verified the signed package (1 passed).

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window (title `ProjectPane`) and responded, and closed normally with exit code 0. No ProjectPane or WebView2 process remained after 1.3 seconds, and the app log had no error lines.

The same app was also driven through a WebView2 debugging connection with isolated synthetic data:

- **Going back to 2.0.x:** the released 2.1.0 saved a project, its preset and a New file record with the folder tree shown. The released 2.0.2 could open a copy of that data only read-only and without file operations. After 2.1.1 had opened the original, 2.0.2 opened it for editing with file operations available, created a folder and saved, and 2.1.1 opened it again with the tree still shown. A log record that cannot be read was passed over, kept, and noted once in the diagnostic log.
- **Windows menu prepared ahead:** the app menu appeared in 33 ms (median of 30 right-clicks) with the setting on in this build. In an earlier build with the same menu code it took 32 to 33 ms with the setting on and off alike, with no long task on the page. The helper process used about 42 MB after the first right-click. Files and folders could be renamed from outside, and deleted from the app menu at once, while a menu was prepared for them.
- **Project switches:** 12 rounds of eight quick clicks between three projects, one with 20,000 files, each ended in the project clicked last with its files listed, and no error was shown.

Not checked: a network drive that really does not answer, and an installation or updater run over an installed app.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v2.1.1).

After publication on 2026-12-16, the tag pointed to the product build commit, and anonymous downloads of the installer, signature and latest.json matched SHA256SUMS.txt; the latest-release feed points to 2.1.1. The actual updater download test against the published feed matched the verified local package (1 passed).

## Automated checks

On the Windows development machine: typecheck passed; Vitest 964 passed; the script tests passed; `cargo fmt --check` passed; clippy reported 0 warnings; `cargo test` passed. In the full Playwright run 548 passed and 1 failed: a find-files test missed a progress text shown for a moment. It then passed 20 of 20 repeated runs.

GitHub Actions CI passed on the product build commit before publication.
