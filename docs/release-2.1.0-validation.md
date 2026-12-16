# ProjectPane 2.1.0 validation

This release adds the folder tree, New file, the right-click menu of a pane's empty space (File Explorer, Windows PowerShell, PowerShell 7, the Windows menu), the scroll bar of the project tabs and the Check for updates button. See the [changelog](../CHANGELOG.md), also for what 2.0.2 and older cannot read after these features are used.

Product build commit: `8597e17156a10c80f5e7c273fa35d86878592d44`. Built from a fresh clone of clean committed source on 2026-12-16.

## Exact package

- Installer SHA256: `a82b84ca26dcef4272b4e9bd3289ef7f37e0206201bf1b29074b718c85d95d4d`.
- Updater signature SHA256: `05c43a4d8e927fe73b8ba65252b4aa561c44a2ba111bd7dda421a1bc279fa2ae`.
- Extracted app SHA256: `6e33b0fbf01e37b6da366e8f21f5ed062305e81b1ee75503514d4a670011e024`.
- Worker SHA256: `8f30eb651ff080904cbd55de267327c8a1b40794d9f7fe5563bf113077b81665`.

The package was signed with the same updater key as 2.0.2 (key id `B3451AD5E8E7ACB2`). The build used a target folder outside the checkout. The extracted NSIS payload matched the compiled binaries. The actual updater plugin verified the signed package (1 passed).

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window (title `ProjectPane`) and responded, and closed normally with exit code 0. No ProjectPane or WebView2 process remained after 1.3 seconds, and the app log had no error lines.

Driven through a WebView2 debugging connection with isolated data, the same app showed a scroll bar for 12 project tabs and scrolled them by wheel and by dragging, checked for updates from the top row, created a file with New file, opened the jobs from the More menu and followed the active pane in the folder tree. Windows PowerShell and PowerShell 7 each started their own program in the current folder. The Windows menu of a folder was seen on screen in an earlier build with the same menu code.

## Upgrade of an installed app

The final installer was run over an installed 2.0.0. It exited with code 0, the data files were unchanged, and the installed app opened with its existing data, reported version 2.1.0 and closed normally. No upgrade was made through the updater.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v2.1.0).

After publication on 2026-12-16, the tag pointed to the product build commit, and anonymous downloads of the installer, signature and latest.json matched SHA256SUMS.txt; the latest-release feed points to 2.1.0. The actual updater download test against the published feed matched the verified local package (1 passed).

## Automated checks

On the Windows development machine: typecheck passed; Vitest 955 passed; the script tests passed; `cargo fmt --check` passed; clippy reported 0 warnings; `cargo test` passed; the full Playwright run 545 passed.

The first GitHub Actions run on the product build commit failed in one Rust test, `a_folder_that_does_not_answer_in_time_costs_only_its_worker`: it gave a folder read one nanosecond to answer and the read was now and then faster. The test was corrected in `da7129c`, which changes no product code. GitHub Actions CI passed on `da7129c`.
