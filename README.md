# ProjectPane

**English** | [한국어](README.ko.md)

A lightweight multi-pane, multi-tab file explorer for Windows, organised by project. Give each project a root folder and ProjectPane remembers its panes, tabs and folders, so switching between pieces of work takes one click instead of a dozen Explorer windows.

![ProjectPane 2.1 with the folder tree and three panes of a violet project](docs/images/main-light.png)

The current version is **2.4.0**. New here? Start with [Getting started](docs/getting-started.md) ([한국어](docs/getting-started.ko.md)): install, first project, known limitations and how to report a problem. See the [changelog](CHANGELOG.md) for what changed and the [user guide](docs/user-guide.md) (Korean) for every control.

## Why ProjectPane

- **Projects, not windows.** Each project has a root folder, its own tabs and layout, and an optional saved preset. A project that spans several drives can take **This PC** as its root: the list of drives, network locations and WSL distributions, also reached with Alt+↑ from the top of any drive. Switch projects with the tabs at the top; the window title names the open project.
- **Up to four panes.** One, two, three (a tall pane on the left or right) or four panes, each with up to 32 folder tabs. Pick a layout from the pictures in the top bar.
- **SSH servers in the same panes.** Open a server from This PC and its folders are tabs like any other. Copy, paste and drag between this PC and a server or between two servers, and edit a file on a server in VS Code or Notepad: saving it uploads it. You can also compress and extract right on the server and drag its files into File Explorer. The login uses the OpenSSH client of Windows with the keys and settings in `~/.ssh`, and a password is stored in Windows Credential Manager only if you choose to. How to use it is in the [user guide](docs/user-guide.md#ssh-서버) (Korean).
- **A folder tree when you want one.** Ctrl+Shift+E shows a tree beside the panes that follows the active pane. It is off until you turn it on, for each project separately, and reads only the folders you open.
- **Find files without an index.** Ctrl+Shift+F searches file and folder names under the project root as you type. Nothing runs in the background and nothing is indexed.
- **Compare two folders.** Ctrl+Shift+D marks what differs between two panes (only here, newer, size differs, kind differs) and selects the differences for copying.
- **Careful file operations.** Copy, cut and paste work with File Explorer's clipboard, and nothing on this PC is overwritten: when a name is taken, a copy offers to skip or use another name, and a move is not made. Only a copy to a server offers to overwrite. **New file** makes an empty file with any name and extension. Items cut in one project can be pasted in another. Deletions and moves by dragging ask first, long copies and deletes run as jobs you can follow and cancel, and results are recorded.
- **Terminals and editors one right-click away.** Right-click the empty space of a pane to open the folder in File Explorer, PowerShell, VS Code or Visual Studio, or right-click the selected files to open them together. The settings list the installed programs, so you choose which ones the menu shows, such as Git Bash or ALZip with its submenus.
- **Windows integration.** Windows file-type icons, the Windows right-click menu (Shift+right-click), Open with, Properties, Show in Explorer, dropping files in from Explorer (as a copy), ZIP compression and extraction, and handoff to 7-Zip, WinRAR or Bandizip.
- **Fits your desktop.** Light, dark or system theme, Windows high-contrast support, a colour per project, and Korean or English.
- **Updates itself, with your say.** It checks once a day; downloading and installing are separate choices you make, and installation waits until file operations have ended and the open project is saved.

![Dark theme](docs/images/main-dark.png)

![Right-click menu of a pane's empty space, with PowerShell 7, VS Code and Visual Studio](docs/images/empty-space-menu.png)

![Comparing two panes: badges mark entries that differ](docs/images/compare.png)

![This PC in a pane: drives, a network location and a WSL distribution, in a project rooted at This PC](docs/images/this-pc.png)

## Download and install

Download the latest Windows x64 installer and its SHA256 checksum from [GitHub Releases](https://github.com/swallow-kim/projectpane-public/releases/latest). The installer installs for the current user only (no administrator rights) into `%LOCALAPPDATA%\ProjectPane`. Installed copies update from the **Check for updates** button (the down arrow in the top row).

The installer is not Authenticode-signed, so Windows SmartScreen may warn on first run; update packages are verified with the updater signature. Installing over an older version keeps your projects, settings and job records.

**Upgrading from 1.x:** 2.0.0 saves projects in a new format that 1.x cannot read, so you cannot go back to 1.x afterwards. Copy `%LOCALAPPDATA%\com.swallowkim.projectpane\foundation` before upgrading if you want a way back. Details are in the [2.0.0 upgrade notes](CHANGELOG.md#200--2026-12-11).

**Going back to 2.3.x, 2.2.0, 2.1.x or 2.0.x:** projects saved by 2.4.0, and by every version since 2.1.1, can be read by all versions back to 2.0.x. A project rooted at a folder on a server opens in 2.3.x and earlier rooted at the drive its file names, usually `C:\`, and so does a project rooted at This PC in 2.1.x and earlier. Server tabs show This PC in 2.3.x and 2.2.0, and are empty in the versions before those. Only 2.1.0 wrote a working state and an operation log that 2.0.x cannot read, once the folder tree or **New file** had been used; 2.1.1 puts the log right when it starts and a project when you open it. Details are in the [2.1.1 upgrade notes](CHANGELOG.md#211--2026-12-16).

Version 1.2.1 and earlier have no updater: install a newer version manually once. See [update behavior and failure recovery](docs/updater.md) and [installation and distribution](docs/distribution.md).

## System requirements

- Windows 10 or Windows 11, x64.
- Microsoft Edge WebView2 Runtime. It ships with Windows 11 and current Windows 10; if it is missing, the installer downloads it from Microsoft.
- For SSH servers only: the OpenSSH client of Windows, **8.6 or newer**. If it is missing, add “OpenSSH Client” under “Optional features” in Windows Settings; if it is older, update Windows or install a newer OpenSSH.

Development and validation happen mainly on Windows 10 x64, and the app is in regular use on Windows 11 as well. A physical Korean IME, Snap, multi-monitor DPI and physical Explorer drag-and-drop have not completed validation; see the [validation scope](docs/validation.md).

## Keyboard shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+Shift+P | Quick palette: projects, open tabs, favorites, recent folders, commands |
| Ctrl+Shift+F | Find files in the project, or in the server folder shown |
| Ctrl+Shift+D | Compare two panes (on/off) |
| Ctrl+Shift+E | Show or hide the folder tree |
| Ctrl+L, F6 / Shift+F6 | Edit the address; next / previous pane |
| Alt+← / → / ↑, Backspace | Back, forward, up one level; back |
| F5 | Refresh |
| Ctrl+T, Ctrl+W, Ctrl+Shift+T | New tab, close tab, reopen closed tab |
| Ctrl+C, Ctrl+X, Ctrl+V | Copy (also to the Windows clipboard), cut (inside the app only), paste; into the same folder, makes a copy |
| Ctrl+Shift+C | Copy the absolute path (on a server, the path there) as text |
| F2 | Rename in the list (Enter applies, Esc cancels) |
| Delete, Shift+Delete | Send to the Recycle Bin, delete permanently (both ask first). A server has no Recycle Bin, so both delete permanently there |
| Alt+Enter | Windows Properties |
| Shift+F10, Menu key | App menu for the selection |
| Shift+right-click, Ctrl+Shift+F10 | Windows menu for the selection |
| Ctrl+Shift+← / → (on a project tab) | Move the project tab |

Typing in a file list starts a name filter (Esc clears it). In Settings you can make typing jump to the matching name instead.

## Limitations

- Windows ↔ WSL copying and moves within one WSL distribution and volume are supported. Moving folders across drives is limited to ordinary folders on local fixed NTFS volumes at both ends.
- Not supported: moving items cut in another program (they are offered as a copy), Windows ↔ WSL moves, moves between WSL distributions or general network locations, merging folders or overwriting files on this PC, and a general Undo. Cancelling does not roll back completed work, and operations with an uncertain outcome are never retried automatically.
- SSH servers: items can only be copied, not moved, between this PC and a server or between two servers. What is deleted on a server does not go to a Recycle Bin. Folders on servers do not refresh by themselves; they are read again on F5 and when you come back to the app. If the connection is lost while File Explorer overwrites a large file with one from a server, the original on this PC can be gone. There is no terminal inside the app, and the Windows menu and Everything are not available in server tabs.
- Exceeding the 250 MiB memory target during repeated large-folder browsing remains a known issue.

## Build from source

Requires Node 24, the repository-pinned Rust toolchain, Windows MSVC C++ Build Tools and the Windows SDK. WebView2 Runtime is required to run the app.

```sh
npm ci
npm run typecheck
npm test
npm run build
npx playwright install chromium
npm run test:browser
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --features desktop --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml --features desktop --lib
npm run desktop:build
```

`npm run desktop:dev` starts the desktop app against the real filesystem. `npm run dev` serves only the browser preview of the interface, which has no file access; the browser tests drive it with fixture data. Use dedicated synthetic files for tests. Installation, uninstallation and native-input tests are not included in the checks above.

Windows installers are written to `src-tauri/target/release/bundle/nsis/`. Building does not install the app. Offline installers bundled with WebView2 and Windows Authenticode code signing are not provided. Cryptographic updater signatures are separate from Windows code signing. See [installation and distribution requirements](docs/distribution.md).

Creating a signed installer with `npm run desktop:build` requires a separately stored updater signing key; no private key is included in the public source. For unsigned local test packages, see the [local-build configuration](docs/distribution.md#로컬-빌드와-배포-준비).

This [public source repository](https://github.com/swallow-kim/projectpane-public) does not include the earlier private development history or original test artifacts.

## Documentation and license

- [Getting started](docs/getting-started.md) ([한국어](docs/getting-started.ko.md)), [user and recovery guide](docs/user-guide.md) (Korean), [changelog](CHANGELOG.md)
- [Update behavior](docs/updater.md), [installation and distribution](docs/distribution.md), [validation scope](docs/validation.md)
- [Architecture](docs/architecture.md), [UI rules](docs/design-system.md), [follow-up phases](docs/post-v1-phases.md)
- Release validation records: [2.3.2](docs/release-2.3.2-validation.md), [2.3.1](docs/release-2.3.1-validation.md), [2.3.0](docs/release-2.3.0-validation.md), [2.2.0](docs/release-2.2.0-validation.md), [2.1.1](docs/release-2.1.1-validation.md), [2.1.0](docs/release-2.1.0-validation.md), [2.0.2](docs/release-2.0.2-validation.md), [2.0.1](docs/release-2.0.1-validation.md) and earlier in `docs/`
- [MIT license](LICENSE), [third-party notices](THIRD_PARTY_NOTICES.md)
- [Dependency inventory](docs/dependency-licenses-2.4.0.md), [full third-party notices](docs/third-party-license-texts.md)

ProjectPane-owned code and documentation are MIT-licensed. Third-party code, icons (Fluent UI System Icons, MIT), SDKs and installer tools retain their respective licenses.
