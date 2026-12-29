# ProjectPane 2.3.0 validation

This release adds "Open with VS Code" and "Open with Visual Studio" to the right-click menu, a setting that chooses which installed programs the menu shows, the items of programs that build their own menu (ALZip, 7-Zip, Beyond Compare), and the empty-space menu on the bottom line of a pane. See the [changelog](../CHANGELOG.md).

Product build commit: `7d1508556a2f0c3ac47e41d132ce5a772337e6f0`. Built from a separate clone of clean committed source on 2026-12-29.

## Exact package

- Installer SHA256: `6af1ec19ec23176767bbfe230aca50ae6ebd2c9e182ae31314e634748b2281eb`.
- Updater signature SHA256: `665aa01850ed7ea798035a0371e033b9a7670e063928520ef38ed0ad1fe86ff9`.
- Extracted app SHA256: `edc940ac0e0e58cf3692092911c9319b6fafbb0df00e0b17cb04918185cfb23f`.
- Worker SHA256: `776c4468eb4ba9ff98ab8efd5690197b8719a54a39b7f2f7643444b885f6fb6e`.

The package was signed with the same updater key as 2.2.0 (key id `B3451AD5E8E7ACB2`). The build used a target folder outside the checkout. The extracted NSIS payload matched the compiled binaries. The actual updater plugin verified the signed package (1 passed).

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window (title `ProjectPane`) and responded, and closed normally with exit code 0. No ProjectPane or WebView2 process remained after 1.7 seconds, and the app log had no error lines.

The same app was also driven through a WebView2 debugging connection with its own data folder, on Windows 10 (build 19045) with ALZip and Beyond Compare installed and turned on in the settings:

- **One file and two files:** the ALZip items and the Beyond Compare items appeared in the menu.
- **Compare:** the Beyond Compare item for two files opened its comparison of those two files.
- **A file deleted while its menu was open:** the menu changed to the one of the empty space, and Esc closed it.

## Installing and updating

- **Over 2.1.0 (Windows 10, a real installation):** the final installer updated it to 2.3.0. The installed app and worker matched the hashes above, and the data files were unchanged.
- **Over 2.2.0 with the app's own update button (after publication):** on a GitHub Actions machine (Windows Server 2025, build 26100), the released 2.2.0 offered 2.3.0, downloaded it, installed it and restarted as 2.3.0 with its project open.
- **Over 2.2.0 with the installer, then uninstalling:** on the same kind of machine, with an unsigned installer built from the same source, the project and the language were kept, and uninstalling removed the app.

## Visual Studio

On the GitHub Actions machine, with Visual Studio Enterprise (version 18) installed and the unsigned build of the same source, "Open with Visual Studio" started `devenv.exe` with the folder, with `/Edit` and both paths for two selected files, and with the solution for a `.sln` file. The folder and file names contained Korean and spaces. The start and its command line were checked, not what Visual Studio showed afterwards. The 7-Zip submenu for two files appeared after it was turned on.

Not checked: a Windows 11 desktop PC (build 26100 above is the server edition), TortoiseGit, and Visual Studio on the Windows 10 machine, which has only its build tools.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v2.3.0).

After publication on 2026-12-29, the tag pointed to the product build commit, and anonymous downloads of the installer, signature and latest.json matched SHA256SUMS.txt; the latest-release feed points to 2.3.0. The actual updater download test against the published feed matched the verified local package (1 passed).

## Automated checks

On the Windows development machine, before the version change: Vitest 994 passed and the script tests 30 passed; `cargo fmt --check` passed; clippy reported 0 warnings; `cargo test` passed (835 library tests, with and without the desktop feature); in the full Playwright run 584 passed.

GitHub Actions CI passed on the product build commit before publication.
