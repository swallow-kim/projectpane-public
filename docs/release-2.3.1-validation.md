# ProjectPane 2.3.1 validation

This release makes a copy at once when items are pasted into the folder they came from, edits names in the list, and fixes the right-click menu (its length, Open with, text size). See the [changelog](../CHANGELOG.md).

Product build commit: `d4165ac870d3a5eba923cd246e012441fd58d92d`. Built from a separate clone of clean committed source on 2026-12-30.

## Exact package

- Installer SHA256: `f65dd4cf4a16f1f97ce4d329acaac4b709fdabaee9cd26db6626bec62e24bb07`.
- Updater signature SHA256: `b9e15ecba5852598059c26f8d19343f3d744319fb42a4863a4d434827a129da8`.
- Extracted app SHA256: `ae38b9bc4d37af5f9e0973b1cbd0edf3978fce5c1e77f84ee158747064cdd18c`.
- Worker SHA256: `bce8ced6d37759790ca60afbf3626bb66101938f96b5f29316b77ca9965a1419`.

The package was signed with the same updater key as 2.3.0 (key id `B3451AD5E8E7ACB2`). The build used a target folder outside the checkout. The extracted NSIS payload matched the compiled binaries. The actual updater plugin verified the signed package (1 passed).

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window (title `ProjectPane`) and responded, and closed normally with exit code 0. No ProjectPane or WebView2 process remained after 1.6 seconds, and the app log had no error lines.

## Copies and names on real files

An optimized build of the product source ran on Windows 10 (build 19045) with its own data folder and was driven through a WebView2 debugging connection:

- **Same folder:** two pastes made "보고서 - 복사본.txt" and "보고서 - 복사본 (2).txt" without a dialog, and each copy was selected. A folder and a file on the Windows clipboard, as File Explorer puts them there, were copied the same way, with their contents. This step passed on two debug builds. On the optimized build the paste came right after another program had written the clipboard: Windows refused the read, and the app said so and pasted nothing. The code that reads the clipboard is the same as in 2.3.0.
- **Name conflicts:** the offered name went on to the next free one, and two items were copied under new names. The items that were already there kept their contents.
- **Renaming in the list:** Enter, a click elsewhere, a change of letter case only, a dot file, a folder with a dot in its name, a taken name, a changed extension, and a simulated Korean composition (not typed with the input method itself). When the file was deleted meanwhile the field closed with a notice, and a change in the folder did not disturb the typing.
- **10,000 files in one folder:** the copy was selected after 0.9 seconds, and the renamed file was scrolled to its new place.
- **WSL:** a copy and a rename in a folder of an Ubuntu distribution, next to a name that differs only in letter case.
- **Right-click menu:** it had the same number of items right after it opened and 1.8 seconds later.

**Records read by an older version:** a copy was cut off by ending a 2.3.1 debug build in the middle. The released 2.0.2 and 2.3.1 listed its record the same way, as a copy whose result is unknown.

Not checked: Windows 11, and a PC with Everything's folder menu turned on.

## Installing and updating

- **Over 2.3.0 (Windows 10, a real installation):** the final installer updated it to 2.3.1. The installed app and worker matched the hashes above, and the data files were unchanged.

Not checked: updating with the app's own update button from the released 2.3.0. The download part of it was tested against the published feed, see below.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v2.3.1).

After publication on 2026-12-30, the tag pointed to the product build commit, and anonymous downloads of the installer, signature and latest.json matched SHA256SUMS.txt; the latest-release feed points to 2.3.1. The actual updater download test against the published feed matched the verified local package (1 passed).

## Automated checks

On the Windows development machine: Vitest 1,022 passed; `cargo fmt --check` passed; clippy reported no warnings, with and without the desktop feature; `cargo test` passed (961 tests); in the full Playwright run 632 passed.

GitHub Actions CI passed on the product build commit before publication.
