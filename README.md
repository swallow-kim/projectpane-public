# ProjectPane

**English** | [한국어](README.ko.md)

A lightweight multi-pane, multi-tab file explorer for Windows. Save folders and layouts by project, and work with files across multiple folders.

The current source version is **1.11.0**. Until the 1.11.0 release is published, download the Windows x64 installer and SHA256 checksums from the [1.10.0 release](https://github.com/swallow-kim/projectpane-public/releases/tag/v1.10.0), published on December 10, 2026; its signed update package, final installer payload, public downloads and update feed have been verified. This [public source repository](https://github.com/swallow-kim/projectpane-public) does not include the earlier private development history or original test artifacts.

## Features

- One, two or four panes, folder tabs and project tabs. New tabs and empty panes open at the project root.
- Per-project presets and saved working state, plus shared folder favorites across projects.
- Type in the active file list to start a new filename filter, or choose in Settings to jump by name instead (a single letter goes to the next name starting with it, letters typed within 1 second to the first name starting with them). Esc clears the filter and returns focus to the list.
- Ctrl/Shift multi-selection, drag selection on empty space, compact two-row pane headers and keyboard resizing.
- Ctrl+Shift+P quick navigation, Ctrl+Shift+T closed-tab restoration and tab-close protection. No always-on disk indexing.
- Ordinary copies run without an extra confirmation. Conflicts offer skip or copy under another name; moves and deletions retain confirmation. The top-bar copy button shows copy progress, cancellation and results; other operations use the file-operations button.
- Separate filename and extension editing, final-name previews, and copying absolute or project-relative paths as text.
- ZIP creation and extraction into a new folder, and handoff to installed archive apps. Open with the default app, view properties, reveal selections in Explorer, or use the Windows Shell menu.
- An update button and a once-a-day check after startup. Installed copies can download, verify, install and restart with user approval; ZIP copies provide download guidance only.
- Korean and English interface options, switchable immediately from the header with a saved preference.

See the [user and recovery guide](docs/user-guide.md) for behavior and shortcuts, and the [changelog](CHANGELOG.md) for version history. Most detailed guides are currently in Korean; the English README summarizes the main behavior and limitations.

## 1.11.0: the Windows menu runs in a helper process

The Windows menu (Shift+right-click, Ctrl+Shift+F10, "Windows menu") is now built and shown by a separate helper process instead of a thread inside the app. If a Windows shell extension crashes or hangs while the menu is being built, the app keeps running and shows a message, and opening the menu again starts a fresh helper. Extension DLLs and their memory are loaded in the helper, not in the app. The helper starts when it is first needed and stays until the app closes; a menu request the helper has not started building after 10 seconds, or that takes more than 10 seconds to build, ends the helper with a message, with no limit while you choose an item. When Windows does not let the menu come to the front, the menu is not shown. Programs opened from the Windows menu keep running after the app closes, as before. Shift+right-click, the "preparing" indicator, warm-up and the prebuild setting behave as before, and no settings changed.

[1.11.0 validation record](docs/release-1.11.0-validation.md) (automated checks and a local package check; the desktop checks are listed there as not done).

## 1.10.0: folder changes item by item (experimental)

A new setting, "Apply folder changes item by item (experimental, local drives only)", is off by default. When it is on and a pane shows a local folder that keeps changing, such as Downloads, the pane applies only the files that were created, renamed, removed or resized instead of reading the whole folder again, so the list follows the folder within about 1 second and your selection and scroll position stay where they are. If the changes cannot be applied reliably (a burst of thousands of files, a network drive, a folder that was renamed, a very large list) the pane reads the folder again as before. With the setting off, behavior is the same as 1.9.0.

[1.10.0 package and release validation](docs/release-1.10.0-validation.md) (the desktop checks are listed there as not done).

## 1.9.0: one copy, cut and paste

Copy, Cut and Paste are now one set in the menu, the toolbar and the shortcuts. Ctrl+C copies to the app and to the Windows clipboard, so the files also paste in File Explorer. Ctrl+X cuts inside the app only; File Explorer cannot paste a cut. Ctrl+V uses the app's own record when the Windows clipboard still carries the app's marker, and otherwise copies the files on the Windows clipboard. Items cut in another program are never moved: a confirmation dialog offers a copy and the originals stay. Files copied in File Explorer now paste with Ctrl+V; earlier versions refused them. If the Windows clipboard cannot be read, nothing is pasted. Ctrl+Shift+C now copies the absolute path; Ctrl+Shift+V works like Ctrl+V in 1.9.0 and will be removed in the next version.

[1.9.0 package and release validation](docs/release-1.9.0-validation.md) (the desktop checks are listed there as not done).

## 1.8.0: icons, sorting and calmer idle

The file list shows Windows file-type icons and type names, and a click on a column title sorts by it (again to reverse). A new setting lets typing in the list move the selection instead of starting a filter: a single letter moves to the next name that starts with it, and letters typed within 1 second move to the first name that starts with them. The window no longer polls on a timer for watched-folder changes, file-operation progress and job-list changes: the app's core tells it when one changes (a running operation's progress at most four times a second), and when nothing changes the window is not woken. The window still checks every 30 seconds as a safety net. The scroll position is saved once scrolling stops. Double-click or Enter on a junction or symbolic link opens a folder at the link's own path or opens a linked file; copying, moving, deleting and compressing links stay refused. An optional, off-by-default setting prepares the Windows menu when the app menu opens. Compressing or extracting a ZIP into a destination without alternate-data-stream support (a WSL folder, FAT32/exFAT) no longer leaves "name:Zone.Identifier" side files.

