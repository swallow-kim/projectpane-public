# ProjectPane 2.3.2 validation

This release lets items cut in one project be pasted in another, moves pasted cut items without a dialog, moves many items with long paths completely, and keeps the keys pressed while a list is being read. See the [changelog](../CHANGELOG.md).

Product build commit: `959d48e1bc779f07ca07196eefbe7142e67a0008`. Built from a separate clone of clean committed source on 2026-12-30.

## Exact package

- Installer SHA256: `1a6d1187cf47d65b4d8981460b41870b6c9a14c6deafed98a0d773b4b073fb0d`.
- Updater signature SHA256: `51f7cb793013f12679ead6a4f12688dd598d243f3fa942af315e2f8f32c7b4e5`.
- Extracted app SHA256: `543c57514636305562cc2f42a1e72c97630f76f09655f2507bcaa6b57d164fc4`.
- Worker SHA256: `f238653b1bdc718cc4de04243c24a70b552d7db1ed9affd851d04458ac7a553a`.

The package was signed with the same updater key as 2.3.1 (key id `B3451AD5E8E7ACB2`). The build used a target folder outside the checkout. The extracted NSIS payload matched the compiled binaries. The actual updater plugin verified the signed package (1 passed). The installer's guard, tested with small stand-in programs, let a normal hand-over through and refused to replace a program that was still running.

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window (title `ProjectPane`) and responded, and closed normally with exit code 0. No ProjectPane or WebView2 process remained after 1.6 seconds, and the app log had no error lines.

## Moving real files

The app extracted from the final installer ran on Windows 10 (build 19045) with its own data folder and was driven through a WebView2 debugging connection:

- **Cut in one project, pasted in another:** a file and a folder moved without a dialog, on one drive and to another drive. A second paste said that the items had already been moved. An item edited after the cut was moved with the edit; an item replaced by another after the cut was refused.
- **Taken names:** nothing was moved, the file in the destination kept its contents, and the same cut could still be pasted in another folder. Pasting into the folder of the cut changed nothing.
- **Esc** in the other project cancelled the cut, and a paste after it moved nothing.
- **Shift+drag between panes:** one dialog for the dragged file; Esc moved nothing and Enter moved it. An earlier cut could still be pasted afterwards.
- **1,000 files with long paths:** all were moved, also when the project was changed while they were still being collected. The results name the destination for the first item and say that the others went to the same folder.
- **Keys pressed while the list was being read:** Ctrl+A and Ctrl+X right after F5 in a folder of 1,000 files, pasted in another project, moved all 1,000. An arrow key and Ctrl+C right after F5 copied the file the arrow key had gone to; whether the list was still being read at that moment was not recorded.
- **WSL** (checked with an optimized, unsigned build of the same source): 700 files with long paths moved between two projects inside an Ubuntu distribution. Collecting them took about 21 seconds and moving them about 76 seconds. With 1,000 such files the list of items is too long for a move, so the app offered a copy and said why, as 2.3.1 does. When the project was changed while the items were still being collected there, the cut was cancelled and the app said that they have to be selected again.

Not checked: Windows 11.

## Installing and updating

- **Over 2.3.1 (Windows 10, a real installation):** the final installer updated it to 2.3.2. The installed app and worker matched the hashes above, and the data files were unchanged.

Not checked: updating with the app's own update button from the released 2.3.1. The download part of it was tested against the published feed, see below.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v2.3.2).

After publication on 2026-12-30, the tag pointed to the product build commit, and anonymous downloads of the installer, signature and latest.json matched SHA256SUMS.txt; the latest-release feed points to 2.3.2. The actual updater download test against the published feed matched the verified local package (1 passed).

## Automated checks

On the Windows development machine, from the clean clone: Vitest 1,031 passed; typecheck passed; `cargo fmt --check` passed; clippy reported no warnings, with and without the desktop feature; `cargo test` passed (963 tests); the full Playwright run passed (725 tests).

GitHub Actions CI passed on the product build commit before publication.
