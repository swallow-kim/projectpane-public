# Getting started with ProjectPane

[한국어](getting-started.ko.md) | **English**

A short guide for first-time users. Every control is described in the [user and recovery guide](user-guide.md) (Korean).

## 1. Install

1. Download `ProjectPane_<version>_x64-setup.exe` from the [GitHub releases page](https://github.com/swallow-kim/projectpane-public/releases/latest).
2. Run it. It installs for the current user only, without administrator rights, into `%LOCALAPPDATA%\ProjectPane`.
3. The installer has no Windows code signature (Authenticode), so the first run may show **Windows protected your PC**. Choose **More info → Run anyway** to continue. If company policy blocks unsigned programs, ask your IT staff.
4. To check the download, compare it with `SHA256SUMS.txt` on the same page: run `Get-FileHash .\ProjectPane_<version>_x64-setup.exe` in PowerShell and see that the values match.

You need Windows 10 or 11 (x64) and the Microsoft Edge WebView2 Runtime. WebView2 ships with Windows 11 and current Windows 10; if it is missing, the installer downloads it from Microsoft (needs an internet connection).

## 2. Create your first project

1. Click **+** at the end of the project tabs in the top row.
2. Enter a name and the root folder (your work folder, say), pick a color if you like, and click **Create**. **Browse…** picks the folder in the Windows folder dialog. If you work across several drives, tick **Use This PC as the root**.
3. Two panes open on the root folder. From then on the layout, tabs and open folders are saved automatically and come back the next time you open the project.

A project is only a way of looking at folders. Creating or removing one never changes your files.

## 3. Everyday use

- **Layout:** the picture buttons at the right of the top row choose one, two, three or four panes. Drag the border between panes to resize them.
- **Tabs:** Ctrl+T new tab, Ctrl+W close tab, Ctrl+Shift+T reopen a closed tab. Each pane holds up to 32 tabs. When the project tabs in the top row do not fit, drag the thin bar under them or turn the mouse wheel over them.
- **Moving around:** type a path in the address box (Ctrl+L) or double-click a folder. Alt+← back, Alt+↑ up one level, F6 next pane. One more Alt+↑ at the top of a drive shows **This PC**, the list of drives, network locations and WSL distributions; the arrow keys and Enter open another drive.
- **Folder tree:** Ctrl+Shift+E (or **More → Show folder tree**) shows a tree beside the panes that follows the active pane. Click a folder to open it there; press the keys again to hide the tree. Each project remembers whether it is shown and how wide it is.
- **File operations:** Ctrl+C, Ctrl+X and Ctrl+V share File Explorer's clipboard. Pasting into the same folder makes a copy named `name - Copy`. Pasting cut items moves them at once without asking, also into another project. When another item has the name, nothing is overwritten: for a copy you choose to skip or copy under another name, and a move is not made and the app says so. Dragging to another pane copies; dragging with Shift held moves after asking once. F2 edits a name in the list: Enter applies it, Esc cancels. Delete asks before sending items to the Recycle Bin.
- **New folder, New file:** use the buttons below each pane or the right-click menu. A new file is empty and can have any extension. Past and running jobs are under **More → Jobs**.
- **Open in a terminal or editor:** right-click the empty space of a pane, or its bottom row, to open the folder in File Explorer, PowerShell, VS Code or Visual Studio. Right-click selected files to open them in VS Code or Visual Studio. Only installed programs are listed; **More → Settings → Programs in the right-click menu** turns each one on or off.
- **Finding things:** Ctrl+Shift+P finds projects, tabs, favorites and commands; Ctrl+Shift+F finds file names in the project. Typing in a list starts a name filter (Esc clears it).
- **Comparing:** Ctrl+Shift+D compares the folders in two panes and marks what differs.
- **Windows menu:** Shift+right-click an item for the Windows right-click menu. **More → Settings** can make it the default.
- **Settings:** **More → Settings** chooses the theme (System, Light, Dark) and the language (한국어, English).

## 4. Updates

The app checks for a new version once a day and puts a dot on the **Check for updates** button (the down arrow at the right of the top row) when there is one. Click it at any time to check at once and see the new version; you start the download and the installation yourself. Installation waits until file operations have ended and the open project is saved (without a saved project it still installs, but the open tabs are not restored), and an update is installed only after its signature is verified. If your network blocks GitHub, the check fails; download the new installer from the releases page and install it over the old version. Projects and settings are kept.

## 5. Known limitations

- Items cut in another program are not moved; pasting them offers a copy. Items cut in the app can be pasted only inside the app, in any project.
- Folder merging, overwriting, a general Undo and SSH/SFTP are not supported. Cancelling an operation does not roll back the part already done.
- Moving folders across drives works only between local fixed NTFS disks. Moves between network locations and between Windows and WSL are not supported (copying is).
- Development and testing happen mainly on Windows 10. Windows 11, a physical Korean IME, multi-monitor DPI and real drag-and-drop with File Explorer have not finished validation.
- Browsing very large folders back and forth for a long time can take memory past the 250 MiB target.
- Windows 11 snap layouts on the maximize button are not available.

## 6. When something goes wrong

1. Open **More → Settings** and, under **Reporting a problem**, click **Open log folder**. The folder's path is shown there too; by default it is `%LOCALAPPDATA%\com.swallowkim.projectpane\foundation\logs`.
2. Send the three files in it, `current.jsonl`, `1.jsonl` and `2.jsonl`, together with the **version** (bottom left of Settings, or bottom right of the window), the steps you took, what you expected, what happened, and any error message on screen.

The log holds the app, Windows and WebView2 versions, when the app started and stopped, the names and error codes of actions that failed, and errors the window did not handle. It does not record file names or paths: paths and quoted text inside error messages are masked. The log stays on this PC and is not sent anywhere. Each file is capped at 512 KB and the oldest is dropped, so the whole log never passes 1.5 MB.