[1.8.0 package and release validation](docs/release-1.8.0-validation.md).

## 1.7.1: copying downloads to WSL

Copying a file or folder with alternate data streams to a destination that cannot store them, such as a WSL folder or a FAT32/exFAT drive, copies it without the streams instead of stopping. Files downloaded from the internet carry such a stream (Zone.Identifier), so they could not be copied into WSL before. The source keeps its streams and no side files are created.

[1.7.1 package and release validation](docs/release-1.7.1-validation.md).

## 1.7.0: deleting, menus and navigation

Delete sends the selection to the Recycle Bin and Shift+Delete deletes it permanently, with no limit on the number of selected items or items inside folders. Deletes run as jobs under the job tray, now named "Copy and delete jobs"; cancelling a delete does not restore items that were already deleted. A folder that contains a link cannot be sent to the Recycle Bin, and permanent delete removes a link itself without touching what it points to. The pane menu is grouped and gains "Open with…", "Run as administrator" and "Other commands ▸", and a new Settings dialog chooses the default right-click menu (ProjectPane or Windows) and shows navigation times. Right-clicking Back or Forward lists the tab's history. Opening and moving between folders is faster (the pane's helper process is reused and remembered rows appear at once when going back), notices no longer shift the list, and watched folders refresh less often. Going back to 1.6.0 or 1.6.1 shows a delete job's record as one damaged record.

[1.7.0 package and release validation](docs/release-1.7.0-validation.md).

## 1.6.1: everyday navigation and opening files

Backspace in the file list and the mouse back and forward buttons navigate history in the pane under the pointer, and going up selects the folder you came from. Navigating in one pane no longer makes the other panes re-read their folders. Files open with the Windows default action from their own folder, a file type with no associated program opens the Windows "Open with" dialog, and launch failures show their own messages. While a folder refreshes in the background, a click selects the row, and a double-click, Enter, context-menu item, sort or filter is kept for up to 3 seconds and applied when the refresh finishes. If the refresh does not finish within 3 seconds, or the list or the selection changes after a menu item is chosen, the action is not run and a message says so. Shift+right-click or Ctrl+Shift+F10 opens the Windows menu directly. The window title shows the version and release date.

[1.6.1 package and release validation](docs/release-1.6.1-validation.md).

## 1.6.0: faster copies

Copying many small files is much faster. Entries are prepared in batches of up to 64 and recorded with one journal sync per batch, copied files are no longer flushed one at a time (as in Explorer), and up to 8 workers run when both sides are WSL or local NTFS without seek penalty. On the validation PC (SATA SSD C:, 7200 rpm hard disk D:, WSL Ubuntu), 600 small files took 2.3 s instead of 46.7 s from C: to D: and 0.34 s instead of 4.6 s within C:; a 2,051-file tree took 17.5 s instead of 162.5 s; and 300 small files took 0.7 s instead of 4.4 s to WSL and 2.0 s instead of 10.1 s from WSL. Large files on a hard disk copy at the same speed as before.

The copy panel shows the copied size and rate at once, and the total and remaining time once a read-only size scan finishes. **Problems only** lists failed and needs-review items.

Because copied files are no longer flushed one by one, abrupt power loss during a copy or shortly after it can leave files recorded as copied empty or partial, and the record cannot tell which. The source is untouched. Delete the copied targets, or copy into a new folder, and copy again; copying again with skip-existing keeps the damaged files. A 1.5.3 build shows a 1.6.0 copy record as a damaged diagnostic and does not replay it or change any data.

[1.6.0 package and release validation](docs/release-1.6.0-validation.md).

## 1.5.3: project tab types and ordering

Project tabs show an icon and a Windows, WSL or Network badge, with the root path in the tooltip and accessible description. Windows drive letters are checked with the native drive-type API, so mapped network drives are identified as Network. Unavailable or unrecognized drives show Unknown rather than being assumed local. These badges describe the root, not connectivity or access permissions.

Drag a project tab to reorder it, or focus it and use Ctrl+Shift+Left/Right. The insertion marker shows the drop position. Esc or dropping outside the tab strip cancels. Reordering does not switch the active project or move files; the order is saved for the next launch. Failed or conflicting saves keep the displayed order and offer recovery without blindly repeating the operation.

[1.5.3 package and release validation](docs/release-1.5.3-validation.md).

## What's new in 1.5.2: Korean and English

Choose **한국어 / English** in the header. The interface changes immediately and remembers the choice on the next launch. Korean remains the default. Menus, dialogs, statuses, errors and accessibility labels are translated; your filenames, project names and paths are not changed. If the preference cannot be saved, the app displays a session-only warning.

