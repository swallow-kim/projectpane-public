# ProjectPane 2.0.1 validation

This release draws the title bar in the app (the top row with the project tabs is the window's title bar, with its own Minimize, Maximize/Restore and Close buttons and the Windows window menu), lets you choose a project's color when creating it, renames the "Layout" menu to "Preset" ("배치" → "프리셋") and removes the focus frame drawn around the whole file list. Settings and the storage format are unchanged from 2.0.0. See the [changelog](../CHANGELOG.md).

Product build commit: `93f4392d454911628ac74c72d6b4bee30b99c9d3`. Built from a fresh clone of clean committed source on 2026-12-11.

## Exact package

- Installer SHA256: `f0803483b70f9425d4bc2b73fbd615ec53af36c80cca66fa12ffafd7a4f6ec6c`.
- Updater signature SHA256: `ac4fc0db10795b02ef993db8df98454ccac8e7a0d34f1704e4dd30c3c9b5b847`.
- Extracted app SHA256: `726fa45a22310e2d9abcd6e5ed4014c854c9fe06073e619d071cc60ac1114a18`.
- Worker SHA256: `45be8abd8025c49abccbe3cca7bed03c87d669e1aaf3f4b048adfdf860b4f730`.

The build used a target folder outside the checkout with the checkout, user profile and target paths remapped, as 2.0.0 did. The extracted NSIS payload matched the compiled binaries, allowing only Tauri's exact bundle marker; all notice resources passed and no local build paths were found. The actual updater plugin verified the signed package and rejected a tampered package and a wrong version (1 passed).

## Exact packaged native smoke

The app extracted from the final installer ran with its own data folder and an isolated WebView2 profile. It opened its window (title `ProjectPane` with no project open) and responded, created its data folders and log, and closed normally with exit code 0. No ProjectPane or WebView2 process remained after 1.9 seconds, and the app log had no error lines.

## Publication

[Release and downloads](https://github.com/swallow-kim/projectpane-public/releases/tag/v2.0.1).

After publication on 2026-12-11, the tag pointed to the product build commit, and anonymous downloads of the installer, signature and latest.json matched SHA256SUMS.txt; the latest-release feed points to 2.0.1. The actual updater download test against the published feed matched the verified local package (1 passed). No installed app was upgraded through the updater.

## Desktop checks

Run on the development machine over Remote Desktop (display scale 175%) with a release build of the title bar branch, scratch data and a separate WebView2 profile: dragging the bar moved the window; double-click maximized and restored it; the maximized window was not cut off at any edge; the Maximize/Restore button, Aero Snap by dragging to the top edge, resizing from the right and bottom edges, Minimize and restoring, the window menu by right-click (Restore disabled while restored, Maximize from it worked) and Alt+Space, the Close button, the red Close hover and the dark theme worked. The new-project dialog with the color choice fits at 800x560 in Korean and English (browser check).

## Automated checks

On `93f4392` (one run each, on the Windows development machine): typecheck passed; Vitest 920 passed; the security script tests 15 passed; `cargo fmt --check` passed; `cargo clippy --locked --all-targets --features desktop -- -D warnings` reported 0 warnings; `cargo test --locked --features desktop` passed in every test run (library 751 passed, 48 ignored; desktop binary 50 passed, 4 ignored); the full Playwright run 513 passed, 0 failed.

## Not done

- The Windows 11 snap layouts flyout over the Maximize button is not offered (WebView2 covers the button area; it would need a separate overlay window).
- The dimmed bar of an inactive window and the bar while a dialog is open were checked in browser tests only; WebView2 stalled on later desktop launches in the remote session.
- Real display scales other than 175% and Windows 11 were not checked.
