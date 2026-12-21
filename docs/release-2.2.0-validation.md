# ProjectPane 2.2.0 validation

This release adds This PC (the place above every drive, also as a project root), a Browse button for folder paths, keeps the keyboard in the file list after a folder move, and installs an update without a saved project. See the [changelog](../CHANGELOG.md).

Product build commit: `47337a2439bb5f6df5a65f6d937c8705b0969c59`. Built from a fresh clone of clean committed source on 2026-12-21.

## Exact package

- Installer SHA256: `8b35e3dc099e0e26f8fa110cdbde401ac311d60e3a1bcf176f5e76d406779d9e`.
- Updater signature SHA256: `a6b208c8cb6a8846187f3a883ddd4add2bcaa4bb95d87497ea2afb518ca0baf7`.
- Extracted app SHA256: `48bb37dd3657a09f277f3a93a9a2bbbfb5fd5d636dc94444ce05aa6b72484589`.
- Worker SHA256: `67a39ceb17df913124f5d69540cc18f71e7cb48db3b52273e27d3b9a691e96c6`.

The package was signed with the same updater key as 2.1.1 (key id `B3451AD5E8E7ACB2`). The build used a target folder outside the checkout. The extracted NSIS payload matched the compiled binaries. The actual updater plugin verified the signed package (1 passed).

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window (title `ProjectPane`) and responded, and closed normally with exit code 0. No ProjectPane or WebView2 process remained after 1.6 seconds, and the app log had no error lines.

The same app was also driven through a WebView2 debugging connection with its own data folder, on Windows 10 (build 19045) with three fixed drives and one WSL distribution:

- **This PC:** the list of places came back from Windows in 8 ms. It showed the three drives with their names and free space, the WSL distribution, and a network location made for the test (a `target.lnk` in a Network Shortcuts folder the app was pointed to). Enter opened a drive, Alt+↑ returned to This PC with that drive focused, and the WSL distribution and the network location opened as folders.
- **Keyboard after a folder move:** Enter into a folder, Enter again, Backspace and Alt+↑ each left the file list with the keyboard, and the next arrow key moved the row.
- **Browse:** the button opened the Windows folder dialog. Closing the dialog left the path as it was, and its button filled the path with the folder.
- **A project rooted at This PC:** it was created from the dialog, and its files held only the fields older versions know, with a drive root as the root path. The released 2.1.1 and 2.0.2 each opened a copy of that data (this was done with a build of the same code made before the signed one), showed the project rooted at `C:\` and the This PC tab as an empty tab, and 2.2.0 afterwards showed it rooted at This PC again.

Not checked: a network drive that really does not answer, a mapped network drive and a network location that File Explorer itself added (the test machine has neither), and an installation or updater run over an installed app.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v2.2.0).

After publication on 2026-12-21, the tag pointed to the product build commit, and anonymous downloads of the installer, signature and latest.json matched SHA256SUMS.txt; the latest-release feed points to 2.2.0. The actual updater download test against the published feed matched the verified local package (1 passed).

## Automated checks

On the Windows development machine: typecheck passed; Vitest 976 passed; the script tests passed; `cargo fmt --check` passed; clippy reported 0 warnings; `cargo test` passed; in the full Playwright run 558 passed.

GitHub Actions CI passed on the product build commit before publication. The run on the commit before it failed in the script tests, which did not list the three new commands yet; the product commit adds them to that test.