Windows Shell menus, external application dialogs and server-provided release notes keep their own language. Dates use PC local time in YYYY-MM-DD HH:mm format.

See the [1.5.2 package and release validation](docs/release-1.5.2-validation.md).

## 1.5.1: file actions and column widths

Folders can be selected for deletion through the toolbar and context menu. When a move cannot be prepared, the app explains the limitation and offers copying instead. Resize the Name, Type, Size and Modified columns by dragging their boundaries or using the left/right arrow keys. Widths are saved per pane; double-click a boundary to restore its default.

See the [1.5.1 package and release validation](docs/release-1.5.1-validation.md).

## 1.5.0: editable project roots

Use **Edit project** in project management to change the name and root path. New tabs and empty panes start at the root. Relative paths in the address bar and copied relative paths are based on the project root, not the current folder. Existing tabs and presets keep their actual folder locations; editing a root does not move files. WSL path case handling and recovery from interrupted settings changes were also improved.

See the [1.5.0 package and release validation](docs/release-1.5.0-validation.md).

## 1.4.0: larger copies and more responsive lists

Copy selections and results are recorded incrementally on disk, and folders are traversed progressively. This copy path no longer uses the previous 128/1,024-item selection or 2,048-child-result limits; path, individual request-size and file-type checks remain. Filename filtering, ASCII natural sorting and multi-selection processing were also improved. See the [large-copy validation record](docs/large-copy-validation-20261109.md) for measurements and native-app test coverage.

Copying a file with alternate data streams (ADS) to a destination that cannot store them, such as a WSL folder or a FAT32/exFAT drive, copies the file without its streams, including the Zone.Identifier mark Windows adds to downloads. The source keeps its streams, and no "name:stream" side files are created at the destination. Compressing or extracting a ZIP into such a destination likewise writes the results without the Zone.Identifier mark. Unsupported links, reparse points and special files stop safely. Completed items remain after a failure or cancellation, so check both source and destination. Real remote NAS testing was not completed. Physical Explorer input and system-clipboard round-trip tests were also blocked by native input/clipboard access restrictions.

## Installation and updates

Version 1.2.1 has no updater, so upgrading from it requires a one-time manual installation of an updater-enabled version. Subsequent per-user NSIS installations can use the app's update button. The app downloads and verifies the signature first. After you separately choose to install, it checks that file operations have ended, projects have been saved and the worker has stopped. Installation does not start if saving or shutdown is uncertain. Save temporary workspaces as projects.

For ZIP copies, extract the new version into a separate folder and preserve `data` and `webview-profile` manually. Automatic installation is not offered when the app cannot confirm that it is running from an installed location. See [update behavior and failure recovery](docs/updater.md).

## Support and limitations

The main development and validation environment is Windows 10 x64. Windows ↔ WSL copying and rename-based moves within the same WSL distribution and volume are supported. Cross-drive folder moves are limited to ordinary folders on local fixed NTFS volumes at both ends. Link, conflict, metadata and operation-limit checks remain in place.

External cut/MOVE operations, Windows ↔ WSL moves, moves between WSL distributions or general network locations, folder merging, overwriting and general Undo are not supported. Cancellation does not roll back completed work. Operations with an uncertain outcome are not automatically retried. SSH/SFTP support is not included.

Windows 11, physical Korean IME input, Snap, multi-monitor DPI, physical Explorer drag-and-drop and real system-clipboard round trips have not completed validation. An earlier eight-hour functional test passed, but exceeding the 250 MiB memory target during repeated large-folder browsing remains a known issue. See the [validation scope](docs/validation.md).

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

`npm run dev` starts the browser development UI with synthetic listings. `npm run desktop:dev` starts the desktop app against the real filesystem. Use dedicated synthetic files for tests. Installation, uninstallation and native-input tests are not included in the checks above.

Windows installers are written to `src-tauri/target/release/bundle/nsis/`. Building does not install the app. Offline installers bundled with WebView2 and Windows Authenticode code signing are not provided. Cryptographic updater signatures are separate from Windows code signing. See [installation and distribution requirements](docs/distribution.md).

Creating a signed installer with `npm run desktop:build` requires a separately stored updater signing key; no private key is included in the public source. For unsigned local test packages, see the [local-build configuration](docs/distribution.md#로컬-빌드와-배포-준비).

## Documentation and license

- [1.4.0 final package and release validation](docs/release-1.4.0-validation.md)
- [User and recovery guide](docs/user-guide.md)
- [Architecture](docs/architecture.md), [UI rules](docs/design-system.md), [follow-up phases](docs/post-v1-phases.md)
- [MIT license](LICENSE), [third-party notices](THIRD_PARTY_NOTICES.md)
- [Dependency inventory](docs/dependency-licenses-1.11.0.md), [full third-party notices](docs/third-party-license-texts.md)

ProjectPane-owned code and documentation are MIT-licensed. Third-party code, icons, SDKs and installer tools retain their respective licenses.
